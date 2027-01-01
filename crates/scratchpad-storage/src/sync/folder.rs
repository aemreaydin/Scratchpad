use crate::format::{MAX_DOC_BYTES, canonicalize_lf};
use crate::fs_ops::FsOps;
use crate::store::{StoreConfig, retry_io};
use crate::sync::ledger::{SyncLedger, VaultFileKind, VaultRelPath, is_ignored_vault_entry};
use crate::sync::provider::{
    LocalChange, LocalChangeKind, PullBatch, PushItemOutcome, RemoteChange, RemoteChangeKind,
    SyncError, SyncProvider, SyncProviderKind, SyncResult,
};
use crate::vault_model::{VAULT_META_DIR, VAULT_THEMES_DIR, VAULT_TMP_DIR, sha256_hex};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct CanonicalVaultFile {
    bytes: Vec<u8>,
    sha256: String,
    size_bytes: u64,
    mtime_unix_ms: i64,
}

/// Phase 1 network-free `SyncProvider` scanning a local or cloud-synced folder (Dropbox, Git,
/// OneDrive, iCloud Drive, Syncthing) using `(mtime, size)` fast-path + SHA-256 content hashes.
pub struct FolderSyncProvider {
    fs: Arc<dyn FsOps>,
    vault_dir: PathBuf,
    kind: SyncProviderKind,
    store_cfg: StoreConfig,
    tmp_gen: AtomicU64,
}

impl FolderSyncProvider {
    pub fn new(
        fs: Arc<dyn FsOps>,
        vault_dir: PathBuf,
        is_custom_vault: bool,
        store_cfg: StoreConfig,
    ) -> Self {
        Self {
            fs,
            vault_dir,
            kind: if is_custom_vault {
                SyncProviderKind::FolderByo
            } else {
                SyncProviderKind::LocalOnly
            },
            store_cfg,
            tmp_gen: AtomicU64::new(0),
        }
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }

    fn next_tmp(&self, stem: &str) -> PathBuf {
        let n = self.tmp_gen.fetch_add(1, Ordering::Relaxed);
        self.vault_dir
            .join(VAULT_META_DIR)
            .join(VAULT_TMP_DIR)
            .join(format!("sync-{stem}.{}.{n}.tmp", std::process::id()))
    }

    fn enumerate_portable_paths(&self) -> SyncResult<Vec<VaultRelPath>> {
        if !self.is_available() {
            return Err(SyncError::FolderUnavailable {
                path: self.vault_dir.clone(),
                detail: "vault directory is missing or rejected".to_owned(),
            });
        }
        let mut found = BTreeSet::new();

        // 1. Top-level *.md files
        if let Ok(entries) = self.fs.list_dir(&self.vault_dir) {
            for p in entries {
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if is_ignored_vault_entry(name) || name == VAULT_META_DIR {
                    continue;
                }
                if let Some(rel) = VaultRelPath::note(name)
                    && matches!(self.fs.is_rejected_reparse_point(&p, true), Ok(false))
                {
                    found.insert(rel);
                }
            }
        }

        // 2. .scratchpad/tabs.json & .scratchpad/settings.json
        for fixed in [
            VaultRelPath::tabs_manifest(),
            VaultRelPath::portable_settings(),
        ] {
            let p = fixed.to_fs_path(&self.vault_dir);
            if self.fs.exists(&p)
                && matches!(self.fs.is_rejected_reparse_point(&p, true), Ok(false))
            {
                found.insert(fixed);
            }
        }

        // 3. .scratchpad/themes/*
        let themes_dir = self.vault_dir.join(VAULT_META_DIR).join(VAULT_THEMES_DIR);
        if self.fs.exists(&themes_dir)
            && matches!(
                self.fs.is_rejected_reparse_point(&themes_dir, true),
                Ok(false)
            )
            && let Ok(entries) = self.fs.list_dir(&themes_dir)
        {
            for p in entries {
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if is_ignored_vault_entry(name) {
                    continue;
                }
                if let Some(rel) = VaultRelPath::custom_theme(name)
                    && matches!(self.fs.is_rejected_reparse_point(&p, true), Ok(false))
                {
                    found.insert(rel);
                }
            }
        }

        Ok(found.into_iter().collect())
    }

    fn read_canonical_file(&self, rel: &VaultRelPath) -> SyncResult<Option<CanonicalVaultFile>> {
        let full = rel.to_fs_path(&self.vault_dir);
        if !self.fs.exists(&full) {
            return Ok(None);
        }
        if matches!(self.fs.is_rejected_reparse_point(&full, true), Ok(true)) {
            return Ok(None);
        }
        let stat = self.fs.file_stat(&full).map_err(|e| SyncError::Transient {
            detail: format!("stat failed for {}: {e}", rel.as_str()),
        })?;
        let raw = retry_io("sync_read_vault_file", &self.store_cfg, false, || {
            self.fs.read_all(&full)
        })?;
        if raw.len() > MAX_DOC_BYTES {
            return Err(SyncError::InvalidRemoteData {
                detail: format!("{} exceeds MAX_DOC_BYTES ({})", rel.as_str(), raw.len()),
            });
        }
        let bytes = match rel.kind() {
            VaultFileKind::Note => match std::str::from_utf8(&raw) {
                Ok(text) => canonicalize_lf(text).into_bytes(),
                Err(_) => {
                    return Err(SyncError::InvalidRemoteData {
                        detail: format!("{} is not valid UTF-8", rel.as_str()),
                    });
                }
            },
            _ => raw,
        };
        let sha256 = sha256_hex(&bytes);
        Ok(Some(CanonicalVaultFile {
            bytes,
            sha256,
            size_bytes: stat.size_bytes,
            mtime_unix_ms: stat.mtime_unix_ms,
        }))
    }
}

