use crate::crdt::{
    DeviceId, DocCommit, Lww, PeerWatermark, ReplicatedPayload, SYNC_SCHEMA_VERSION, SyncedTabMeta,
    TabTombstone, WorkspaceCrdtState, fractional_midpoint, hex_encode,
};
use crate::error::{SyncError, SyncResult};
use crate::transport::{
    CoordinatedIo, DefaultCoordinatedIo, DeviceEnrollmentRecord, FsSyncTransport, SyncTransport,
    VaultMarker,
};
use scratchpad_crypto::{
    DeviceKeypair, DevicePublicIdentity, EnvelopeType, EpochKey, EpochRotationRecord,
    RootPublicBundle, SyncRootSecret, create_epoch_rotation, decode_recovery_key,
    encode_recovery_key, open_envelope, seal_envelope, unwrap_epoch_for_device,
    unwrap_epoch_for_recovery,
};
use scratchpad_storage::{generate_ulid_tab_id, is_safe_tab_id};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

const SECRET_ACCT_DEVICE_KEYPAIR: &str = "device-keypair-v1";
const SECRET_ACCT_EPOCH_KEY: &str = "epoch-key-v1";

/// Abstraction over OS secret storage (`scratchpad_platform::SecretStore`).
pub trait KeyStorage: Send + Sync {
    fn get_secret(&self, account: &str) -> Result<Option<Vec<u8>>, String>;
    fn set_secret(&self, account: &str, secret: &[u8]) -> Result<(), String>;
    fn delete_secret(&self, account: &str) -> Result<(), String>;
}

/// Strictly host-local sync configuration stored under `<storage_dir>/sync/config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub schema_version: u32,
    pub enabled: bool,
    pub sync_folder: Option<PathBuf>,
    pub encrypted: bool,
    pub device_label: String,
    pub current_epoch: u64,
    pub min_accepted_epoch: u64,
    pub outbox_seq: u64,
    pub root_public: Option<RootPublicBundle>,
    pub seen_envelopes: BTreeSet<String>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            schema_version: SYNC_SCHEMA_VERSION,
            enabled: false,
            sync_folder: None,
            encrypted: true,
            device_label: default_device_label(),
            current_epoch: 1,
            min_accepted_epoch: 1,
            outbox_seq: 0,
            root_public: None,
            seen_envelopes: BTreeSet::new(),
        }
    }
}

