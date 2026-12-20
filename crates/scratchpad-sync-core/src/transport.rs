use crate::crdt::SYNC_SCHEMA_VERSION;
use crate::error::{SyncError, SyncResult};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use scratchpad_crypto::{
    DevicePublicIdentity, EpochRotationRecord, RootPublicBundle, SyncRootSecret,
};
use scratchpad_storage::inspect_cloud_path;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const VAULT_MARKER_FILENAME: &str = ".scratchpad-sync-v1.json";
const ENROLL_SIG_DOMAIN: &[u8] = b"scratchpad.sync.v1.device-enroll";

/// Signed device enrollment record enabling a new device holding the offline Recovery Key
/// to enroll while existing devices are offline (zero interactive round-trip required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEnrollmentRecord {
    pub vault_anchor_id: [u8; 32],
    pub enrolled_at_epoch: u64,
    pub device: DevicePublicIdentity,
    pub signature: Vec<u8>,
}

impl DeviceEnrollmentRecord {
    fn unsigned_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(ENROLL_SIG_DOMAIN);
        buf.extend_from_slice(&self.vault_anchor_id);
        buf.extend_from_slice(&self.enrolled_at_epoch.to_be_bytes());
        buf.extend_from_slice(&self.device.device_id);
        buf.extend_from_slice(&self.device.sign_pub);
        buf.extend_from_slice(&self.device.wrap_pub);
        buf
    }

    pub fn sign_with_root(
        root_secret: &SyncRootSecret,
        enrolled_at_epoch: u64,
        device: DevicePublicIdentity,
    ) -> Self {
        let vault_anchor_id = root_secret.derive_vault_anchor_id();
        let sign_seed = root_secret.derive_recovery_sign_seed();
        let sk = ed25519_dalek::SigningKey::from_bytes(sign_seed.as_bytes());
        let mut rec = Self {
            vault_anchor_id,
            enrolled_at_epoch,
            device,
            signature: Vec::new(),
        };
        rec.signature = sk.sign(&rec.unsigned_bytes()).to_bytes().to_vec();
        rec
    }

    pub fn verify(&self, recovery_verify_pub: &[u8; 32]) -> bool {
        if !self.device.verify_self_consistency() {
            return false;
        }
        let Ok(vk) = VerifyingKey::from_bytes(recovery_verify_pub) else {
            return false;
        };
        let Ok(sig_bytes): Result<[u8; 64], _> = self.signature.as_slice().try_into() else {
            return false;
        };
        vk.verify_strict(&self.unsigned_bytes(), &Signature::from_bytes(&sig_bytes))
            .is_ok()
    }
}

/// Top-level vault descriptor written once inside `<sync-folder>/.scratchpad-sync-v1.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultMarker {
    pub schema_version: u32,
    pub vault_id: String,
    pub encrypted: bool,
    pub root_public: Option<RootPublicBundle>,
    pub genesis_rotation: Option<EpochRotationRecord>,
}