impl SyncProvider for FolderSyncProvider {
    fn kind(&self) -> SyncProviderKind {
        self.kind
    }

    fn is_available(&self) -> bool {
        self.fs.exists(&self.vault_dir)
            && matches!(
                self.fs.is_rejected_reparse_point(&self.vault_dir, true),
                Ok(false)
            )
    }

    fn pull_changes(&self, _cursor: Option<&str>, ledger: &SyncLedger) -> SyncResult<PullBatch> {
        let disk_paths = self.enumerate_portable_paths()?;
        let seen: BTreeSet<VaultRelPath> = disk_paths.iter().cloned().collect();
        let mut changes = Vec::new();

        for rel in disk_paths {
            let full = rel.to_fs_path(&self.vault_dir);
            let Ok(stat) = self.fs.file_stat(&full) else {
                continue;
            };
            // Fast path: skip reading & hashing when stat metadata matches the ledger entry.
            if let Some(entry) = ledger.entries.get(&rel)
                && !entry.deleted
                && entry.size_bytes == stat.size_bytes
                && entry.mtime_unix_ms == stat.mtime_unix_ms
            {
                continue;
            }
            let Ok(Some(file)) = self.read_canonical_file(&rel) else {
                continue;
            };
            if ledger.base_hash(&rel) == Some(file.sha256.as_str()) {
                continue;
            }
            changes.push(RemoteChange {
                path: rel,
                kind: RemoteChangeKind::Upsert {
                    bytes: file.bytes,
                    sha256: file.sha256,
                    size_bytes: file.size_bytes,
                    mtime_unix_ms: file.mtime_unix_ms,
                    remote_rev: None,
                },
            });
        }

        // Emit Delete for any previously synced file that disappeared from disk.
        for (rel, entry) in &ledger.entries {
            if !entry.deleted && !seen.contains(rel) {
                changes.push(RemoteChange {
                    path: rel.clone(),
                    kind: RemoteChangeKind::Delete { remote_rev: None },
                });
            }
        }

        Ok(PullBatch {
            changes,
            next_cursor: None,
            has_more: false,
        })
    }

    fn push_changes(
        &self,
        changes: &[LocalChange],
        _ledger: &SyncLedger,
    ) -> SyncResult<Vec<PushItemOutcome>> {
        if !self.is_available() {
            return Err(SyncError::FolderUnavailable {
                path: self.vault_dir.clone(),
                detail: "vault directory is unavailable".to_owned(),
            });
        }
        let mut outcomes = Vec::with_capacity(changes.len());
        let tmp_dir = self.vault_dir.join(VAULT_META_DIR).join(VAULT_TMP_DIR);
        let _ = self.fs.ensure_dir(&tmp_dir);

        for change in changes {
            // Optimistic CAS check: if disk diverged from expected base_sha256, return Conflict.
            let disk_state = self.read_canonical_file(&change.path)?;
            let disk_hash = disk_state.as_ref().map(|f| f.sha256.as_str());
            let expected_base = change.base_sha256.as_deref();
            if disk_hash != expected_base {
                let server_change = match disk_state {
                    Some(file) => RemoteChange {
                        path: change.path.clone(),
                        kind: RemoteChangeKind::Upsert {
                            bytes: file.bytes,
                            sha256: file.sha256,
                            size_bytes: file.size_bytes,
                            mtime_unix_ms: file.mtime_unix_ms,
                            remote_rev: None,
                        },
                    },
                    None => RemoteChange {
                        path: change.path.clone(),
                        kind: RemoteChangeKind::Delete { remote_rev: None },
                    },
                };
                outcomes.push(PushItemOutcome::Conflict {
                    path: change.path.clone(),
                    server_change,
                });
                continue;
            }

            let target = change.path.to_fs_path(&self.vault_dir);
            match &change.kind {
                LocalChangeKind::Upsert { bytes, sha256 } => {
                    if let Some(parent) = target.parent() {
                        let _ = self.fs.ensure_vault_dir(parent);
                    }
                    retry_io("folder_push_write", &self.store_cfg, false, || {
                        let tmp = self.next_tmp("push");
                        self.fs.write_vault_file_atomic(&tmp, &target, bytes)
                    })?;
                    let stat = self
                        .fs
                        .file_stat(&target)
                        .unwrap_or(crate::fs_ops::FileStat {
                            size_bytes: bytes.len() as u64,
                            mtime_unix_ms: 0,
                        });
                    outcomes.push(PushItemOutcome::Accepted {
                        path: change.path.clone(),
                        sha256: Some(sha256.clone()),
                        size_bytes: stat.size_bytes,
                        mtime_unix_ms: stat.mtime_unix_ms,
                        remote_rev: None,
                    });
                }
                LocalChangeKind::Delete => {
                    let _ = self.fs.remove_file(&target);
                    outcomes.push(PushItemOutcome::Accepted {
                        path: change.path.clone(),
                        sha256: None,
                        size_bytes: 0,
                        mtime_unix_ms: 0,
                        remote_rev: None,
                    });
                }
            }
        }

        Ok(outcomes)
    }
}