fn default_device_label() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    let trimmed = host.trim();
    if !trimmed.is_empty() && trimmed.len() <= 48 {
        trimmed.to_owned()
    } else if cfg!(target_os = "macos") {
        "Mac".to_owned()
    } else if cfg!(windows) {
        "Windows PC".to_owned()
    } else {
        "Desktop".to_owned()
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncHealth {
    Off,
    Synced,
    Syncing,
    CloudOffline,
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatusSnapshot {
    pub health: SyncHealth,
    pub enabled: bool,
    pub encrypted: bool,
    pub sync_folder: Option<PathBuf>,
    pub last_sync_unix_ms: Option<u64>,
    pub epoch: u64,
    pub devices: Vec<DevicePublicIdentity>,
    pub local_device_id: Option<DeviceId>,
    pub last_error: Option<String>,
}

impl Default for SyncStatusSnapshot {
    fn default() -> Self {
        Self {
            health: SyncHealth::Off,
            enabled: false,
            encrypted: true,
            sync_folder: None,
            last_sync_unix_ms: None,
            epoch: 1,
            devices: Vec::new(),
            local_device_id: None,
            last_error: None,
        }
    }
}

/// Plaintext envelope format used ONLY when user explicitly selects Unencrypted Folder Mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlainEnvelope {
    version: u8,
    sender_device_id: DeviceId,
    seq: u64,
    blake3_hex: String,
    payload: ReplicatedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileOutcome {
    /// Converged live tabs `(id, custom_title, canonical_markdown)` ordered by `(order_key, id)`.
    pub tabs: Vec<(String, Option<String>, String)>,
    /// True if remote state changed local tabs (UI/storage should apply update).
    pub remote_changed_tabs: bool,
    /// True if a new local envelope was written to the sync transport.
    pub pushed_envelope: bool,
    /// Number of new remote envelopes imported during this cycle.
    pub imported_envelopes: usize,
    /// Legacy `tab-<n>` -> `tab-<ulid>` re-keying pairs performed on first vault join.
    pub rekeyed_legacy_tabs: Vec<(String, String)>,
}

/// Returns `true` for legacy v1 sequential tab IDs (`tab-1`, `tab-2`, ...).
pub fn is_legacy_sequential_tab_id(id: &str) -> bool {
    id.strip_prefix("tab-")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

pub struct SyncEngine {
    sync_dir: PathBuf,
    config: SyncConfig,
    state: WorkspaceCrdtState,
    secrets: Arc<dyn KeyStorage>,
    io: Arc<dyn CoordinatedIo>,
    device_keypair: DeviceKeypair,
    epoch_key: Option<EpochKey>,
    last_sync_unix_ms: Option<u64>,
    last_error: Option<String>,
}

impl SyncEngine {
    pub fn open(
        local_storage_dir: &Path,
        secrets: Arc<dyn KeyStorage>,
        io: Option<Arc<dyn CoordinatedIo>>,
    ) -> SyncResult<Self> {
        let sync_dir = local_storage_dir.join("sync");
        let io = io.unwrap_or_else(|| Arc::new(DefaultCoordinatedIo));

        let config: SyncConfig =
            Self::read_json_opt(&sync_dir.join("config.json"))?.unwrap_or_default();
        let state: WorkspaceCrdtState = Self::read_json_opt(&sync_dir.join("state.json"))?
            .unwrap_or_else(|| WorkspaceCrdtState::new(String::new()));

        let device_keypair = match secrets
            .get_secret(SECRET_ACCT_DEVICE_KEYPAIR)
            .map_err(|detail| SyncError::SecretStore { detail })?
        {
            Some(mut bytes) => {
                let kp = DeviceKeypair::from_storage_bytes(&bytes)?;
                bytes.zeroize();
                kp
            }
            None => {
                let kp = DeviceKeypair::generate();
                let raw = kp.to_storage_bytes();
                secrets
                    .set_secret(SECRET_ACCT_DEVICE_KEYPAIR, &raw)
                    .map_err(|detail| SyncError::SecretStore { detail })?;
                kp
            }
        };

        let epoch_key = match secrets
            .get_secret(SECRET_ACCT_EPOCH_KEY)
            .map_err(|detail| SyncError::SecretStore { detail })?
        {
            Some(mut bytes) if bytes.len() == 32 => {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                bytes.zeroize();
                let ek = EpochKey::from_bytes(arr);
                arr.zeroize();
                Some(ek)
            }
            Some(mut bytes) => {
                bytes.zeroize();
                None
            }
            None => None,
        };

        Ok(Self {
            sync_dir,
            config,
            state,
            secrets,
            io,
            device_keypair,
            epoch_key,
            last_sync_unix_ms: None,
            last_error: None,
        })
    }

    pub fn config(&self) -> &SyncConfig {
        &self.config
    }

    pub fn local_device_identity(&self) -> DevicePublicIdentity {
        self.device_keypair
            .public_identity(self.config.device_label.clone())
    }

    pub fn status_snapshot(&self, syncing_now: bool) -> SyncStatusSnapshot {
        let health = if !self.config.enabled || self.config.sync_folder.is_none() {
            SyncHealth::Off
        } else if syncing_now {
            SyncHealth::Syncing
        } else if let Some(ref err) = self.last_error {
            if err.contains("offline") || err.contains("unavailable") {
                SyncHealth::CloudOffline
            } else {
                SyncHealth::NeedsAttention
            }
        } else {
            SyncHealth::Synced
        };

        SyncStatusSnapshot {
            health,
            enabled: self.config.enabled,
            encrypted: self.config.encrypted,
            sync_folder: self.config.sync_folder.clone(),
            last_sync_unix_ms: self.last_sync_unix_ms,
            epoch: self.config.current_epoch,
            devices: self.state.roster.clone(),
            local_device_id: Some(self.local_device_identity().device_id),
            last_error: self.last_error.clone(),
        }
    }

    /// Inspects a user-chosen folder to check whether an existing Scratchpad vault lives there.
    pub fn inspect_folder(&self, folder: &Path) -> SyncResult<Option<VaultMarker>> {
        let transport = FsSyncTransport::new(folder.to_path_buf(), self.io.clone())?;
        transport.read_vault_marker()
    }

    /// Initializes a brand-new Sync Folder vault. Returns `Some("SPV1-...")` one-time Recovery Key
    /// when `encrypted == true` (the `SyncRootSecret` is zeroized immediately before returning).
    pub fn init_new_vault(
        &mut self,
        folder: PathBuf,
        encrypted: bool,
        local_tabs: &[(String, Option<String>, String)],
    ) -> SyncResult<Option<String>> {
        let transport = FsSyncTransport::new(folder.clone(), self.io.clone())?;
        let vault_id = generate_ulid_tab_id()
            .strip_prefix("tab-")
            .unwrap_or("vault")
            .to_owned();
        let dev_pub = self.local_device_identity();

        let (recovery_key_out, root_public, genesis_rotation) = if encrypted {
            let root = SyncRootSecret::generate();
            let recovery_str = encode_recovery_key(&root);
            let bundle = root.derive_public_bundle();
            let (epoch1, genesis_rot) = create_epoch_rotation(
                &bundle.vault_anchor_id,
                0,
                &self.device_keypair,
                vec![dev_pub.clone()],
                Vec::new(),
                &bundle.recovery_wrap_pub,
            )?;
            self.secrets
                .set_secret(SECRET_ACCT_EPOCH_KEY, epoch1.as_bytes())
                .map_err(|detail| SyncError::SecretStore { detail })?;
            self.epoch_key = Some(epoch1);
            // `root` drops and zeroizes at the end of this block!
            (Some(recovery_str), Some(bundle), Some(genesis_rot))
        } else {
            self.epoch_key = None;
            let _ = self.secrets.delete_secret(SECRET_ACCT_EPOCH_KEY);
            (None, None, None)
        };

        let marker = VaultMarker {
            schema_version: SYNC_SCHEMA_VERSION,
            vault_id: vault_id.clone(),
            encrypted,
            root_public: root_public.clone(),
            genesis_rotation,
        };
        transport.write_vault_marker(&marker)?;

        self.config.enabled = true;
        self.config.sync_folder = Some(folder);
        self.config.encrypted = encrypted;
        self.config.current_epoch = 1;
        self.config.min_accepted_epoch = 1;
        self.config.outbox_seq = 0;
        self.config.root_public = root_public;
        self.config.seen_envelopes.clear();

        self.state = WorkspaceCrdtState::new(vault_id);
        self.state.roster = vec![dev_pub];

        // Seed current local tabs (skipping pristine single empty tab so we don't publish noise)
        self.ingest_local_changes(local_tabs, true);
        self.push_current_envelope(&transport)?;
        self.persist_local()?;
        self.last_sync_unix_ms = Some(now_unix_ms());
        self.last_error = None;
        Ok(recovery_key_out)
    }

    /// Joins an existing Sync Folder vault (or restores after losing all devices).
    /// Atomically re-keys any non-empty local legacy `tab-<n>` tabs to `tab-<ulid>` before merging.
    pub fn join_existing_vault(
        &mut self,
        folder: PathBuf,
        recovery_key: Option<&str>,
        local_tabs: &[(String, Option<String>, String)],
    ) -> SyncResult<ReconcileOutcome> {
        let transport = FsSyncTransport::new(folder.clone(), self.io.clone())?;
        let marker = transport
            .read_vault_marker()?
            .ok_or(SyncError::InvalidVaultMarker)?;
        let dev_pub = self.local_device_identity();

        let mut current_epoch = 1u64;
        let mut active_roster = Vec::new();
        let mut revoked = BTreeSet::new();

        if marker.encrypted {
            let key_str = recovery_key.ok_or(SyncError::RecoveryKeyRequired)?;
            let root = decode_recovery_key(key_str)?;
            let expected_bundle = root.derive_public_bundle();
            let marker_bundle = marker
                .root_public
                .clone()
                .ok_or(SyncError::InvalidVaultMarker)?;
            if expected_bundle != marker_bundle {
                return Err(SyncError::InvalidVaultMarker);
            }

            // Collect genesis + all rotation records, picking the highest valid epoch.
            let mut latest_rot = marker
                .genesis_rotation
                .clone()
                .ok_or(SyncError::InvalidVaultMarker)?;
            let raw_rots = transport.list_rotations()?;
            for raw in raw_rots {
                if let Ok(rot) = serde_json::from_slice::<EpochRotationRecord>(&raw)
                    && rot.vault_anchor_id == marker_bundle.vault_anchor_id
                    && (rot.new_epoch > latest_rot.new_epoch
                        || (rot.new_epoch == latest_rot.new_epoch
                            && rot.tie_break_hash() > latest_rot.tie_break_hash()))
                {
                    latest_rot = rot;
                }
            }

            let unwrapped = unwrap_epoch_for_recovery(&latest_rot, &root)?;
            current_epoch = latest_rot.new_epoch;
            active_roster = latest_rot.active_roster.clone();
            for r in &latest_rot.revoked_device_ids {
                revoked.insert(*r);
            }
            if !active_roster
                .iter()
                .any(|d| d.device_id == dev_pub.device_id)
            {
                active_roster.push(dev_pub.clone());
            }

            // Publish signed DeviceEnrollmentRecord so offline peers trust this device immediately.
            let enrollment =
                DeviceEnrollmentRecord::sign_with_root(&root, current_epoch, dev_pub.clone());
            let enroll_bytes =
                serde_json::to_vec(&enrollment).map_err(|e| SyncError::InvalidPayload {
                    detail: e.to_string(),
                })?;
            transport.put_enrollment(&hex_encode(&dev_pub.device_id), &enroll_bytes)?;

            self.secrets
                .set_secret(SECRET_ACCT_EPOCH_KEY, unwrapped.epoch_key.as_bytes())
                .map_err(|detail| SyncError::SecretStore { detail })?;
            self.epoch_key = Some(unwrapped.epoch_key);
            // `root` zeroizes on drop!
        } else {
            self.epoch_key = None;
            active_roster.push(dev_pub.clone());
        }

        self.config.enabled = true;
        self.config.sync_folder = Some(folder);
        self.config.encrypted = marker.encrypted;
        self.config.current_epoch = current_epoch;
        self.config.min_accepted_epoch = current_epoch;
        self.config.outbox_seq = 0;
        self.config.root_public = marker.root_public.clone();
        self.config.seen_envelopes.clear();

        self.state = WorkspaceCrdtState::new(marker.vault_id);
        self.state.roster = active_roster;
        self.state.revoked_devices = revoked;

        // Re-key non-empty local legacy `tab-<n>` tabs to `tab-<ulid>` before first merge to prevent
        // `tab-1` collision between two independent v1 installs.
        let mut rekeyed = Vec::new();
        let mut prepared_local = Vec::new();
        let is_single_empty_bootstrap =
            local_tabs.len() == 1 && local_tabs[0].1.is_none() && local_tabs[0].2.trim().is_empty();
        if !is_single_empty_bootstrap {
            for (id, title, body) in local_tabs {
                if is_legacy_sequential_tab_id(id) {
                    let fresh = generate_ulid_tab_id();
                    rekeyed.push((id.clone(), fresh.clone()));
                    prepared_local.push((fresh, title.clone(), body.clone()));
                } else {
                    prepared_local.push((id.clone(), title.clone(), body.clone()));
                }
            }
        }

        // Pull all remote envelopes first, then merge any local pre-existing notes side-by-side.
        let imported = self.pull_remote_envelopes(&transport)?;
        let had_local_notes = !prepared_local.is_empty();
        if had_local_notes {
            self.ingest_local_changes(&prepared_local, true);
        }
        let pushed = if had_local_notes || imported == 0 {
            self.push_current_envelope(&transport)?;
            true
        } else {
            false
        };

        self.persist_local()?;
        self.last_sync_unix_ms = Some(now_unix_ms());
        self.last_error = None;

        Ok(ReconcileOutcome {
            tabs: self.state.project_tabs(),
            remote_changed_tabs: imported > 0 || !rekeyed.is_empty(),
            pushed_envelope: pushed,
            imported_envelopes: imported,
            rekeyed_legacy_tabs: rekeyed,
        })
    }

    /// Disconnects this device from the Sync Folder while keeping all local Scratchpad notes intact.
    pub fn disconnect(&mut self) -> SyncResult<()> {
        self.config.enabled = false;
        self.config.sync_folder = None;
        self.config.seen_envelopes.clear();
        self.epoch_key = None;
        let _ = self.secrets.delete_secret(SECRET_ACCT_EPOCH_KEY);
        self.last_error = None;
        self.persist_local()
    }

    /// Runs a full bidirectional sync cycle against the configured Sync Folder.
    pub fn sync_cycle(
        &mut self,
        local_tabs: &[(String, Option<String>, String)],
    ) -> SyncResult<ReconcileOutcome> {
        if !self.config.enabled {
            return Err(SyncError::NotConfigured);
        }
        let Some(folder) = self.config.sync_folder.clone() else {
            return Err(SyncError::NotConfigured);
        };
        let transport = FsSyncTransport::new(folder, self.io.clone())?;

        // 1. Ingest local tab edits / creates / renames / reorders / closes
        let local_changed = self.ingest_local_changes(local_tabs, false);

        // 2. Pull any new epoch rotations, enrollments, and remote envelopes
        let before_projection = self.state.project_tabs();
        let imported = match self.pull_remote_envelopes(&transport) {
            Ok(n) => n,
            Err(e) => {
                self.last_error = Some(e.to_string());
                return Err(e);
            }
        };

        // 3. Push a new immutable envelope if local state advanced
        let pushed = if local_changed {
            self.push_current_envelope(&transport)?;
            true
        } else {
            false
        };

        let after_projection = self.state.project_tabs();
        let remote_changed_tabs = imported > 0 && after_projection != before_projection;

        self.persist_local()?;
        self.last_sync_unix_ms = Some(now_unix_ms());
        self.last_error = None;

        Ok(ReconcileOutcome {
            tabs: after_projection,
            remote_changed_tabs,
            pushed_envelope: pushed,
            imported_envelopes: imported,
            rekeyed_legacy_tabs: Vec::new(),
        })
    }

    /// Revokes a lost/stolen device by rotating `epoch e -> e + 1` (serverless X25519 wrapping
    /// to surviving devices + `RecoveryWrapPub`) and re-encrypting the live workspace under `e + 1`.
    pub fn revoke_device(&mut self, target_device_id: DeviceId) -> SyncResult<u64> {
        if !self.config.enabled {
            return Err(SyncError::NotConfigured);
        }
        let Some(folder) = self.config.sync_folder.clone() else {
            return Err(SyncError::NotConfigured);
        };
        let local_id = self.local_device_identity().device_id;
        if target_device_id == local_id {
            return Err(SyncError::InvalidPayload {
                detail: "cannot revoke the currently active device".to_owned(),
            });
        }
        let transport = FsSyncTransport::new(folder, self.io.clone())?;

        self.state.revoked_devices.insert(target_device_id);
        self.state
            .roster
            .retain(|d| d.device_id != target_device_id);
        self.state.gc_epoch = self.state.gc_epoch.saturating_add(1);

        if self.config.encrypted {
            let root_pub = self
                .config
                .root_public
                .clone()
                .ok_or(SyncError::InvalidVaultMarker)?;
            let (new_epoch_key, rot_record) = create_epoch_rotation(
                &root_pub.vault_anchor_id,
                self.config.current_epoch,
                &self.device_keypair,
                self.state.roster.clone(),
                self.state.revoked_devices.iter().copied().collect(),
                &root_pub.recovery_wrap_pub,
            )?;
            let rot_bytes =
                serde_json::to_vec(&rot_record).map_err(|e| SyncError::InvalidPayload {
                    detail: e.to_string(),
                })?;
            let tie_hex = hex_encode(&rot_record.tie_break_hash()[..4]);
            transport.put_rotation(rot_record.new_epoch, &tie_hex, &rot_bytes)?;

            self.secrets
                .set_secret(SECRET_ACCT_EPOCH_KEY, new_epoch_key.as_bytes())
                .map_err(|detail| SyncError::SecretStore { detail })?;
            self.epoch_key = Some(new_epoch_key);
            self.config.current_epoch = rot_record.new_epoch;
            self.config.min_accepted_epoch = rot_record.new_epoch;
        }

        // Re-export live workspace under new epoch so surviving devices converge immediately.
        self.push_current_envelope(&transport)?;
        self.persist_local()?;
        Ok(self.config.current_epoch)
    }

    /// Reconciles local UI tabs against the engine's current CRDT state, recording new commits,
    /// titles, reorders, and causal tombstones. Returns `true` if any replicated mutation occurred.
    fn ingest_local_changes(
        &mut self,
        local_tabs: &[(String, Option<String>, String)],
        additive_only: bool,
    ) -> bool {
        let local_dev_id = self.local_device_identity().device_id;
        let ts_ms = now_unix_ms();
        let mut mutated = false;

        // Ignore a pristine single empty tab when the vault has no replicated tabs yet.
        if self.state.tabs.is_empty()
            && local_tabs.len() == 1
            && local_tabs[0].1.is_none()
            && local_tabs[0].2.trim().is_empty()
        {
            return false;
        }

        let local_ids: BTreeSet<String> = local_tabs.iter().map(|(id, _, _)| id.clone()).collect();

        // 1. Detect tab closes (unless additive_only during join/init)
        if !additive_only {
            let currently_alive = self.state.live_ordered_tab_ids();
            for tid in currently_alive {
                if !local_ids.contains(&tid) {
                    let observed = self.state.tabs[&tid].doc_heads.clone();
                    let clk = self.state.next_clock(local_dev_id);
                    if let Some(entry) = self.state.tabs.get_mut(&tid) {
                        let tomb = TabTombstone {
                            closed_at: clk,
                            observed_doc_heads: observed,
                        };
                        match entry.tombstone {
                            Some(ref mut existing) => existing.merge(&tomb),
                            None => entry.tombstone = Some(tomb),
                        }
                        mutated = true;
                    }
                }
            }
        }

        // 2. Detect creates, edits (including ExternalMarkdown changes), and renames
        for (id, title, body) in local_tabs {
            if !is_safe_tab_id(id) {
                continue;
            }
            if let Some(existing) = self.state.tabs.get(id).cloned() {
                // Check content change against materialized view
                let (cur_body, _) = self.state.materialize_tab(&existing);
                if cur_body != *body {
                    self.state.promote_conflicts_for_tab(id);
                    let mut parents: Vec<[u8; 32]> = existing.doc_heads.iter().copied().collect();
                    parents.sort();
                    let max_p_lamport = parents
                        .iter()
                        .filter_map(|p| self.state.get_commit(p).map(|c| c.lamport))
                        .max()
                        .unwrap_or(0);
                    self.state.lamport = self.state.lamport.max(max_p_lamport) + 1;
                    let commit = DocCommit {
                        version: 1,
                        tab_id: id.clone(),
                        parents,
                        device_id: local_dev_id,
                        lamport: self.state.lamport,
                        created_unix_ms: ts_ms,
                        body: body.clone(),
                    };
                    let hash = self.state.insert_commit(commit);
                    if let Some(entry) = self.state.tabs.get_mut(id) {
                        entry.doc_heads.clear();
                        entry.doc_heads.insert(hash);
                    }
                    mutated = true;
                }
                // Check custom title change
                if existing.custom_title.value != *title {
                    let clk = self.state.next_clock(local_dev_id);
                    if let Some(entry) = self.state.tabs.get_mut(id) {
                        entry.custom_title = Lww {
                            value: title.clone(),
                            clock: clk,
                        };
                    }
                    mutated = true;
                }
            } else {
                // Newly created local tab
                let clk = self.state.next_clock(local_dev_id);
                let last_key = self
                    .state
                    .live_ordered_tab_ids()
                    .last()
                    .map(|tid| self.state.tabs[tid].order_key.value.clone());
                let order_key = fractional_midpoint(last_key.as_deref(), None);

                let commit = DocCommit {
                    version: 1,
                    tab_id: id.clone(),
                    parents: Vec::new(),
                    device_id: local_dev_id,
                    lamport: clk.tick,
                    created_unix_ms: ts_ms,
                    body: body.clone(),
                };
                let hash = self.state.insert_commit(commit);
                let mut heads = BTreeSet::new();
                heads.insert(hash);
                self.state.tabs.insert(
                    id.clone(),
                    SyncedTabMeta {
                        id: id.clone(),
                        created_at: clk,
                        custom_title: Lww {
                            value: title.clone(),
                            clock: clk,
                        },
                        order_key: Lww {
                            value: order_key,
                            clock: clk,
                        },
                        doc_heads: heads,
                        tombstone: None,
                    },
                );
                mutated = true;
            }
        }

        // 3. Detect local tab reordering (only if order differs from CRDT order)
        if !additive_only {
            let desired_order: Vec<String> = local_tabs
                .iter()
                .map(|(id, _, _)| id.clone())
                .filter(|id| {
                    self.state
                        .tabs
                        .get(id)
                        .is_some_and(|m| self.state.is_tab_alive(m))
                })
                .collect();
            let current_order = self.state.live_ordered_tab_ids();
            if desired_order.len() == current_order.len() && desired_order != current_order {
                let mut prev_key: Option<String> = None;
                for tid in desired_order {
                    let new_key = fractional_midpoint(prev_key.as_deref(), None);
                    let clk = self.state.next_clock(local_dev_id);
                    if let Some(entry) = self.state.tabs.get_mut(&tid) {
                        entry.order_key = Lww {
                            value: new_key.clone(),
                            clock: clk,
                        };
                    }
                    prev_key = Some(new_key);
                }
                mutated = true;
            }
        }

        // Update local peer watermark
        self.state.peer_watermarks.insert(
            hex_encode(&local_dev_id),
            PeerWatermark {
                observed_vault_lamport: self.state.lamport,
                last_sync_unix_ms: ts_ms,
            },
        );

        mutated
    }

    fn push_current_envelope(&mut self, transport: &dyn SyncTransport) -> SyncResult<()> {
        let local_dev_id = self.local_device_identity().device_id;
        let dev_hex = hex_encode(&local_dev_id);
        self.config.outbox_seq = self.config.outbox_seq.saturating_add(1);
        let seq = self.config.outbox_seq;

        let payload = self.state.to_replicated_payload();
        let bytes = if self.config.encrypted {
            let root_pub = self
                .config
                .root_public
                .as_ref()
                .ok_or(SyncError::InvalidVaultMarker)?;
            let ek = self
                .epoch_key
                .as_ref()
                .ok_or(SyncError::RecoveryKeyRequired)?;
            let derived = ek.derive(&root_pub.vault_anchor_id, self.config.current_epoch);
            let plain_json =
                serde_json::to_vec(&payload).map_err(|e| SyncError::InvalidPayload {
                    detail: e.to_string(),
                })?;
            seal_envelope(
                EnvelopeType::Snapshot,
                &root_pub.vault_anchor_id,
                &derived,
                &self.device_keypair,
                seq,
                &plain_json,
            )?
        } else {
            let payload_json =
                serde_json::to_vec(&payload).map_err(|e| SyncError::InvalidPayload {
                    detail: e.to_string(),
                })?;
            let blake3_hex = blake3::hash(&payload_json).to_hex().to_string();
            let env = PlainEnvelope {
                version: 1,
                sender_device_id: local_dev_id,
                seq,
                blake3_hex,
                payload,
            };
            serde_json::to_vec(&env).map_err(|e| SyncError::InvalidPayload {
                detail: e.to_string(),
            })?
        };

        let hash8 = blake3::hash(&bytes).to_hex()[..8].to_owned();
        transport.put_envelope(&dev_hex, seq, &hash8, &bytes)?;
        self.config
            .seen_envelopes
            .insert(format!("{dev_hex}/{seq:06}-{hash8}.senv"));
        Ok(())
    }

    fn pull_remote_envelopes(&mut self, transport: &dyn SyncTransport) -> SyncResult<usize> {
        let local_dev_hex = hex_encode(&self.local_device_identity().device_id);

        // 1. Ingest signed device enrollments (so offline-enrolled devices are trusted immediately)
        if let Some(root_pub) = self.config.root_public.clone() {
            for raw in transport.list_enrollments()? {
                if let Ok(rec) = serde_json::from_slice::<DeviceEnrollmentRecord>(&raw)
                    && rec.vault_anchor_id == root_pub.vault_anchor_id
                    && rec.verify(&root_pub.recovery_verify_pub)
                    && !self.state.revoked_devices.contains(&rec.device.device_id)
                    && !self
                        .state
                        .roster
                        .iter()
                        .any(|d| d.device_id == rec.device.device_id)
                {
                    self.state.roster.push(rec.device);
                }
            }

            // 2. Apply any newer verified epoch rotations
            let mut candidate_rots: BTreeMap<u64, EpochRotationRecord> = BTreeMap::new();
            for raw in transport.list_rotations()? {
                if let Ok(rot) = serde_json::from_slice::<EpochRotationRecord>(&raw)
                    && rot.vault_anchor_id == root_pub.vault_anchor_id
                    && rot.new_epoch > self.config.current_epoch
                {
                    let signer_pub = self
                        .state
                        .roster
                        .iter()
                        .find(|d| d.device_id == rot.signer_dev_id)
                        .map(|d| d.sign_pub);
                    if let Some(pk) = signer_pub
                        && rot.verify_signature(&pk).is_ok()
                    {
                        candidate_rots
                            .entry(rot.new_epoch)
                            .and_modify(|cur| {
                                if rot.tie_break_hash() > cur.tie_break_hash() {
                                    *cur = rot.clone();
                                }
                            })
                            .or_insert(rot);
                    }
                }
            }
            for (new_epoch, rot) in candidate_rots {
                if let Ok(unwrapped) = unwrap_epoch_for_device(&rot, &self.device_keypair) {
                    self.secrets
                        .set_secret(SECRET_ACCT_EPOCH_KEY, unwrapped.epoch_key.as_bytes())
                        .map_err(|detail| SyncError::SecretStore { detail })?;
                    self.epoch_key = Some(unwrapped.epoch_key);
                    self.config.current_epoch = new_epoch;
                    self.config.min_accepted_epoch = new_epoch;
                    for rev in &rot.revoked_device_ids {
                        self.state.revoked_devices.insert(*rev);
                    }
                    self.state.roster = rot.active_roster;
                }
            }
        }

        // 3. Import all unseen remote envelopes
        let descs = transport.list_envelopes()?;
        let mut imported = 0usize;
        for desc in descs {
            if desc.device_hex == local_dev_hex {
                continue;
            }
            let key = format!("{}/{}", desc.device_hex, desc.filename);
            if self.config.seen_envelopes.contains(&key) {
                continue;
            }
            let raw = transport.get_envelope(&desc)?;
            let remote_payload = if self.config.encrypted {
                let root_pub = self
                    .config
                    .root_public
                    .as_ref()
                    .ok_or(SyncError::InvalidVaultMarker)?;
                let ek = self
                    .epoch_key
                    .as_ref()
                    .ok_or(SyncError::RecoveryKeyRequired)?;
                let derived = ek.derive(&root_pub.vault_anchor_id, self.config.current_epoch);
                let roster_snapshot = self.state.roster.clone();
                let revoked_snapshot = self.state.revoked_devices.clone();
                match open_envelope(
                    &raw,
                    &root_pub.vault_anchor_id,
                    self.config.min_accepted_epoch,
                    &derived,
                    |writer_id| {
                        if revoked_snapshot.contains(writer_id) {
                            return None;
                        }
                        roster_snapshot
                            .iter()
                            .find(|d| &d.device_id == writer_id)
                            .map(|d| d.sign_pub)
                    },
                ) {
                    Ok(opened) => {
                        match serde_json::from_slice::<ReplicatedPayload>(&opened.plaintext) {
                            Ok(p) => p,
                            Err(_) => continue, // ignore malformed payload without breaking loop
                        }
                    }
                    Err(_) => {
                        // Torn mid-upload file or stale epoch envelope: skip safely and retry next cycle.
                        continue;
                    }
                }
            } else {
                let Ok(env) = serde_json::from_slice::<PlainEnvelope>(&raw) else {
                    continue;
                };
                let Ok(check_bytes) = serde_json::to_vec(&env.payload) else {
                    continue;
                };
                if blake3::hash(&check_bytes).to_hex().as_str() != env.blake3_hex {
                    continue; // torn/corrupted plaintext envelope
                }
                env.payload
            };

            self.state.merge_remote(&remote_payload);
            self.config.seen_envelopes.insert(key);
            imported += 1;
        }
        Ok(imported)
    }

    fn persist_local(&self) -> SyncResult<()> {
        fs::create_dir_all(&self.sync_dir).map_err(|e| SyncError::Io {
            op: "create_local_sync_dir",
            source: e,
        })?;
        Self::write_json_atomic(&self.sync_dir.join("config.json"), &self.config)?;
        Self::write_json_atomic(&self.sync_dir.join("state.json"), &self.state)?;
        Ok(())
    }

    fn read_json_opt<T: for<'de> Deserialize<'de>>(path: &Path) -> SyncResult<Option<T>> {
        match fs::read(path) {
            Ok(bytes) => {
                let val =
                    serde_json::from_slice(&bytes).map_err(|e| SyncError::InvalidPayload {
                        detail: e.to_string(),
                    })?;
                Ok(Some(val))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(SyncError::Io {
                op: "read_local_sync_json",
                source: e,
            }),
        }
    }

    fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> SyncResult<()> {
        let bytes = serde_json::to_vec_pretty(val).map_err(|e| SyncError::InvalidPayload {
            detail: e.to_string(),
        })?;
        let parent = path.parent().expect("sync json has parent");
        let rand_tag: u64 = rand::random();
        let tmp = parent.join(format!(".tmp-{}-{rand_tag:016x}", std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| SyncError::Io {
                op: "create_sync_tmp",
                source: e,
            })?;
        if let Err(e) = f.write_all(&bytes).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(SyncError::Io {
                op: "write_sync_tmp",
                source: e,
            });
        }
        drop(f);
        fs::rename(&tmp, path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            SyncError::Io {
                op: "rename_sync_json",
                source: e,
            }
        })
    }
}