impl VaultMarker {
    pub fn validate(&self) -> SyncResult<()> {
        if self.schema_version != SYNC_SCHEMA_VERSION || self.vault_id.is_empty() {
            return Err(SyncError::InvalidVaultMarker);
        }
        if self.encrypted && (self.root_public.is_none() || self.genesis_rotation.is_none()) {
            return Err(SyncError::InvalidVaultMarker);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvelopeDescriptor {
    pub device_hex: String,
    pub filename: String,
}

/// Injectable filesystem read/write hook (allows macOS `NSFileCoordinator` on background workers
/// without coupling `scratchpad-sync-core` to AppKit/Foundation).
pub trait CoordinatedIo: Send + Sync {
    fn read_file(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    fn write_file_atomic(&self, path: &Path, data: &[u8]) -> std::io::Result<()>;
}

pub struct DefaultCoordinatedIo;

impl CoordinatedIo for DefaultCoordinatedIo {
    fn read_file(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn write_file_atomic(&self, path: &Path, data: &[u8]) -> std::io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no parent"))?;
        fs::create_dir_all(parent)?;
        let rand_tag: u64 = rand::random();
        let tmp = parent.join(format!(
            ".staging-{}-{rand_tag:016x}.tmp",
            std::process::id()
        ));
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if let Err(e) = f.write_all(data).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        drop(f);
        fs::rename(&tmp, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

/// Transport abstraction shared across Phase 1 (Sync Folder) and future Phase 2 (S3/WebDAV/Relay).
pub trait SyncTransport: Send + Sync {
    fn read_vault_marker(&self) -> SyncResult<Option<VaultMarker>>;
    fn write_vault_marker(&self, marker: &VaultMarker) -> SyncResult<()>;
    fn put_envelope(&self, device_hex: &str, seq: u64, hash8: &str, bytes: &[u8])
    -> SyncResult<()>;
    fn list_envelopes(&self) -> SyncResult<Vec<EnvelopeDescriptor>>;
    fn get_envelope(&self, desc: &EnvelopeDescriptor) -> SyncResult<Vec<u8>>;
    fn put_enrollment(&self, device_hex: &str, bytes: &[u8]) -> SyncResult<()>;
    fn list_enrollments(&self) -> SyncResult<Vec<Vec<u8>>>;
    fn put_rotation(&self, new_epoch: u64, hash8: &str, bytes: &[u8]) -> SyncResult<()>;
    fn list_rotations(&self) -> SyncResult<Vec<Vec<u8>>>;
}

/// Phase 1 zero-network transport backed by a user-chosen synced folder
/// (iCloud Drive, OneDrive, Dropbox, Google Drive, Syncthing, or Git) using strictly
/// immutable, write-once, per-device files.
pub struct FsSyncTransport {
    root: PathBuf,
    io: Arc<dyn CoordinatedIo>,
}

impl FsSyncTransport {
    pub fn new(root: PathBuf, io: Arc<dyn CoordinatedIo>) -> SyncResult<Self> {
        Self::guard_path(&root)?;
        Ok(Self { root, io })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn guard_path(path: &Path) -> SyncResult<()> {
        let state = inspect_cloud_path(path).map_err(|e| SyncError::Io {
            op: "inspect_cloud_path",
            source: e,
        })?;
        if state.is_unsafe_reparse {
            return Err(SyncError::UnsafeReparsePoint {
                path: path.to_path_buf(),
            });
        }
        Ok(())
    }

    fn is_safe_segment(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 96
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    }

    fn map_cloud_read_err(path: &Path, err: std::io::Error) -> SyncError {
        // Win32 ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING (362) or macOS EDEADLK (11) when dataless
        #[cfg(windows)]
        let is_cloud = matches!(err.raw_os_error(), Some(362 | 380..=399));
        #[cfg(target_os = "macos")]
        let is_cloud = matches!(err.raw_os_error(), Some(11));
        #[cfg(not(any(windows, target_os = "macos")))]
        let is_cloud = false;

        if is_cloud {
            SyncError::CloudProviderUnavailable {
                path: path.to_path_buf(),
            }
        } else {
            SyncError::Io {
                op: "read_sync_file",
                source: err,
            }
        }
    }
}

impl SyncTransport for FsSyncTransport {
    fn read_vault_marker(&self) -> SyncResult<Option<VaultMarker>> {
        Self::guard_path(&self.root)?;
        let path = self.root.join(VAULT_MARKER_FILENAME);
        if !path.exists() {
            return Ok(None);
        }
        Self::guard_path(&path)?;
        let bytes = self
            .io
            .read_file(&path)
            .map_err(|e| Self::map_cloud_read_err(&path, e))?;
        let marker: VaultMarker =
            serde_json::from_slice(&bytes).map_err(|_| SyncError::InvalidVaultMarker)?;
        marker.validate()?;
        Ok(Some(marker))
    }

    fn write_vault_marker(&self, marker: &VaultMarker) -> SyncResult<()> {
        marker.validate()?;
        fs::create_dir_all(&self.root).map_err(|e| SyncError::Io {
            op: "create_sync_root",
            source: e,
        })?;
        Self::guard_path(&self.root)?;
        let path = self.root.join(VAULT_MARKER_FILENAME);
        let bytes = serde_json::to_vec_pretty(marker).map_err(|e| SyncError::InvalidPayload {
            detail: e.to_string(),
        })?;
        self.io
            .write_file_atomic(&path, &bytes)
            .map_err(|e| SyncError::Io {
                op: "write_vault_marker",
                source: e,
            })
    }

    fn put_envelope(
        &self,
        device_hex: &str,
        seq: u64,
        hash8: &str,
        bytes: &[u8],
    ) -> SyncResult<()> {
        if !Self::is_safe_segment(device_hex) || !Self::is_safe_segment(hash8) {
            return Err(SyncError::InvalidPayload {
                detail: "unsafe envelope segment".to_owned(),
            });
        }
        Self::guard_path(&self.root)?;
        let ops_dir = self.root.join("devices").join(device_hex).join("ops");
        fs::create_dir_all(&ops_dir).map_err(|e| SyncError::Io {
            op: "create_ops_dir",
            source: e,
        })?;
        Self::guard_path(&ops_dir)?;
        let filename = format!("{seq:06}-{hash8}.senv");
        let target = ops_dir.join(filename);
        if target.exists() {
            return Ok(()); // write-once immutable semantics
        }
        self.io
            .write_file_atomic(&target, bytes)
            .map_err(|e| SyncError::Io {
                op: "write_envelope",
                source: e,
            })
    }

    fn list_envelopes(&self) -> SyncResult<Vec<EnvelopeDescriptor>> {
        Self::guard_path(&self.root)?;
        let devices_dir = self.root.join("devices");
        if !devices_dir.exists() {
            return Ok(Vec::new());
        }
        Self::guard_path(&devices_dir)?;
        let mut out = Vec::new();
        for dev_entry in fs::read_dir(&devices_dir)
            .map_err(|e| SyncError::Io {
                op: "list_devices_dir",
                source: e,
            })?
            .flatten()
        {
            let dev_path = dev_entry.path();
            if Self::guard_path(&dev_path).is_err() || !dev_path.is_dir() {
                continue;
            }
            let Some(dev_hex) = dev_entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if !Self::is_safe_segment(&dev_hex) {
                continue;
            }
            let ops_dir = dev_path.join("ops");
            if !ops_dir.exists() || Self::guard_path(&ops_dir).is_err() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&ops_dir) else {
                continue;
            };
            for file in entries.flatten() {
                let Some(name) = file.file_name().to_str().map(ToOwned::to_owned) else {
                    continue;
                };
                if name.ends_with(".senv")
                    && !name.starts_with('.')
                    && !name.ends_with(".tmp")
                    && Self::is_safe_segment(&name)
                {
                    out.push(EnvelopeDescriptor {
                        device_hex: dev_hex.clone(),
                        filename: name,
                    });
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn get_envelope(&self, desc: &EnvelopeDescriptor) -> SyncResult<Vec<u8>> {
        if !Self::is_safe_segment(&desc.device_hex) || !Self::is_safe_segment(&desc.filename) {
            return Err(SyncError::InvalidPayload {
                detail: "unsafe envelope descriptor".to_owned(),
            });
        }
        let path = self
            .root
            .join("devices")
            .join(&desc.device_hex)
            .join("ops")
            .join(&desc.filename);
        Self::guard_path(&path)?;
        self.io
            .read_file(&path)
            .map_err(|e| Self::map_cloud_read_err(&path, e))
    }

    fn put_enrollment(&self, device_hex: &str, bytes: &[u8]) -> SyncResult<()> {
        if !Self::is_safe_segment(device_hex) {
            return Err(SyncError::InvalidPayload {
                detail: "unsafe enrollment segment".to_owned(),
            });
        }
        Self::guard_path(&self.root)?;
        let dir = self.root.join("enrollments");
        fs::create_dir_all(&dir).map_err(|e| SyncError::Io {
            op: "create_enrollments_dir",
            source: e,
        })?;
        Self::guard_path(&dir)?;
        let target = dir.join(format!("{device_hex}.senroll"));
        self.io
            .write_file_atomic(&target, bytes)
            .map_err(|e| SyncError::Io {
                op: "write_enrollment",
                source: e,
            })
    }

    fn list_enrollments(&self) -> SyncResult<Vec<Vec<u8>>> {
        let dir = self.root.join("enrollments");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        Self::guard_path(&dir)?;
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| SyncError::Io {
                op: "list_enrollments",
                source: e,
            })?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".senroll") && !n.starts_with('.'))
            })
            .collect();
        files.sort();
        let mut out = Vec::new();
        for p in files {
            if Self::guard_path(&p).is_err() {
                continue;
            }
            if let Ok(bytes) = self.io.read_file(&p) {
                out.push(bytes);
            }
        }
        Ok(out)
    }

    fn put_rotation(&self, new_epoch: u64, hash8: &str, bytes: &[u8]) -> SyncResult<()> {
        if !Self::is_safe_segment(hash8) {
            return Err(SyncError::InvalidPayload {
                detail: "unsafe rotation segment".to_owned(),
            });
        }
        Self::guard_path(&self.root)?;
        let dir = self.root.join("rotations");
        fs::create_dir_all(&dir).map_err(|e| SyncError::Io {
            op: "create_rotations_dir",
            source: e,
        })?;
        Self::guard_path(&dir)?;
        let target = dir.join(format!("epoch-{new_epoch:06}-{hash8}.srot"));
        if target.exists() {
            return Ok(());
        }
        self.io
            .write_file_atomic(&target, bytes)
            .map_err(|e| SyncError::Io {
                op: "write_rotation",
                source: e,
            })
    }

    fn list_rotations(&self) -> SyncResult<Vec<Vec<u8>>> {
        let dir = self.root.join("rotations");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        Self::guard_path(&dir)?;
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| SyncError::Io {
                op: "list_rotations",
                source: e,
            })?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".srot") && !n.starts_with('.'))
            })
            .collect();
        files.sort();
        let mut out = Vec::new();
        for p in files {
            if Self::guard_path(&p).is_err() {
                continue;
            }
            if let Ok(bytes) = self.io.read_file(&p) {
                out.push(bytes);
            }
        }
        Ok(out)
    }
}
