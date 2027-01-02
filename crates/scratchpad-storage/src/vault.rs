use crate::error::{StorageError, StorageResult};
use crate::format::{MAX_DOC_BYTES, canonicalize_lf, decode_wal_stream, encode_wal_frame};
use crate::fs_ops::{FsOps, LockGuard, WalHandle};
use crate::store::{
    CommitStats, StoreConfig, default_fs_ops, ensure_safe_dir_and_lock, now_unix_ms, retry_io,
    retry_io_deadline,
};
use crate::vault_model::{
    LOCAL_STATE_VERSION, LocalState, PORTABLE_SETTINGS_VERSION, PortableSettings,
    VAULT_MANIFEST_VERSION, VAULT_META_DIR, VAULT_THEMES_DIR, VAULT_TMP_DIR, VaultManifest,
    VaultSwitchMode, VaultTabEntry, is_safe_note_filename, sanitize_note_filename, sha256_hex,
};
use crate::workspace_store::{AppMetadata, StorageBackend, TabRecord, is_safe_tab_id};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const LOCAL_STATE_FILE: &str = "local-state.json";
const DEFAULT_VAULT_SUBDIR: &str = "vault";
const LOCAL_WAL_SUBDIR: &str = "wal";
const LOCAL_BACKUPS_SUBDIR: &str = "backups";
const LOCAL_SYNC_SUBDIR: &str = "sync";
const TABS_MANIFEST_FILE: &str = "tabs.json";
const PORTABLE_SETTINGS_FILE: &str = "settings.json";
const VAULT_GITIGNORE_FILE: &str = ".gitignore";
const VAULT_GITIGNORE_BODY: &str = ".tmp/\n";
const BACKUP_GENERATIONS: usize = 3;

#[derive(Debug, Clone)]
pub struct VaultConfig {
    pub store: StoreConfig,
    /// Number of commits before automatically flushing WAL to `<vault_dir>/<file>`.
    /// Defaults to `1` so debounced editor saves materialize immediately for BYO sync.
    pub flush_every_n_commits: usize,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            store: StoreConfig {
                acquire_instance_lock: false,
                ..StoreConfig::default()
            },
            flush_every_n_commits: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalDivergence {
    pub tab_id: String,
    pub file: String,
    pub base_sha256: String,
    pub wal_body: String,
    pub disk_body: String,
}

struct VaultNoteState {
    file: String,
    wal: Box<dyn WalHandle>,
    seq: u64,
    content: String,
    disk_sha256: String,
    wal_frames_since_flush: usize,
    wal_bytes_since_flush: usize,
    checkpoint_pending: bool,
}

/// Two-root storage engine separating a clean portable Markdown vault (`<vault_dir>`)
/// from machine-local lock, WAL, backups, window geometry, and update state (`<app_data_dir>`).
pub struct VaultStorage {
    pub(crate) fs: Arc<dyn FsOps>,
    pub(crate) app_data_dir: PathBuf,
    pub(crate) vault_dir: PathBuf,
    _lock: Box<dyn LockGuard>,
    pub(crate) config: VaultConfig,
    pub(crate) local_state: LocalState,
    pub(crate) portable_settings: PortableSettings,
    pub(crate) manifest: VaultManifest,
    notes: BTreeMap<String, VaultNoteState>,
    active_tab_id: String,
    tmp_gen: AtomicU64,
    wal_divergences: Vec<WalDivergence>,
    last_migration_backup: Option<PathBuf>,
}

impl VaultStorage {
    pub fn open(app_data_dir: impl AsRef<Path>) -> StorageResult<Self> {
        Self::open_with_config(
            default_fs_ops(),
            app_data_dir.as_ref().to_path_buf(),
            None,
            VaultConfig::default(),
        )
    }

    pub fn open_with_fs(fs: Arc<dyn FsOps>, app_data_dir: PathBuf) -> StorageResult<Self> {
        Self::open_with_config(fs, app_data_dir, None, VaultConfig::default())
    }

    pub fn open_with_config(
        fs: Arc<dyn FsOps>,
        app_data_dir: PathBuf,
        vault_dir_override: Option<PathBuf>,
        config: VaultConfig,
    ) -> StorageResult<Self> {
        let lock = ensure_safe_dir_and_lock(&*fs, &app_data_dir, true)?
            .expect("lock guard returned when acquire_lock=true");

        let wal_dir = app_data_dir.join(LOCAL_WAL_SUBDIR);
        let backups_dir = app_data_dir.join(LOCAL_BACKUPS_SUBDIR);
        let sync_dir = app_data_dir.join(LOCAL_SYNC_SUBDIR);
        ensure_local_subdir(&*fs, &wal_dir)?;
        ensure_local_subdir(&*fs, &backups_dir)?;
        ensure_local_subdir(&*fs, &sync_dir)?;

        let tmp_gen = AtomicU64::new(0);
        let migration_backup = crate::migration::migrate_v1_to_vault(
            &*fs,
            &app_data_dir,
            &backups_dir,
            vault_dir_override.as_deref(),
            &config.store,
        )?;
        let local_state_path = app_data_dir.join(LOCAL_STATE_FILE);

        let (mut local_state, local_state_needs_write) =
            load_local_state(&*fs, &local_state_path, &backups_dir, &config.store)?;
        if let Some(override_dir) = vault_dir_override {
            local_state.vault_dir = Some(override_dir);
        }

        let vault_dir = resolve_vault_dir(&app_data_dir, local_state.vault_dir.as_deref());
        validate_vault_not_in_local_dirs(&app_data_dir, &vault_dir)?;
        ensure_vault_layout(&*fs, &vault_dir)?;
        sweep_vault_tmp(&*fs, &vault_dir);

        let vault_backups_dir = scoped_vault_backups_dir(&backups_dir, &vault_dir);
        ensure_local_subdir(&*fs, &vault_backups_dir)?;

        let (portable_settings, settings_needs_write) =
            load_portable_settings(&*fs, &vault_dir, &vault_backups_dir, &config.store)?;

        let (manifest, manifest_needs_write) =
            load_or_init_manifest(&*fs, &vault_dir, &vault_backups_dir, &config.store)?;

        let mut notes = BTreeMap::new();
        let mut wal_divergences = Vec::new();
        for entry in &manifest.tabs {
            let (note, divergence) = open_note_state(
                &*fs,
                &vault_dir,
                &wal_dir,
                &vault_backups_dir,
                entry,
                &config.store,
            )?;
            if let Some(div) = divergence {
                wal_divergences.push(div);
            }
            notes.insert(entry.id.clone(), note);
        }

        let active_tab_id = resolve_active_tab_id(&manifest, local_state.active_tab_id.as_deref());
        local_state.active_tab_id = Some(active_tab_id.clone());

        let mut storage = Self {
            fs,
            app_data_dir,
            vault_dir,
            _lock: lock,
            config,
            local_state,
            portable_settings,
            manifest,
            notes,
            active_tab_id,
            tmp_gen,
            wal_divergences,
            last_migration_backup: migration_backup,
        };

        // Ensure every tab has its initial pure .md file materialized on a fresh vault
        // and persist initial JSON metadata when missing.
        if manifest_needs_write {
            storage.persist_manifest(None)?;
        }
        if settings_needs_write {
            storage.persist_portable_settings(None)?;
        }
        if local_state_needs_write {
            storage.persist_local_state(None)?;
        }
        let tab_ids: Vec<String> = storage.manifest.tabs.iter().map(|t| t.id.clone()).collect();
        for id in tab_ids {
            let needs_materialize = storage.notes.get(&id).is_some_and(|n| {
                n.checkpoint_pending || !storage.fs.exists(&storage.vault_dir.join(&n.file))
            });
            if needs_materialize {
                match storage.flush_note(&id, None) {
                    Ok(()) | Err(StorageError::LockTimeout { .. }) => {}
                    Err(e) => return Err(e),
                }
            }
        }

        Ok(storage)
    }

    pub fn app_data_dir(&self) -> &Path {
        &self.app_data_dir
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.vault_dir.join(VAULT_META_DIR).join(VAULT_THEMES_DIR)
    }

    pub fn is_custom_vault(&self) -> bool {
        self.local_state.vault_dir.is_some()
    }

    pub fn local_state(&self) -> &LocalState {
        &self.local_state
    }

    pub fn portable_settings(&self) -> &PortableSettings {
        &self.portable_settings
    }

    pub fn vault_manifest(&self) -> &VaultManifest {
        &self.manifest
    }

    pub fn last_migration_backup(&self) -> Option<&Path> {
        self.last_migration_backup.as_deref()
    }

    pub fn take_wal_divergences(&mut self) -> Vec<WalDivergence> {
        std::mem::take(&mut self.wal_divergences)
    }

    pub fn note_disk_sha256(&self, tab_id: &str) -> Option<&str> {
        self.notes.get(tab_id).map(|n| n.disk_sha256.as_str())
    }

    pub fn fs_ops(&self) -> Arc<dyn FsOps> {
        self.fs.clone()
    }

    pub fn store_config(&self) -> &StoreConfig {
        &self.config.store
    }

    pub fn tab_id_for_file(&self, filename: &str) -> Option<String> {
        self.manifest
            .tabs
            .iter()
            .find(|t| t.file.eq_ignore_ascii_case(filename))
            .map(|t| t.id.clone())
    }

    pub fn tab_entry_by_id(&self, tab_id: &str) -> Option<&VaultTabEntry> {
        self.manifest.tabs.iter().find(|t| t.id == tab_id)
    }

    pub fn note_content(&self, tab_id: &str) -> Option<&str> {
        self.notes.get(tab_id).map(|n| n.content.as_str())
    }

    pub fn note_is_dirty_in_wal(&self, tab_id: &str) -> bool {
        self.notes.get(tab_id).is_some_and(|n| n.checkpoint_pending)
    }

    /// Returns lightweight `(VaultRelPath, sha256)` digests for notes, manifest, and portable settings
    /// without cloning note contents or reading custom themes from disk.
    pub fn portable_file_hashes(&self) -> Vec<(crate::sync::VaultRelPath, String)> {
        let mut out = Vec::with_capacity(self.manifest.tabs.len() + 2);
        for entry in &self.manifest.tabs {
            if let Some(rel) = crate::sync::VaultRelPath::note(&entry.file) {
                let hash = self
                    .notes
                    .get(&entry.id)
                    .map(|n| {
                        if n.checkpoint_pending {
                            sha256_hex(n.content.as_bytes())
                        } else {
                            n.disk_sha256.clone()
                        }
                    })
                    .unwrap_or_else(|| sha256_hex(b""));
                out.push((rel, hash));
            }
        }
        if let Ok(tabs_json) = self.manifest.to_pretty_json() {
            out.push((
                crate::sync::VaultRelPath::tabs_manifest(),
                sha256_hex(tabs_json.as_bytes()),
            ));
        }
        if let Ok(settings_json) = self.portable_settings.to_pretty_json() {
            out.push((
                crate::sync::VaultRelPath::portable_settings(),
                sha256_hex(settings_json.as_bytes()),
            ));
        }
        out
    }

    /// Returns a snapshot of every portable vault file's canonical bytes and SHA-256 digest.
    pub fn snapshot_portable_files(
        &self,
    ) -> BTreeMap<crate::sync::VaultRelPath, (Vec<u8>, String)> {
        let mut out = BTreeMap::new();
        for entry in &self.manifest.tabs {
            if let Some(rel) = crate::sync::VaultRelPath::note(&entry.file) {
                let bytes = self
                    .notes
                    .get(&entry.id)
                    .map(|n| n.content.as_bytes().to_vec())
                    .unwrap_or_default();
                let hash = sha256_hex(&bytes);
                out.insert(rel, (bytes, hash));
            }
        }
        if let Ok(tabs_json) = self.manifest.to_pretty_json() {
            let bytes = tabs_json.into_bytes();
            let hash = sha256_hex(&bytes);
            out.insert(crate::sync::VaultRelPath::tabs_manifest(), (bytes, hash));
        }
        if let Ok(settings_json) = self.portable_settings.to_pretty_json() {
            let bytes = settings_json.into_bytes();
            let hash = sha256_hex(&bytes);
            out.insert(
                crate::sync::VaultRelPath::portable_settings(),
                (bytes, hash),
            );
        }
        let themes = self.themes_dir();
        if self.fs.exists(&themes)
            && let Ok(entries) = self.fs.list_dir(&themes)
        {
            for p in entries {
                if matches!(
                    self.fs.is_rejected_reparse_point(&p, true),
                    Ok(true) | Err(_)
                ) {
                    continue;
                }
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && let Some(rel) = crate::sync::VaultRelPath::custom_theme(name)
                    && let Ok(bytes) = self.fs.read_all(&p)
                {
                    let hash = sha256_hex(&bytes);
                    out.insert(rel, (bytes, hash));
                }
            }
        }
        out
    }

    /// Writes a vault file atomically on disk (used when applying remote HostedSync changes or conflict copies).
    pub fn write_portable_file_bytes(
        &self,
        rel: &crate::sync::VaultRelPath,
        bytes: &[u8],
    ) -> StorageResult<()> {
        let target = rel.to_fs_path(&self.vault_dir);
        if let Some(parent) = target.parent() {
            self.fs.ensure_vault_dir(parent).map_err(|e| {
                StorageError::classify_io("ensure_vault_dir", e, Some(parent.to_path_buf()))
            })?;
        }
        self.write_vault_atomic(&target, bytes, "sync-apply", None)
    }

    /// Removes a portable file on disk (used when applying remote HostedSync deletes).
    pub fn remove_portable_file(&self, rel: &crate::sync::VaultRelPath) {
        let target = rel.to_fs_path(&self.vault_dir);
        let _ = self.fs.remove_file(&target);
    }

    /// Updates an existing tab in memory after an external/remote clean update.
    pub fn apply_external_note_reload(
        &mut self,
        tab_id: &str,
        markdown: &str,
        write_to_disk: bool,
    ) -> StorageResult<String> {
        let canonical = canonicalize_lf(markdown);
        let new_hash = sha256_hex(canonical.as_bytes());
        let file = self
            .notes
            .get(tab_id)
            .map(|n| n.file.clone())
            .ok_or_else(|| StorageError::InvalidData {
                detail: format!("unknown tab id for reload: {tab_id}"),
            })?;
        if write_to_disk {
            let target = self.vault_dir.join(&file);
            self.write_vault_atomic(&target, canonical.as_bytes(), tab_id, None)?;
        }
        let wal_base_path = self.wal_dir().join(format!("{tab_id}.wal.base"));
        if let Some(note) = self.notes.get_mut(tab_id) {
            note.content = canonical;
            note.disk_sha256 = new_hash.clone();
            let _ = note.wal.truncate_and_sync(0);
            let _ = self.fs.remove_file(&wal_base_path);
            note.wal_frames_since_flush = 0;
            note.wal_bytes_since_flush = 0;
            note.checkpoint_pending = false;
        }
        Ok(new_hash)
    }

    /// Materializes a conflict copy `.md` file and registers its tab immediately after `original_tab_id`.
    pub fn create_conflict_copy_tab(
        &mut self,
        original_tab_id: &str,
        conflict_file: String,
        markdown: &str,
    ) -> StorageResult<VaultTabEntry> {
        if !is_safe_note_filename(&conflict_file) {
            return Err(StorageError::InvalidData {
                detail: "unsafe conflict copy filename".to_owned(),
            });
        }
        let canonical = canonicalize_lf(markdown);
        if canonical.len() > MAX_DOC_BYTES {
            return Err(StorageError::DocumentTooLarge {
                actual: canonical.len(),
                max: MAX_DOC_BYTES,
            });
        }
        if self.manifest.tabs.len() >= crate::workspace_store::MAX_TABS {
            return Err(StorageError::InvalidData {
                detail: "tab limit reached; cannot register conflict copy tab".to_owned(),
            });
        }
        let existing = self.existing_vault_filenames(None);
        let safe_file = if existing.contains(&conflict_file.to_ascii_lowercase()) {
            sanitize_note_filename(
                Some(strip_md_ext(&conflict_file)),
                original_tab_id,
                existing.iter().map(String::as_str),
            )
        } else {
            conflict_file
        };

        let target = self.vault_dir.join(&safe_file);
        self.write_vault_atomic(&target, canonical.as_bytes(), "conflict", None)?;

        let mut next_manifest = self.manifest.clone();
        let new_id = self.allocate_fresh_tab_id(&mut next_manifest);
        let stem = strip_md_ext(&safe_file);
        let entry = VaultTabEntry {
            id: new_id.clone(),
            file: safe_file.clone(),
            title: Some(stem.to_owned()),
            pinned: false,
        };
        let insert_idx = next_manifest
            .tabs
            .iter()
            .position(|t| t.id == original_tab_id)
            .map_or(next_manifest.tabs.len(), |idx| idx + 1);
        next_manifest.tabs.insert(insert_idx, entry.clone());
        let next_manifest = next_manifest.sanitized();

        let wal_path = self.wal_dir().join(format!("{new_id}.wal"));
        if self
            .fs
            .is_reparse_point(&wal_path)
            .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(wal_path.clone())))?
        {
            return Err(StorageError::ReparsePointRejected { path: wal_path });
        }
        let wal = retry_io("open_conflict_wal", &self.config.store, false, || {
            self.fs.open_wal(&wal_path)
        })?;
        let hash = sha256_hex(canonical.as_bytes());
        self.persist_manifest_value(&next_manifest, None)?;
        self.manifest = next_manifest;
        self.notes.insert(
            new_id.clone(),
            VaultNoteState {
                file: safe_file,
                wal,
                seq: 0,
                content: canonical,
                disk_sha256: hash,
                wal_frames_since_flush: 0,
                wal_bytes_since_flush: 0,
                checkpoint_pending: false,
            },
        );
        // Once the conflict copy is durable, safely clear any uncheckpointed WAL on the original tab.
        if let Some(orig) = self.notes.get_mut(original_tab_id)
            && !orig.checkpoint_pending
        {
            let _ = orig.wal.truncate_and_sync(0);
            let _ = self
                .fs
                .remove_file(&self.wal_dir().join(format!("{original_tab_id}.wal.base")));
        }
        Ok(entry)
    }

    /// Saves a recoverable backup in `<app_data_dir>/backups/deleted/` and removes an externally deleted tab.
    pub fn remove_externally_deleted_tab(
        &mut self,
        tab_id: &str,
        persist_manifest: bool,
    ) -> StorageResult<Option<PathBuf>> {
        self.remove_externally_deleted_tab_with_options(tab_id, persist_manifest, true)
    }

    /// Removes an externally deleted tab without immediately fabricating a replacement empty tab,
    /// letting the caller finish reconciling incoming manifest/disk files before calling `ensure_at_least_one_tab`.
    pub fn remove_externally_deleted_tab_deferred(
        &mut self,
        tab_id: &str,
        persist_manifest: bool,
    ) -> StorageResult<Option<PathBuf>> {
        self.remove_externally_deleted_tab_with_options(tab_id, persist_manifest, false)
    }

    fn remove_externally_deleted_tab_with_options(
        &mut self,
        tab_id: &str,
        persist_manifest: bool,
        ensure_non_empty: bool,
    ) -> StorageResult<Option<PathBuf>> {
        let Some(pos) = self.manifest.tabs.iter().position(|t| t.id == tab_id) else {
            return Ok(None);
        };
        let entry = self.manifest.tabs[pos].clone();
        let backup_bytes = self
            .notes
            .get(tab_id)
            .map(|n| n.content.as_bytes().to_vec())
            .unwrap_or_default();

        // Preserve a recoverable local copy under <app_data_dir>/backups/deleted/ before mutating state.
        let deleted_dir = self.backups_dir().join("deleted");
        ensure_local_subdir(&*self.fs, &deleted_dir)?;
        let stem = strip_md_ext(&entry.file);
        let seq_num = self.tmp_gen.fetch_add(1, Ordering::Relaxed);
        let backup_path = deleted_dir.join(format!("{stem}.{}.{seq_num}.md", now_unix_ms()));
        let tmp = deleted_dir.join(self.next_tmp_name("deleted"));
        self.fs
            .write_and_atomic_replace(&tmp, &backup_path, &backup_bytes)
            .map_err(|e| {
                StorageError::classify_io("backup_deleted_tab", e, Some(backup_path.clone()))
            })?;

        let mut next_manifest = self.manifest.clone();
        next_manifest.tabs.remove(pos);
        let mut replacement_note: Option<(String, VaultNoteState)> = None;
        if next_manifest.tabs.is_empty() && ensure_non_empty {
            let new_id = self.allocate_fresh_tab_id(&mut next_manifest);
            let mut existing = self.existing_vault_filenames(Some(tab_id));
            existing.insert(entry.file.to_ascii_lowercase());
            let file = sanitize_note_filename(None, &new_id, existing.iter().map(String::as_str));
            next_manifest.tabs.push(VaultTabEntry {
                id: new_id.clone(),
                file: file.clone(),
                title: None,
                pinned: false,
            });
            let wal_path = self.wal_dir().join(format!("{new_id}.wal"));
            let wal = open_checked_wal(&*self.fs, &wal_path, &self.config.store)?;
            let note_path = self.vault_dir.join(&file);
            self.write_vault_atomic(&note_path, b"", &new_id, None)?;
            replacement_note = Some((
                new_id,
                VaultNoteState {
                    file,
                    wal,
                    seq: 0,
                    content: String::new(),
                    disk_sha256: sha256_hex(b""),
                    wal_frames_since_flush: 0,
                    wal_bytes_since_flush: 0,
                    checkpoint_pending: false,
                },
            ));
        }

        let next_manifest = if next_manifest.tabs.is_empty() {
            next_manifest
        } else {
            next_manifest.sanitized()
        };
        if persist_manifest && !next_manifest.tabs.is_empty() {
            self.persist_manifest_value(&next_manifest, None)?;
        }

        if let Some((new_id, note)) = replacement_note {
            self.notes.insert(new_id, note);
        }
        self.manifest = next_manifest;
        self.notes.remove(tab_id);
        self.remove_local_wal_files(tab_id);

        if !self.manifest.tabs.is_empty() {
            let next_active = resolve_active_tab_id(&self.manifest, Some(&self.active_tab_id));
            let mut next_local = self.local_state.clone();
            next_local.active_tab_id = Some(next_active.clone());
            self.persist_local_state_value(&next_local, None)?;
            self.active_tab_id = next_active;
            self.local_state = next_local;
        }

        Ok(Some(backup_path))
    }

    /// Ensures the vault has at least one tab after deferred external deletions + manifest reconciliation.
    pub fn ensure_at_least_one_tab(&mut self, persist_manifest: bool) -> StorageResult<bool> {
        if !self.manifest.tabs.is_empty() {
            let next_active = resolve_active_tab_id(&self.manifest, Some(&self.active_tab_id));
            if self.active_tab_id != next_active
                || self.local_state.active_tab_id.as_deref() != Some(next_active.as_str())
            {
                let mut next_local = self.local_state.clone();
                next_local.active_tab_id = Some(next_active.clone());
                self.persist_local_state_value(&next_local, None)?;
                self.active_tab_id = next_active;
                self.local_state = next_local;
            }
            return Ok(false);
        }
        let mut next_manifest = self.manifest.clone();
        let new_id = self.allocate_fresh_tab_id(&mut next_manifest);
        let existing = self.existing_vault_filenames(None);
        let file = sanitize_note_filename(None, &new_id, existing.iter().map(String::as_str));
        next_manifest.tabs.push(VaultTabEntry {
            id: new_id.clone(),
            file: file.clone(),
            title: None,
            pinned: false,
        });
        let next_manifest = next_manifest.sanitized();
        let wal_path = self.wal_dir().join(format!("{new_id}.wal"));
        let wal = open_checked_wal(&*self.fs, &wal_path, &self.config.store)?;
        let note_path = self.vault_dir.join(&file);
        self.write_vault_atomic(&note_path, b"", &new_id, None)?;
        if persist_manifest {
            self.persist_manifest_value(&next_manifest, None)?;
        }
        let mut next_local = self.local_state.clone();
        next_local.active_tab_id = Some(new_id.clone());
        self.persist_local_state_value(&next_local, None)?;
        self.notes.insert(
            new_id.clone(),
            VaultNoteState {
                file,
                wal,
                seq: 0,
                content: String::new(),
                disk_sha256: sha256_hex(b""),
                wal_frames_since_flush: 0,
                wal_bytes_since_flush: 0,
                checkpoint_pending: false,
            },
        );
        self.manifest = next_manifest;
        self.active_tab_id = new_id;
        self.local_state = next_local;
        Ok(true)
    }

    /// Reconciles `VaultManifest` (e.g. after union-merge or external file adoption),
    /// opening newly discovered tabs before removing stale ones so errors leave state consistent.
    pub fn apply_reconciled_manifest(
        &mut self,
        merged: VaultManifest,
        persist_to_vault: bool,
    ) -> StorageResult<()> {
        let clean = merged.sanitized();
        let wal_dir = self.wal_dir();
        let backups_dir = self.vault_backups_dir();

        // Phase 1: open all newly discovered notes and validate renamed files before mutating self.
        struct RenamedNoteUpdate {
            id: String,
            file: String,
            reloaded: Option<(String, String)>,
        }
        let mut newly_opened: Vec<(String, VaultNoteState)> = Vec::new();
        let mut renamed_updates: Vec<RenamedNoteUpdate> = Vec::new();
        for entry in &clean.tabs {
            if let Some(existing) = self.notes.get(&entry.id) {
                if !existing.file.eq_ignore_ascii_case(&entry.file) {
                    let note_path = self.vault_dir.join(&entry.file);
                    if self
                        .fs
                        .is_rejected_reparse_point(&note_path, true)
                        .map_err(|e| {
                            StorageError::classify_io(
                                "is_rejected_reparse_point",
                                e,
                                Some(note_path.clone()),
                            )
                        })?
                    {
                        return Err(StorageError::ReparsePointRejected { path: note_path });
                    }
                    let reloaded = if self.fs.exists(&note_path)
                        && let Ok(raw) = self.fs.read_all(&note_path)
                        && raw.len() <= MAX_DOC_BYTES
                        && let Ok(text) = std::str::from_utf8(&raw)
                    {
                        let body = canonicalize_lf(text);
                        let hash = sha256_hex(body.as_bytes());
                        Some((body, hash))
                    } else {
                        None
                    };
                    renamed_updates.push(RenamedNoteUpdate {
                        id: entry.id.clone(),
                        file: entry.file.clone(),
                        reloaded,
                    });
                } else if existing.file != entry.file {
                    renamed_updates.push(RenamedNoteUpdate {
                        id: entry.id.clone(),
                        file: entry.file.clone(),
                        reloaded: None,
                    });
                }
            } else {
                let (note, div) = open_note_state(
                    &*self.fs,
                    &self.vault_dir,
                    &wal_dir,
                    &backups_dir,
                    entry,
                    &self.config.store,
                )?;
                if let Some(d) = div {
                    self.wal_divergences.push(d);
                }
                newly_opened.push((entry.id.clone(), note));
            }
        }

        if persist_to_vault {
            self.persist_manifest_value(&clean, None)?;
        }

        // Phase 2: commit in-memory updates and clean up stale tabs/WALs.
        let new_ids: HashSet<String> = clean.tabs.iter().map(|t| t.id.clone()).collect();
        let stale_ids: Vec<String> = self
            .notes
            .keys()
            .filter(|id| !new_ids.contains(*id))
            .cloned()
            .collect();
        for id in stale_ids {
            self.notes.remove(&id);
            self.remove_local_wal_files(&id);
        }
        for RenamedNoteUpdate {
            id,
            file: new_file,
            reloaded,
        } in renamed_updates
        {
            if let Some(existing) = self.notes.get_mut(&id) {
                existing.file = new_file;
                if let Some((body, hash)) = reloaded {
                    let _ = existing.wal.truncate_and_sync(0);
                    let _ = self.fs.remove_file(&wal_dir.join(format!("{id}.wal.base")));
                    existing.disk_sha256 = hash;
                    existing.content = body;
                    existing.wal_frames_since_flush = 0;
                    existing.wal_bytes_since_flush = 0;
                    existing.checkpoint_pending = false;
                }
            }
        }
        for (id, note) in newly_opened {
            self.notes.insert(id, note);
        }

        self.manifest = clean;
        let next_active = resolve_active_tab_id(&self.manifest, Some(&self.active_tab_id));
        let mut next_local = self.local_state.clone();
        next_local.active_tab_id = Some(next_active.clone());
        self.persist_local_state_value(&next_local, None)?;
        self.active_tab_id = next_active;
        self.local_state = next_local;
        Ok(())
    }

    pub fn apply_reconciled_portable_settings(
        &mut self,
        settings: PortableSettings,
        persist_to_vault: bool,
    ) -> StorageResult<()> {
        self.portable_settings = settings.sanitized();
        if persist_to_vault {
            self.persist_portable_settings(None)?;
        }
        Ok(())
    }

    pub fn list_vault_markdown_files(&self) -> Vec<String> {
        discover_vault_markdown_files(&*self.fs, &self.vault_dir)
    }

    pub fn quarantine_local_backup(&self, label: &str, bytes: &[u8]) {
        quarantine_bytes(&*self.fs, &self.backups_dir(), label, bytes);
    }

    /// Returns `true` when `target` already contains `.md` files or a `.scratchpad/` metadata folder.
    pub fn target_folder_has_existing_content(&self, target: &Path) -> bool {
        if !self.fs.exists(target) {
            return false;
        }
        if self.fs.exists(&target.join(VAULT_META_DIR)) {
            return true;
        }
        !discover_vault_markdown_files(&*self.fs, target).is_empty()
    }

    /// Returns `(conflict_tab_id, original_tab_id, conflict_file)` for every tab whose filename
    /// follows the `*.conflict-*.md` pattern, matching `original_tab_id` by stem when present.
    pub fn list_conflict_tabs(&self) -> Vec<(String, Option<String>, String)> {
        let mut out = Vec::new();
        for entry in &self.manifest.tabs {
            let lower = entry.file.to_ascii_lowercase();
            let Some(pos) = lower.find(".conflict-") else {
                continue;
            };
            if !lower.ends_with(".md") {
                continue;
            }
            let base_file = format!("{}.md", &entry.file[..pos]);
            let original_id = self
                .manifest
                .tabs
                .iter()
                .find(|t| t.id != entry.id && t.file.eq_ignore_ascii_case(&base_file))
                .map(|t| t.id.clone());
            out.push((entry.id.clone(), original_id, entry.file.clone()));
        }
        out
    }

    /// Deletes a tab and its vault `.md` file after saving a recoverable copy under `<app_data_dir>/backups/deleted/`.
    pub fn delete_tab_with_backup(&mut self, tab_id: &str) -> StorageResult<Option<PathBuf>> {
        let file = self
            .manifest
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.file.clone());
        let backup = self.remove_externally_deleted_tab(tab_id, true)?;
        if let Some(filename) = file {
            let still_tracked = self
                .manifest
                .tabs
                .iter()
                .any(|t| t.file.eq_ignore_ascii_case(&filename));
            if !still_tracked {
                let note_path = self.vault_dir.join(&filename);
                if self.fs.exists(&note_path) {
                    check_target_not_rejected_reparse(&*self.fs, &note_path)?;
                    retry_io("remove_deleted_note", &self.config.store, false, || {
                        self.fs.remove_file(&note_path)
                    })?;
                }
            }
        }
        Ok(backup)
    }

    /// Switches the active portable vault folder (or resets to `<app_data_dir>/vault` when `target_dir` is `None`).
    /// - `MoveExisting`: copies current notes, metadata, and custom themes into an empty target folder,
    ///   refusing to overwrite existing `.md` files or an existing `.scratchpad/` folder.
    /// - `OpenExisting`: attaches to an existing populated vault folder without overwriting any file or
    ///   altering this machine's local preferences (`window_*`, `pinned`, `launch_at_login`, `device_id`).
    /// - `MergeIntoExisting`: copies local notes under non-colliding filenames into a populated folder,
    ///   preserving all existing target notes and `.scratchpad/settings.json`.
    pub fn switch_vault(
        &mut self,
        target_dir: Option<PathBuf>,
        mode: VaultSwitchMode,
    ) -> StorageResult<()> {
        let target_vault_dir = resolve_vault_dir(&self.app_data_dir, target_dir.as_deref());
        validate_vault_not_in_local_dirs(&self.app_data_dir, &target_vault_dir)?;

        // Prevent self-switch / self-merge duplication regardless of path spelling or casing.
        if normalized_path_key(&target_vault_dir) == normalized_path_key(&self.vault_dir) {
            if self.local_state.vault_dir != target_dir {
                let mut next_local = self.local_state.clone();
                next_local.vault_dir = target_dir;
                self.persist_local_state_value(&next_local, None)?;
                self.local_state = next_local;
            }
            return Ok(());
        }

        if self.fs.exists(&target_vault_dir) {
            check_target_not_rejected_reparse(&*self.fs, &target_vault_dir)?;
        }

        // Ensure current local WAL edits are safely materialized before switching.
        self.checkpoint_all()?;

        let target_backups_dir = scoped_vault_backups_dir(&self.backups_dir(), &target_vault_dir);
        ensure_local_subdir(&*self.fs, &target_backups_dir)?;

        match mode {
            VaultSwitchMode::MoveExisting => {
                if self.target_folder_has_existing_content(&target_vault_dir) {
                    return Err(StorageError::InvalidData {
                        detail: "target folder already contains notes or a Scratchpad vault; use OpenExisting or MergeIntoExisting to avoid overwriting".to_owned(),
                    });
                }

                ensure_vault_layout(&*self.fs, &target_vault_dir)?;
                let target_meta = target_vault_dir.join(VAULT_META_DIR);
                let target_tmp = target_meta.join(VAULT_TMP_DIR);

                // Copy every note cleanly into target_vault_dir.
                for entry in &self.manifest.tabs {
                    let body = self
                        .notes
                        .get(&entry.id)
                        .map(|n| n.content.as_bytes())
                        .unwrap_or_default();
                    self.write_target_vault_file(
                        &target_vault_dir.join(&entry.file),
                        &target_tmp,
                        &entry.id,
                        "move_vault_note",
                        body,
                    )?;
                }

                // Copy portable manifest & settings.
                let manifest_json =
                    self.manifest
                        .to_pretty_json()
                        .map_err(|e| StorageError::InvalidData {
                            detail: format!("manifest serialize failed: {e}"),
                        })?;
                self.write_target_vault_file(
                    &target_meta.join(TABS_MANIFEST_FILE),
                    &target_tmp,
                    "tabs",
                    "move_vault_manifest",
                    manifest_json.as_bytes(),
                )?;

                let settings_json = self.portable_settings.to_pretty_json().map_err(|e| {
                    StorageError::InvalidData {
                        detail: format!("settings serialize failed: {e}"),
                    }
                })?;
                self.write_target_vault_file(
                    &target_meta.join(PORTABLE_SETTINGS_FILE),
                    &target_tmp,
                    "settings",
                    "move_vault_settings",
                    settings_json.as_bytes(),
                )?;

                // Copy custom themes if any exist in the current vault.
                copy_custom_themes_dir(
                    &*self.fs,
                    &self.themes_dir(),
                    &target_meta.join(VAULT_THEMES_DIR),
                    &target_tmp,
                    &self.config.store,
                    &self.tmp_gen,
                    true,
                )?;

                // Linearization point: persist cloned local-state before mutating in-memory state.
                let mut next_local = self.local_state.clone();
                next_local.vault_dir = target_dir;
                self.persist_local_state_value(&next_local, None)?;
                self.local_state = next_local;
                self.vault_dir = target_vault_dir;
                Ok(())
            }
            VaultSwitchMode::OpenExisting => {
                ensure_vault_layout(&*self.fs, &target_vault_dir)?;
                sweep_vault_tmp(&*self.fs, &target_vault_dir);

                let (new_portable, settings_needs_write) = load_portable_settings(
                    &*self.fs,
                    &target_vault_dir,
                    &target_backups_dir,
                    &self.config.store,
                )?;
                let (new_manifest, manifest_needs_write) = load_or_init_manifest(
                    &*self.fs,
                    &target_vault_dir,
                    &target_backups_dir,
                    &self.config.store,
                )?;

                // Write any missing target metadata before switching local-state pointer.
                let target_meta = target_vault_dir.join(VAULT_META_DIR);
                let target_tmp = target_meta.join(VAULT_TMP_DIR);
                if manifest_needs_write {
                    let manifest_json =
                        new_manifest
                            .to_pretty_json()
                            .map_err(|e| StorageError::InvalidData {
                                detail: format!("manifest serialize failed: {e}"),
                            })?;
                    self.write_target_vault_file(
                        &target_meta.join(TABS_MANIFEST_FILE),
                        &target_tmp,
                        "tabs",
                        "open_vault_manifest",
                        manifest_json.as_bytes(),
                    )?;
                }
                if settings_needs_write {
                    let settings_json =
                        new_portable
                            .to_pretty_json()
                            .map_err(|e| StorageError::InvalidData {
                                detail: format!("settings serialize failed: {e}"),
                            })?;
                    self.write_target_vault_file(
                        &target_meta.join(PORTABLE_SETTINGS_FILE),
                        &target_tmp,
                        "settings",
                        "open_vault_settings",
                        settings_json.as_bytes(),
                    )?;
                }

                self.commit_vault_reopen(
                    target_dir,
                    target_vault_dir,
                    target_backups_dir,
                    new_portable,
                    new_manifest,
                )
            }
            VaultSwitchMode::MergeIntoExisting => {
                ensure_vault_layout(&*self.fs, &target_vault_dir)?;
                sweep_vault_tmp(&*self.fs, &target_vault_dir);

                let target_meta = target_vault_dir.join(VAULT_META_DIR);
                let target_tmp = target_meta.join(VAULT_TMP_DIR);

                let target_has_settings = self.fs.exists(&target_meta.join(PORTABLE_SETTINGS_FILE));
                let (new_portable, settings_needs_write) = if target_has_settings {
                    load_portable_settings(
                        &*self.fs,
                        &target_vault_dir,
                        &target_backups_dir,
                        &self.config.store,
                    )?
                } else {
                    (self.portable_settings.clone().sanitized(), true)
                };

                let (mut merged_manifest, _) = load_or_init_manifest(
                    &*self.fs,
                    &target_vault_dir,
                    &target_backups_dir,
                    &self.config.store,
                )?;
                if merged_manifest.tabs.len() + self.manifest.tabs.len()
                    > crate::workspace_store::MAX_TABS
                {
                    return Err(StorageError::InvalidData {
                        detail: format!(
                            "merging would exceed the {} tab limit",
                            crate::workspace_store::MAX_TABS
                        ),
                    });
                }

                let mut used_files: HashSet<String> = merged_manifest
                    .tabs
                    .iter()
                    .map(|t| t.file.to_ascii_lowercase())
                    .collect();
                for existing in discover_vault_markdown_files(&*self.fs, &target_vault_dir) {
                    used_files.insert(existing.to_ascii_lowercase());
                }

                // Append every current note under a non-colliding filename (never overwriting target files),
                // skipping exact duplicates already present in the target folder (e.g. Reset copy-back).
                for entry in &self.manifest.tabs {
                    let body = self
                        .notes
                        .get(&entry.id)
                        .map(|n| n.content.as_str())
                        .unwrap_or("");
                    let existing_same_content = merged_manifest.tabs.iter().any(|t| {
                        let candidate = target_vault_dir.join(&t.file);
                        t.file.eq_ignore_ascii_case(&entry.file)
                            && matches!(
                                self.fs.is_rejected_reparse_point(&candidate, true),
                                Ok(false)
                            )
                            && self
                                .fs
                                .read_all(&candidate)
                                .ok()
                                .and_then(|b| String::from_utf8(b).ok())
                                .is_some_and(|disk| canonicalize_lf(&disk) == body)
                    });
                    if existing_same_content {
                        continue;
                    }
                    let new_id = merged_manifest.allocate_id();
                    let preferred = entry.title.as_deref().or(Some(strip_md_ext(&entry.file)));
                    let dest_file = sanitize_note_filename(
                        preferred,
                        &new_id,
                        used_files.iter().map(String::as_str),
                    );
                    used_files.insert(dest_file.to_ascii_lowercase());

                    self.write_target_vault_file(
                        &target_vault_dir.join(&dest_file),
                        &target_tmp,
                        &new_id,
                        "merge_vault_note",
                        body.as_bytes(),
                    )?;

                    let title = entry.title.clone().or_else(|| {
                        let stem = strip_md_ext(&dest_file);
                        (!stem.eq_ignore_ascii_case(&new_id)).then(|| stem.to_owned())
                    });
                    merged_manifest.tabs.push(VaultTabEntry {
                        id: new_id,
                        file: dest_file,
                        title,
                        pinned: entry.pinned,
                    });
                }

                // Copy custom themes that don't already exist in target.
                copy_custom_themes_dir(
                    &*self.fs,
                    &self.themes_dir(),
                    &target_meta.join(VAULT_THEMES_DIR),
                    &target_tmp,
                    &self.config.store,
                    &self.tmp_gen,
                    false,
                )?;

                let merged_manifest = merged_manifest.sanitized();
                let manifest_json =
                    merged_manifest
                        .to_pretty_json()
                        .map_err(|e| StorageError::InvalidData {
                            detail: format!("manifest serialize failed: {e}"),
                        })?;
                self.write_target_vault_file(
                    &target_meta.join(TABS_MANIFEST_FILE),
                    &target_tmp,
                    "tabs",
                    "merge_vault_manifest",
                    manifest_json.as_bytes(),
                )?;

                if settings_needs_write {
                    let settings_json =
                        new_portable
                            .to_pretty_json()
                            .map_err(|e| StorageError::InvalidData {
                                detail: format!("settings serialize failed: {e}"),
                            })?;
                    self.write_target_vault_file(
                        &target_meta.join(PORTABLE_SETTINGS_FILE),
                        &target_tmp,
                        "settings",
                        "merge_vault_settings",
                        settings_json.as_bytes(),
                    )?;
                }

                self.commit_vault_reopen(
                    target_dir,
                    target_vault_dir,
                    target_backups_dir,
                    new_portable,
                    merged_manifest,
                )
            }
        }
    }

    /// Reopens WAL handles for a switched vault and rolls back cleanly if opening or
    /// persisting `local-state.json` fails.
    fn commit_vault_reopen(
        &mut self,
        target_dir: Option<PathBuf>,
        target_vault_dir: PathBuf,
        target_backups_dir: PathBuf,
        new_portable: PortableSettings,
        new_manifest: VaultManifest,
    ) -> StorageResult<()> {
        let wal_dir = self.wal_dir();
        let old_backups_dir = self.vault_backups_dir();

        // Release open WAL handles (already checkpointed) before opening target WALs so Windows
        // exclusive-write handles don't collide on matching tab IDs.
        let old_ids: Vec<String> = self.notes.keys().cloned().collect();
        self.notes.clear();
        for old_id in &old_ids {
            self.remove_local_wal_files(old_id);
        }

        let mut new_notes = BTreeMap::new();
        let mut new_divs = Vec::new();
        let open_and_persist: StorageResult<(String, LocalState)> = (|| {
            for entry in &new_manifest.tabs {
                let (note, div) = open_note_state(
                    &*self.fs,
                    &target_vault_dir,
                    &wal_dir,
                    &target_backups_dir,
                    entry,
                    &self.config.store,
                )?;
                if let Some(d) = div {
                    new_divs.push(d);
                }
                new_notes.insert(entry.id.clone(), note);
            }
            let new_active =
                resolve_active_tab_id(&new_manifest, self.local_state.active_tab_id.as_deref());
            let mut next_local = self.local_state.clone();
            next_local.vault_dir = target_dir;
            next_local.active_tab_id = Some(new_active.clone());
            self.persist_local_state_value(&next_local, None)?;
            Ok((new_active, next_local))
        })();

        match open_and_persist {
            Ok((new_active, next_local)) => {
                self.local_state = next_local;
                self.vault_dir = target_vault_dir;
                self.portable_settings = new_portable;
                self.manifest = new_manifest;
                self.notes = new_notes;
                self.active_tab_id = new_active;
                self.wal_divergences = new_divs;
                Ok(())
            }
            Err(err) => {
                // Roll back: release any opened target WALs and restore old vault WAL handles.
                drop(new_notes);
                for entry in &self.manifest.tabs {
                    if let Ok((note, _)) = open_note_state(
                        &*self.fs,
                        &self.vault_dir,
                        &wal_dir,
                        &old_backups_dir,
                        entry,
                        &self.config.store,
                    ) {
                        self.notes.insert(entry.id.clone(), note);
                    }
                }
                Err(err)
            }
        }
    }

    fn vault_backups_dir(&self) -> PathBuf {
        scoped_vault_backups_dir(&self.backups_dir(), &self.vault_dir)
    }

    fn wal_dir(&self) -> PathBuf {
        self.app_data_dir.join(LOCAL_WAL_SUBDIR)
    }

    fn backups_dir(&self) -> PathBuf {
        self.app_data_dir.join(LOCAL_BACKUPS_SUBDIR)
    }

    fn vault_meta_dir(&self) -> PathBuf {
        self.vault_dir.join(VAULT_META_DIR)
    }

    fn vault_tmp_dir(&self) -> PathBuf {
        self.vault_meta_dir().join(VAULT_TMP_DIR)
    }

    fn next_tmp_name(&self, stem: &str) -> String {
        let seq_num = self.tmp_gen.fetch_add(1, Ordering::Relaxed);
        format!("{stem}.{}.{seq_num}.tmp", std::process::id())
    }

    fn write_target_vault_file(
        &self,
        dst: &Path,
        target_tmp: &Path,
        stem: &str,
        op_name: &'static str,
        data: &[u8],
    ) -> StorageResult<()> {
        check_target_not_rejected_reparse(&*self.fs, dst)?;
        retry_io(op_name, &self.config.store, false, || {
            let tmp = target_tmp.join(self.next_tmp_name(stem));
            self.fs.write_vault_file_atomic(&tmp, dst, data)
        })
    }

    fn write_vault_atomic(
        &self,
        target: &Path,
        data: &[u8],
        stem: &str,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<()> {
        if self
            .fs
            .is_rejected_reparse_point(target, true)
            .map_err(|e| {
                StorageError::classify_io(
                    "is_rejected_reparse_point",
                    e,
                    Some(target.to_path_buf()),
                )
            })?
        {
            return Err(StorageError::ReparsePointRejected {
                path: target.to_path_buf(),
            });
        }
        let tmp_dir = self.vault_tmp_dir();
        check_target_not_rejected_reparse(&*self.fs, &tmp_dir)?;
        self.fs
            .ensure_vault_dir(&tmp_dir)
            .map_err(|e| StorageError::classify_io("ensure_tmp_dir", e, Some(tmp_dir.clone())))?;
        let op = || {
            let tmp = tmp_dir.join(self.next_tmp_name(stem));
            self.fs.write_vault_file_atomic(&tmp, target, data)
        };
        match urgent_deadline {
            Some(deadline) => retry_io_deadline(
                "vault_write_atomic",
                &self.config.store,
                true,
                Some(deadline),
                op,
            ),
            None => retry_io("vault_write_atomic", &self.config.store, false, op),
        }
    }

    fn write_local_atomic(
        &self,
        target: &Path,
        data: &[u8],
        stem: &str,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<()> {
        if self.fs.is_reparse_point(target).map_err(|e| {
            StorageError::classify_io("is_reparse_point", e, Some(target.to_path_buf()))
        })? {
            return Err(StorageError::ReparsePointRejected {
                path: target.to_path_buf(),
            });
        }
        let parent = target.parent().unwrap_or(&self.app_data_dir);
        let op = || {
            let tmp = parent.join(self.next_tmp_name(stem));
            self.fs.write_and_atomic_replace(&tmp, target, data)
        };
        match urgent_deadline {
            Some(deadline) => retry_io_deadline(
                "local_write_atomic",
                &self.config.store,
                true,
                Some(deadline),
                op,
            ),
            None => retry_io("local_write_atomic", &self.config.store, false, op),
        }
    }

    fn rotate_local_backup(&self, stem: &str, existing_bytes: &[u8]) {
        let backups = self.vault_backups_dir();
        let _ = ensure_local_subdir(&*self.fs, &backups);
        for g in (2..=BACKUP_GENERATIONS).rev() {
            let prev = backups.join(format!("{stem}.bak.{}", g - 1));
            let next = backups.join(format!("{stem}.bak.{g}"));
            if self.fs.exists(&prev) {
                let _ = self.fs.move_replace(&prev, &next);
            }
        }
        let bak1 = backups.join(format!("{stem}.bak.1"));
        let tmp = backups.join(self.next_tmp_name(&format!("{stem}.bak1")));
        let _ = self
            .fs
            .write_and_atomic_replace(&tmp, &bak1, existing_bytes);
    }

    fn persist_local_state(&self, urgent_deadline: Option<Instant>) -> StorageResult<()> {
        self.persist_local_state_value(&self.local_state, urgent_deadline)
    }

    fn persist_local_state_value(
        &self,
        local_state: &LocalState,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<()> {
        let json = local_state
            .to_pretty_json()
            .map_err(|e| StorageError::InvalidData {
                detail: format!("local_state serialize failed: {e}"),
            })?;
        let target = self.app_data_dir.join(LOCAL_STATE_FILE);
        self.write_local_atomic(&target, json.as_bytes(), "local-state", urgent_deadline)
    }

    fn persist_portable_settings(&self, urgent_deadline: Option<Instant>) -> StorageResult<()> {
        self.persist_portable_settings_value(&self.portable_settings, urgent_deadline)
    }

    fn persist_portable_settings_value(
        &self,
        portable: &PortableSettings,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<()> {
        let json = portable
            .to_pretty_json()
            .map_err(|e| StorageError::InvalidData {
                detail: format!("portable_settings serialize failed: {e}"),
            })?;
        let target = self.vault_meta_dir().join(PORTABLE_SETTINGS_FILE);
        check_target_not_rejected_reparse(&*self.fs, &target)?;
        if self.fs.exists(&target)
            && let Ok(prev) = self.fs.read_all(&target)
        {
            self.rotate_local_backup("settings.json", &prev);
        }
        self.write_vault_atomic(&target, json.as_bytes(), "settings", urgent_deadline)
    }

    fn persist_manifest(&self, urgent_deadline: Option<Instant>) -> StorageResult<()> {
        self.persist_manifest_value(&self.manifest, urgent_deadline)
    }

    fn persist_manifest_value(
        &self,
        manifest: &VaultManifest,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<()> {
        let json = manifest
            .to_pretty_json()
            .map_err(|e| StorageError::InvalidData {
                detail: format!("vault_manifest serialize failed: {e}"),
            })?;
        let target = self.vault_meta_dir().join(TABS_MANIFEST_FILE);
        check_target_not_rejected_reparse(&*self.fs, &target)?;
        if self.fs.exists(&target)
            && let Ok(prev) = self.fs.read_all(&target)
        {
            self.rotate_local_backup("tabs.json", &prev);
        }
        self.write_vault_atomic(&target, json.as_bytes(), "tabs", urgent_deadline)
    }

    fn flush_note(&mut self, tab_id: &str, urgent_deadline: Option<Instant>) -> StorageResult<()> {
        let Some(note) = self.notes.get(tab_id) else {
            return Ok(());
        };
        let target = self.vault_dir.join(&note.file);
        check_target_not_rejected_reparse(&*self.fs, &target)?;
        let bytes = note.content.as_bytes().to_vec();
        let new_hash = sha256_hex(&bytes);

        if self.fs.exists(&target)
            && let Ok(prev) = self.fs.read_all(&target)
            && prev != bytes
        {
            self.rotate_local_backup(tab_id, &prev);
        }

        // Strict ordering: atomic vault replace MUST succeed before local WAL truncation.
        self.write_vault_atomic(&target, &bytes, tab_id, urgent_deadline)?;

        let wal_base_path = self.wal_dir().join(format!("{tab_id}.wal.base"));
        if let Some(note) = self.notes.get_mut(tab_id) {
            let truncate_res = match urgent_deadline {
                Some(deadline) => retry_io_deadline(
                    "truncate_wal",
                    &self.config.store,
                    true,
                    Some(deadline),
                    || note.wal.truncate_and_sync(0),
                ),
                None => retry_io("truncate_wal", &self.config.store, false, || {
                    note.wal.truncate_and_sync(0)
                }),
            };
            truncate_res?;
            note.disk_sha256 = new_hash;
            let _ = self.fs.remove_file(&wal_base_path);
            note.wal_frames_since_flush = 0;
            note.wal_bytes_since_flush = 0;
            note.checkpoint_pending = false;
        }
        Ok(())
    }

    fn write_wal_commit(&mut self, tab_id: &str, canonical: &str) -> StorageResult<CommitStats> {
        self.write_wal_commit_with_deadline(tab_id, canonical, None)
    }

    fn write_wal_commit_with_deadline(
        &mut self,
        tab_id: &str,
        canonical: &str,
        urgent_deadline: Option<Instant>,
    ) -> StorageResult<CommitStats> {
        let wal_base_path = self.wal_dir().join(format!("{tab_id}.wal.base"));
        let store_cfg = self.config.store.clone();
        let fs = self.fs.clone();
        let tmp_base = self
            .wal_dir()
            .join(self.next_tmp_name(&format!("{tab_id}.base")));

        let Some(note) = self.notes.get_mut(tab_id) else {
            return Ok(CommitStats {
                seq: 0,
                checkpointed: false,
                checkpoint_pending: false,
            });
        };

        if note.content == canonical && !note.checkpoint_pending {
            return Ok(CommitStats {
                seq: note.seq,
                checkpointed: false,
                checkpoint_pending: false,
            });
        }

        if note.content == canonical && note.checkpoint_pending {
            let seq = note.seq;
            return match self.flush_note(tab_id, urgent_deadline) {
                Ok(()) => Ok(CommitStats {
                    seq,
                    checkpointed: true,
                    checkpoint_pending: false,
                }),
                Err(StorageError::LockTimeout { .. }) => Ok(CommitStats {
                    seq,
                    checkpointed: false,
                    checkpoint_pending: true,
                }),
                Err(e) => Err(e),
            };
        }

        if note.wal_frames_since_flush == 0 {
            let _ =
                fs.write_and_atomic_replace(&tmp_base, &wal_base_path, note.disk_sha256.as_bytes());
        }

        let next_seq = note.seq.saturating_add(1).max(1);
        let frame = encode_wal_frame(next_seq, now_unix_ms(), canonical).map_err(|actual| {
            StorageError::DocumentTooLarge {
                actual,
                max: MAX_DOC_BYTES,
            }
        })?;
        match urgent_deadline {
            Some(deadline) => {
                retry_io_deadline("append_wal", &store_cfg, true, Some(deadline), || {
                    note.wal.append_and_sync(&frame)
                })?
            }
            None => retry_io("append_wal", &store_cfg, false, || {
                note.wal.append_and_sync(&frame)
            })?,
        }

        note.seq = next_seq;
        note.content = canonical.to_owned();
        note.wal_frames_since_flush += 1;
        note.wal_bytes_since_flush = note.wal_bytes_since_flush.saturating_add(frame.len());
        note.checkpoint_pending = true;

        let should_flush = urgent_deadline.is_some()
            || note.wal_frames_since_flush >= self.config.flush_every_n_commits.max(1)
            || note.wal_bytes_since_flush >= store_cfg.wal_max_bytes;

        if should_flush {
            match self.flush_note(tab_id, urgent_deadline) {
                Ok(()) => Ok(CommitStats {
                    seq: next_seq,
                    checkpointed: true,
                    checkpoint_pending: false,
                }),
                Err(StorageError::LockTimeout { .. }) => Ok(CommitStats {
                    seq: next_seq,
                    checkpointed: false,
                    checkpoint_pending: true,
                }),
                Err(e) => Err(e),
            }
        } else {
            Ok(CommitStats {
                seq: next_seq,
                checkpointed: false,
                checkpoint_pending: true,
            })
        }
    }

    fn existing_vault_filenames(&self, exclude_tab_id: Option<&str>) -> HashSet<String> {
        let mut names = HashSet::new();
        for entry in &self.manifest.tabs {
            if exclude_tab_id.is_some_and(|ex| ex == entry.id) {
                continue;
            }
            names.insert(entry.file.to_ascii_lowercase());
        }
        if let Ok(entries) = self.fs.list_dir(&self.vault_dir) {
            for p in entries {
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && name.to_ascii_lowercase().ends_with(".md")
                {
                    let is_excluded_file = exclude_tab_id
                        .and_then(|ex| self.manifest.tabs.iter().find(|t| t.id == ex))
                        .is_some_and(|t| t.file.eq_ignore_ascii_case(name));
                    if !is_excluded_file {
                        names.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
        names
    }

    fn allocate_fresh_tab_id(&self, manifest: &mut VaultManifest) -> String {
        for _ in 0..=crate::workspace_store::MAX_TABS.saturating_add(64) {
            let candidate = manifest.allocate_id();
            let in_mem = self
                .notes
                .keys()
                .any(|k| k.eq_ignore_ascii_case(&candidate));
            let on_disk = self
                .fs
                .exists(&self.vault_dir.join(format!("{candidate}.md")))
                || self
                    .fs
                    .exists(&self.wal_dir().join(format!("{candidate}.wal")));
            if !in_mem && !on_disk {
                return candidate;
            }
        }
        for n in 1u64.. {
            let candidate = format!("tab-{n}");
            let in_manifest = manifest
                .tabs
                .iter()
                .any(|t| t.id.eq_ignore_ascii_case(&candidate));
            let in_mem = self
                .notes
                .keys()
                .any(|k| k.eq_ignore_ascii_case(&candidate));
            let on_disk = self
                .fs
                .exists(&self.vault_dir.join(format!("{candidate}.md")))
                || self
                    .fs
                    .exists(&self.wal_dir().join(format!("{candidate}.wal")));
            if !in_manifest && !in_mem && !on_disk {
                manifest.next_tab_seq = n.saturating_add(1);
                return candidate;
            }
        }
        unreachable!("tab ID space cannot be exhausted")
    }

    fn remove_local_wal_files(&self, tab_id: &str) {
        let _ = self
            .fs
            .remove_file(&self.wal_dir().join(format!("{tab_id}.wal")));
        let _ = self
            .fs
            .remove_file(&self.wal_dir().join(format!("{tab_id}.wal.base")));
    }
}

impl StorageBackend for VaultStorage {
    fn load_tabs(&self) -> Vec<(TabRecord, String)> {
        self.manifest
            .tabs
            .iter()
            .map(|entry| {
                let body = self
                    .notes
                    .get(&entry.id)
                    .map(|n| n.content.clone())
                    .unwrap_or_default();
                (
                    TabRecord {
                        id: entry.id.clone(),
                        title: entry.title.clone(),
                    },
                    body,
                )
            })
            .collect()
    }

    fn active_tab_id(&self) -> &str {
        &self.active_tab_id
    }

    fn commit_tab(&mut self, id: &str, markdown: &str) -> StorageResult<CommitStats> {
        if !self.notes.contains_key(id) {
            return Ok(CommitStats {
                seq: 0,
                checkpointed: false,
                checkpoint_pending: false,
            });
        }
        let canonical = canonicalize_lf(markdown);
        if canonical.len() > MAX_DOC_BYTES {
            return Err(StorageError::DocumentTooLarge {
                actual: canonical.len(),
                max: MAX_DOC_BYTES,
            });
        }
        self.write_wal_commit(id, &canonical)
    }

    fn flush_all_urgent(
        &mut self,
        tabs: &[(String, String)],
        active_tab_id: &str,
        metadata: Option<&AppMetadata>,
    ) -> StorageResult<Vec<String>> {
        let deadline = Instant::now() + self.config.store.urgent_retry_budget;
        let mut flushed = Vec::new();
        let mut first_err: Option<StorageError> = None;

        for (id, md) in tabs {
            if !self.notes.contains_key(id) {
                continue;
            }
            let canonical = canonicalize_lf(md);
            if canonical.len() > MAX_DOC_BYTES {
                if first_err.is_none() {
                    first_err = Some(StorageError::DocumentTooLarge {
                        actual: canonical.len(),
                        max: MAX_DOC_BYTES,
                    });
                }
                continue;
            }
            let needs_write = self
                .notes
                .get(id)
                .is_some_and(|n| n.content != canonical || n.checkpoint_pending);
            if !needs_write {
                continue;
            }
            if let Err(e) = self.write_wal_commit_with_deadline(id, &canonical, Some(deadline)) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
                continue;
            }
            let still_pending = self.notes.get(id).is_some_and(|n| n.checkpoint_pending);
            if still_pending {
                if first_err.is_none() {
                    first_err = Some(StorageError::LockTimeout {
                        op: "flush_note_urgent",
                        source: std::io::Error::new(
                            std::io::ErrorKind::WouldBlock,
                            "vault file locked during urgent flush",
                        ),
                    });
                }
            } else {
                flushed.push(id.clone());
            }
        }

        if self.manifest.tabs.iter().any(|t| t.id == active_tab_id) {
            self.active_tab_id = active_tab_id.to_owned();
            self.local_state.active_tab_id = Some(active_tab_id.to_owned());
        }

        if let Some(meta) = metadata {
            let (mut new_local, new_portable) = self.local_state.split_from_app_metadata(meta);
            new_local.active_tab_id = Some(self.active_tab_id.clone());
            let portable_changed = new_portable != self.portable_settings;
            self.local_state = new_local;
            self.portable_settings = new_portable;
            if portable_changed
                && let Err(e) = self.persist_portable_settings(Some(deadline))
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }

        if let Err(e) = self.persist_local_state(Some(deadline))
            && first_err.is_none()
        {
            first_err = Some(e);
        }

        match first_err {
            Some(err) => Err(err),
            None => Ok(flushed),
        }
    }

    fn checkpoint_all(&mut self) -> StorageResult<()> {
        let ids: Vec<String> = self
            .notes
            .iter()
            .filter(|(_, n)| n.checkpoint_pending)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.flush_note(&id, None)?;
        }
        Ok(())
    }

    fn create_tab(
        &mut self,
        title: Option<String>,
        markdown: &str,
        activate: bool,
    ) -> StorageResult<TabRecord> {
        let mut next_manifest = self.manifest.clone();
        let id = self.allocate_fresh_tab_id(&mut next_manifest);
        let existing = self.existing_vault_filenames(None);
        let file =
            sanitize_note_filename(title.as_deref(), &id, existing.iter().map(String::as_str));
        let entry = VaultTabEntry {
            id: id.clone(),
            file: file.clone(),
            title: title.clone(),
            pinned: false,
        };
        next_manifest.tabs.push(entry.clone());
        next_manifest = next_manifest.sanitized();

        let created_entry = next_manifest
            .tabs
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| StorageError::InvalidData {
                detail: "tab cap reached".to_owned(),
            })?;

        let canonical = canonicalize_lf(markdown);
        if canonical.len() > MAX_DOC_BYTES {
            return Err(StorageError::DocumentTooLarge {
                actual: canonical.len(),
                max: MAX_DOC_BYTES,
            });
        }
        let wal_path = self.wal_dir().join(format!("{}.wal", created_entry.id));
        let wal = open_checked_wal(&*self.fs, &wal_path, &self.config.store)?;
        let note_path = self.vault_dir.join(&created_entry.file);
        self.write_vault_atomic(&note_path, canonical.as_bytes(), &created_entry.id, None)?;
        self.persist_manifest_value(&next_manifest, None)?;

        let mut next_local = self.local_state.clone();
        if activate {
            next_local.active_tab_id = Some(created_entry.id.clone());
            self.persist_local_state_value(&next_local, None)?;
        }

        let disk_hash = sha256_hex(canonical.as_bytes());
        self.notes.insert(
            created_entry.id.clone(),
            VaultNoteState {
                file: created_entry.file.clone(),
                wal,
                seq: 0,
                content: canonical,
                disk_sha256: disk_hash,
                wal_frames_since_flush: 0,
                wal_bytes_since_flush: 0,
                checkpoint_pending: false,
            },
        );
        self.manifest = next_manifest;
        if activate {
            self.active_tab_id = created_entry.id.clone();
            self.local_state = next_local;
        }

        Ok(TabRecord {
            id: created_entry.id,
            title: created_entry.title,
        })
    }

    fn close_tab(
        &mut self,
        id: &str,
        replacement_if_last: bool,
    ) -> StorageResult<(String, Option<TabRecord>)> {
        let Some(pos) = self.manifest.tabs.iter().position(|t| t.id == id) else {
            return Ok((self.active_tab_id.clone(), None));
        };
        let removed_entry = self.manifest.tabs[pos].clone();
        let mut next_manifest = self.manifest.clone();
        next_manifest.tabs.remove(pos);

        let mut replacement: Option<TabRecord> = None;
        let mut replacement_note: Option<(String, VaultNoteState)> = None;
        let next_active = if next_manifest.tabs.is_empty() {
            let new_id = self.allocate_fresh_tab_id(&mut next_manifest);
            let mut existing = self.existing_vault_filenames(Some(id));
            existing.insert(removed_entry.file.to_ascii_lowercase());
            let file = sanitize_note_filename(None, &new_id, existing.iter().map(String::as_str));
            next_manifest.tabs.push(VaultTabEntry {
                id: new_id.clone(),
                file: file.clone(),
                title: None,
                pinned: false,
            });
            let wal_path = self.wal_dir().join(format!("{new_id}.wal"));
            let wal = open_checked_wal(&*self.fs, &wal_path, &self.config.store)?;
            let note_path = self.vault_dir.join(&file);
            self.write_vault_atomic(&note_path, b"", &new_id, None)?;
            replacement_note = Some((
                new_id.clone(),
                VaultNoteState {
                    file,
                    wal,
                    seq: 0,
                    content: String::new(),
                    disk_sha256: sha256_hex(b""),
                    wal_frames_since_flush: 0,
                    wal_bytes_since_flush: 0,
                    checkpoint_pending: false,
                },
            ));
            if replacement_if_last {
                replacement = Some(TabRecord {
                    id: new_id.clone(),
                    title: None,
                });
            }
            new_id
        } else if self.active_tab_id == id {
            let idx = pos.min(next_manifest.tabs.len().saturating_sub(1));
            next_manifest
                .tabs
                .get(idx)
                .map(|t| t.id.clone())
                .unwrap_or_default()
        } else {
            self.active_tab_id.clone()
        };

        let clean_manifest = next_manifest.sanitized();
        self.persist_manifest_value(&clean_manifest, None)?;

        let resolved_active = resolve_active_tab_id(&clean_manifest, Some(&next_active));
        let mut next_local = self.local_state.clone();
        next_local.active_tab_id = Some(resolved_active.clone());
        self.persist_local_state_value(&next_local, None)?;

        if let Some((new_id, note)) = replacement_note {
            self.notes.insert(new_id, note);
        }
        self.manifest = clean_manifest;
        self.notes.remove(id);
        let _ = self
            .fs
            .remove_file(&self.vault_dir.join(&removed_entry.file));
        self.remove_local_wal_files(id);

        self.active_tab_id = resolved_active;
        self.local_state = next_local;

        Ok((self.active_tab_id.clone(), replacement))
    }

    fn rename_tab(&mut self, id: &str, title: Option<String>) -> StorageResult<()> {
        let Some(pos) = self.manifest.tabs.iter().position(|t| t.id == id) else {
            return Ok(());
        };
        let old_file = self.manifest.tabs[pos].file.clone();
        let existing = self.existing_vault_filenames(Some(id));
        let new_file =
            sanitize_note_filename(title.as_deref(), id, existing.iter().map(String::as_str));

        // Flush any pending WAL edits before renaming so the renamed file has the latest content.
        if self.notes.get(id).is_some_and(|n| n.checkpoint_pending) {
            self.flush_note(id, None)?;
        }

        if new_file != old_file {
            let old_path = self.vault_dir.join(&old_file);
            let new_path = self.vault_dir.join(&new_file);
            check_target_not_rejected_reparse(&*self.fs, &old_path)?;
            check_target_not_rejected_reparse(&*self.fs, &new_path)?;
            if self.fs.exists(&old_path) {
                retry_io("rename_note_file", &self.config.store, false, || {
                    self.fs.move_replace(&old_path, &new_path)
                })?;
            }
            if let Some(note) = self.notes.get_mut(id) {
                note.file = new_file.clone();
            }
        }

        let mut next_manifest = self.manifest.clone();
        next_manifest.tabs[pos].title = title;
        next_manifest.tabs[pos].file = new_file;
        self.manifest = next_manifest.sanitized();
        self.persist_manifest(None)
    }

    fn reorder_tabs(&mut self, ordered_ids: &[String], active_tab_id: &str) -> StorageResult<()> {
        let mut by_id: BTreeMap<String, VaultTabEntry> = self
            .manifest
            .tabs
            .iter()
            .cloned()
            .map(|t| (t.id.clone(), t))
            .collect();
        let mut reordered = Vec::with_capacity(self.manifest.tabs.len());
        for id in ordered_ids {
            if let Some(entry) = by_id.remove(id) {
                reordered.push(entry);
            }
        }
        reordered.extend(by_id.into_values());

        let mut next_manifest = self.manifest.clone();
        next_manifest.tabs = reordered;
        self.manifest = next_manifest.sanitized();
        self.persist_manifest(None)?;

        if self.manifest.tabs.iter().any(|t| t.id == active_tab_id) {
            self.active_tab_id = active_tab_id.to_owned();
            self.local_state.active_tab_id = Some(active_tab_id.to_owned());
            self.persist_local_state(None)?;
        }
        Ok(())
    }

    fn set_active_tab(&mut self, id: &str) -> StorageResult<()> {
        if !self.manifest.tabs.iter().any(|t| t.id == id) || self.active_tab_id == id {
            return Ok(());
        }
        // Machine-local only: avoids dirtying `.scratchpad/tabs.json` on tab clicks.
        self.active_tab_id = id.to_owned();
        self.local_state.active_tab_id = Some(id.to_owned());
        self.persist_local_state(None)
    }

    fn load_metadata(&self) -> AppMetadata {
        self.local_state.to_app_metadata(&self.portable_settings)
    }

    fn save_metadata(&mut self, meta: &AppMetadata) -> StorageResult<()> {
        let (mut new_local, new_portable) = self.local_state.split_from_app_metadata(meta);
        if new_local
            .active_tab_id
            .as_deref()
            .is_none_or(|aid| !self.manifest.tabs.iter().any(|t| t.id == aid))
        {
            new_local.active_tab_id = Some(self.active_tab_id.clone());
        } else if let Some(aid) = &new_local.active_tab_id {
            self.active_tab_id = aid.clone();
        }
        let local_changed = new_local != self.local_state;
        let portable_changed = new_portable != self.portable_settings;

        // Persist machine-local state first so an unmounted vault never blocks saving local window state.
        if local_changed {
            self.persist_local_state_value(&new_local, None)?;
            self.local_state = new_local;
        }
        if portable_changed {
            self.persist_portable_settings_value(&new_portable, None)?;
            self.portable_settings = new_portable;
        }
        Ok(())
    }

    fn as_vault(&self) -> Option<&VaultStorage> {
        Some(self)
    }

    fn as_vault_mut(&mut self) -> Option<&mut VaultStorage> {
        Some(self)
    }
}

pub(crate) fn ensure_local_subdir(fs: &dyn FsOps, dir: &Path) -> StorageResult<()> {
    if fs.exists(dir)
        && fs.is_reparse_point(dir).map_err(|e| {
            StorageError::classify_io("is_reparse_point", e, Some(dir.to_path_buf()))
        })?
    {
        return Err(StorageError::ReparsePointRejected {
            path: dir.to_path_buf(),
        });
    }
    fs.ensure_dir(dir)
        .map_err(|e| StorageError::classify_io("ensure_dir", e, Some(dir.to_path_buf())))?;
    if fs
        .is_reparse_point(dir)
        .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(dir.to_path_buf())))?
    {
        return Err(StorageError::ReparsePointRejected {
            path: dir.to_path_buf(),
        });
    }
    Ok(())
}

pub(crate) fn ensure_vault_layout(fs: &dyn FsOps, vault_dir: &Path) -> StorageResult<()> {
    if fs.exists(vault_dir)
        && fs.is_rejected_reparse_point(vault_dir, true).map_err(|e| {
            StorageError::classify_io(
                "is_rejected_reparse_point",
                e,
                Some(vault_dir.to_path_buf()),
            )
        })?
    {
        return Err(StorageError::ReparsePointRejected {
            path: vault_dir.to_path_buf(),
        });
    }
    fs.ensure_vault_dir(vault_dir).map_err(|e| {
        StorageError::classify_io("ensure_vault_dir", e, Some(vault_dir.to_path_buf()))
    })?;
    if fs.is_rejected_reparse_point(vault_dir, true).map_err(|e| {
        StorageError::classify_io(
            "is_rejected_reparse_point",
            e,
            Some(vault_dir.to_path_buf()),
        )
    })? {
        return Err(StorageError::ReparsePointRejected {
            path: vault_dir.to_path_buf(),
        });
    }

    let meta_dir = vault_dir.join(VAULT_META_DIR);
    let tmp_dir = meta_dir.join(VAULT_TMP_DIR);
    let themes_dir = meta_dir.join(VAULT_THEMES_DIR);
    // Use ensure_vault_dir for .tmp too so Windows NTFS does not inherit NOT_CONTENT_INDEXED onto renamed .md notes.
    for dir in [&meta_dir, &themes_dir, &tmp_dir] {
        if fs.exists(dir)
            && fs.is_rejected_reparse_point(dir, true).map_err(|e| {
                StorageError::classify_io("is_rejected_reparse_point", e, Some(dir.clone()))
            })?
        {
            return Err(StorageError::ReparsePointRejected { path: dir.clone() });
        }
        fs.ensure_vault_dir(dir)
            .map_err(|e| StorageError::classify_io("ensure_vault_dir", e, Some(dir.clone())))?;
        if fs.is_rejected_reparse_point(dir, true).map_err(|e| {
            StorageError::classify_io("is_rejected_reparse_point", e, Some(dir.clone()))
        })? {
            return Err(StorageError::ReparsePointRejected { path: dir.clone() });
        }
    }

    let gitignore_path = meta_dir.join(VAULT_GITIGNORE_FILE);
    if !fs.exists(&gitignore_path) {
        let tmp = meta_dir
            .join(VAULT_TMP_DIR)
            .join(format!("gitignore.{}.tmp", std::process::id()));
        let _ = fs.write_vault_file_atomic(&tmp, &gitignore_path, VAULT_GITIGNORE_BODY.as_bytes());
    }
    Ok(())
}

fn sweep_vault_tmp(fs: &dyn FsOps, vault_dir: &Path) {
    let tmp_dir = vault_dir.join(VAULT_META_DIR).join(VAULT_TMP_DIR);
    if let Ok(entries) = fs.list_dir(&tmp_dir) {
        for p in entries {
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".tmp"))
            {
                let _ = fs.remove_file(&p);
            }
        }
    }
}

pub(crate) fn resolve_vault_dir(app_data_dir: &Path, custom: Option<&Path>) -> PathBuf {
    match custom {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => app_data_dir.join(DEFAULT_VAULT_SUBDIR),
    }
}

fn resolve_active_tab_id(manifest: &VaultManifest, preferred: Option<&str>) -> String {
    if let Some(id) = preferred
        && let Some(found) = manifest.tabs.iter().find(|t| t.id.eq_ignore_ascii_case(id))
    {
        return found.id.clone();
    }
    manifest.tabs[0].id.clone()
}

static QUARANTINE_SEQ: AtomicU64 = AtomicU64::new(1);

fn quarantine_bytes(fs: &dyn FsOps, backups_dir: &Path, label: &str, bytes: &[u8]) {
    let target_dir = if backups_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("vault-"))
    {
        backups_dir.parent().unwrap_or(backups_dir)
    } else {
        backups_dir
    };
    let ts = now_unix_ms();
    let seq = QUARANTINE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dst = target_dir.join(format!("{label}.corrupt.{ts}"));
    let tmp = target_dir.join(format!(
        "{label}.corrupt.{ts}.{}.{seq}.tmp",
        std::process::id()
    ));
    let _ = fs.write_and_atomic_replace(&tmp, &dst, bytes);
}

pub(crate) fn copy_custom_themes_dir(
    fs: &dyn FsOps,
    src_themes: &Path,
    dst_themes: &Path,
    target_tmp: &Path,
    cfg: &StoreConfig,
    tmp_gen: &AtomicU64,
    overwrite_existing: bool,
) -> StorageResult<()> {
    if !fs.exists(src_themes)
        || matches!(
            fs.is_rejected_reparse_point(src_themes, true),
            Ok(true) | Err(_)
        )
    {
        return Ok(());
    }
    let Ok(entries) = fs.list_dir(src_themes) else {
        return Ok(());
    };
    for src in entries {
        if matches!(fs.is_rejected_reparse_point(&src, true), Ok(true) | Err(_)) {
            continue;
        }
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !crate::sync::is_safe_theme_filename(name) {
            continue;
        }
        let dst = dst_themes.join(name);
        if !overwrite_existing && fs.exists(&dst) {
            continue;
        }
        check_target_not_rejected_reparse(fs, &dst)?;
        if let Ok(bytes) = retry_io("read_vault_theme", cfg, false, || fs.read_all(&src)) {
            let _ = retry_io("write_vault_theme", cfg, false, || {
                let seq = tmp_gen.fetch_add(1, Ordering::Relaxed);
                let tmp = target_tmp.join(format!(
                    "theme-{}-{}-{seq}.tmp",
                    std::process::id(),
                    now_unix_ms()
                ));
                fs.write_vault_file_atomic(&tmp, &dst, &bytes)
            });
        }
    }
    Ok(())
}

fn open_checked_wal(
    fs: &dyn FsOps,
    wal_path: &Path,
    cfg: &StoreConfig,
) -> StorageResult<Box<dyn WalHandle>> {
    if fs.is_reparse_point(wal_path).map_err(|e| {
        StorageError::classify_io("is_reparse_point", e, Some(wal_path.to_path_buf()))
    })? {
        return Err(StorageError::ReparsePointRejected {
            path: wal_path.to_path_buf(),
        });
    }
    retry_io("open_wal", cfg, false, || fs.open_wal(wal_path))
}

fn strip_md_ext(name: &str) -> &str {
    if name.len() >= 3 && name[name.len() - 3..].eq_ignore_ascii_case(".md") {
        &name[..name.len() - 3]
    } else {
        name
    }
}

fn normalized_path_key(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    let joined = parts.join("/");
    if cfg!(any(windows, target_os = "macos")) {
        joined.to_ascii_lowercase()
    } else {
        joined
    }
}

fn validate_vault_not_in_local_dirs(app_data_dir: &Path, vault_dir: &Path) -> StorageResult<()> {
    let target_key = normalized_path_key(vault_dir);
    let app_key = normalized_path_key(app_data_dir);
    if target_key == app_key {
        return Err(StorageError::InvalidData {
            detail: "vault folder cannot be the local app-data root directory".to_owned(),
        });
    }
    for sub in [LOCAL_WAL_SUBDIR, LOCAL_BACKUPS_SUBDIR, LOCAL_SYNC_SUBDIR] {
        let forbidden_key = normalized_path_key(&app_data_dir.join(sub));
        if target_key == forbidden_key || target_key.starts_with(&format!("{forbidden_key}/")) {
            return Err(StorageError::InvalidData {
                detail: "vault folder cannot be placed inside local app-data subdirectories"
                    .to_owned(),
            });
        }
    }
    Ok(())
}

fn scoped_vault_backups_dir(backups_dir: &Path, vault_dir: &Path) -> PathBuf {
    let key = normalized_path_key(vault_dir);
    let digest = sha256_hex(key.as_bytes());
    backups_dir.join(format!("vault-{}", &digest[..16]))
}

fn check_target_not_rejected_reparse(fs: &dyn FsOps, path: &Path) -> StorageResult<()> {
    if fs.is_rejected_reparse_point(path, true).map_err(|e| {
        StorageError::classify_io("is_rejected_reparse_point", e, Some(path.to_path_buf()))
    })? {
        return Err(StorageError::ReparsePointRejected {
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

fn load_local_state(
    fs: &dyn FsOps,
    path: &Path,
    backups_dir: &Path,
    cfg: &StoreConfig,
) -> StorageResult<(LocalState, bool)> {
    if !fs.exists(path) {
        return Ok((
            LocalState {
                version: LOCAL_STATE_VERSION,
                ..LocalState::default()
            },
            true,
        ));
    }
    if fs
        .is_reparse_point(path)
        .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(path.to_path_buf())))?
    {
        return Err(StorageError::ReparsePointRejected {
            path: path.to_path_buf(),
        });
    }
    let bytes = retry_io("read_local_state", cfg, false, || fs.read_all(path))?;
    match serde_json::from_slice::<LocalState>(&bytes) {
        Ok(parsed) => Ok((parsed.sanitized(), false)),
        Err(_) => {
            quarantine_bytes(fs, backups_dir, LOCAL_STATE_FILE, &bytes);
            Ok((LocalState::default(), true))
        }
    }
}

fn load_portable_settings(
    fs: &dyn FsOps,
    vault_dir: &Path,
    backups_dir: &Path,
    cfg: &StoreConfig,
) -> StorageResult<(PortableSettings, bool)> {
    let path = vault_dir.join(VAULT_META_DIR).join(PORTABLE_SETTINGS_FILE);
    if !fs.exists(&path) {
        return Ok((
            PortableSettings {
                version: PORTABLE_SETTINGS_VERSION,
                ..PortableSettings::default()
            },
            true,
        ));
    }
    if fs.is_rejected_reparse_point(&path, true).map_err(|e| {
        StorageError::classify_io("is_rejected_reparse_point", e, Some(path.clone()))
    })? {
        return Err(StorageError::ReparsePointRejected { path });
    }
    let bytes = retry_io("read_portable_settings", cfg, false, || fs.read_all(&path))?;
    match serde_json::from_slice::<PortableSettings>(&bytes) {
        Ok(parsed) => Ok((parsed.sanitized(), false)),
        Err(_) => {
            quarantine_bytes(fs, backups_dir, PORTABLE_SETTINGS_FILE, &bytes);
            if let Some(recovered) =
                recover_json_backup::<PortableSettings>(fs, backups_dir, "settings.json")
            {
                Ok((recovered.sanitized(), true))
            } else {
                Ok((PortableSettings::default(), true))
            }
        }
    }
}

fn load_or_init_manifest(
    fs: &dyn FsOps,
    vault_dir: &Path,
    backups_dir: &Path,
    cfg: &StoreConfig,
) -> StorageResult<(VaultManifest, bool)> {
    let path = vault_dir.join(VAULT_META_DIR).join(TABS_MANIFEST_FILE);
    if fs.exists(&path) {
        if fs.is_rejected_reparse_point(&path, true).map_err(|e| {
            StorageError::classify_io("is_rejected_reparse_point", e, Some(path.clone()))
        })? {
            return Err(StorageError::ReparsePointRejected { path });
        }
        let bytes = retry_io("read_tabs_manifest", cfg, false, || fs.read_all(&path))?;
        if let Ok(parsed) = serde_json::from_slice::<VaultManifest>(&bytes)
            && parsed.tabs.iter().any(|t| is_safe_tab_id(&t.id))
        {
            let mut clean = parsed.sanitized();
            let adopted = adopt_untracked_markdown_files(fs, vault_dir, &mut clean);
            return Ok((clean, adopted));
        }
        quarantine_bytes(fs, backups_dir, TABS_MANIFEST_FILE, &bytes);
        if let Some(recovered) = recover_json_backup::<VaultManifest>(fs, backups_dir, "tabs.json")
            && recovered.tabs.iter().any(|t| is_safe_tab_id(&t.id))
        {
            let mut clean = recovered.sanitized();
            adopt_untracked_markdown_files(fs, vault_dir, &mut clean);
            return Ok((clean, true));
        }
    }

    let discovered = discover_vault_markdown_files(fs, vault_dir);
    if !discovered.is_empty() {
        let mut tabs = Vec::with_capacity(discovered.len());
        for (idx, file) in discovered.into_iter().enumerate() {
            let id = format!("tab-{}", idx + 1);
            let stem = strip_md_ext(&file);
            let title = if stem.eq_ignore_ascii_case(&id) {
                None
            } else {
                Some(stem.to_owned())
            };
            tabs.push(VaultTabEntry {
                id,
                file,
                title,
                pinned: false,
            });
        }
        let next_seq = (tabs.len() as u64) + 1;
        return Ok((
            VaultManifest {
                version: VAULT_MANIFEST_VERSION,
                next_tab_seq: next_seq,
                tabs,
            }
            .sanitized(),
            true,
        ));
    }

    Ok((VaultManifest::default(), true))
}

pub(crate) fn discover_vault_markdown_files(fs: &dyn FsOps, vault_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs.list_dir(vault_dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_safe_note_filename(name) {
            continue;
        }
        if matches!(fs.is_rejected_reparse_point(&p, true), Ok(true) | Err(_)) {
            continue;
        }
        files.push(name.to_owned());
    }
    files.sort_by_key(|a| a.to_ascii_lowercase());
    files
}

fn adopt_untracked_markdown_files(
    fs: &dyn FsOps,
    vault_dir: &Path,
    manifest: &mut VaultManifest,
) -> bool {
    let tracked: HashSet<String> = manifest
        .tabs
        .iter()
        .map(|t| t.file.to_ascii_lowercase())
        .collect();
    let discovered = discover_vault_markdown_files(fs, vault_dir);
    let mut added = false;
    for file in discovered {
        if tracked.contains(&file.to_ascii_lowercase()) {
            continue;
        }
        let id = manifest.allocate_id();
        let stem = strip_md_ext(&file);
        let title = if stem.eq_ignore_ascii_case(&id) {
            None
        } else {
            Some(stem.to_owned())
        };
        manifest.tabs.push(VaultTabEntry {
            id,
            file,
            title,
            pinned: false,
        });
        added = true;
    }
    if added {
        *manifest = manifest.clone().sanitized();
    }
    added
}

fn recover_json_backup<T: serde::de::DeserializeOwned>(
    fs: &dyn FsOps,
    backups_dir: &Path,
    stem: &str,
) -> Option<T> {
    for g in 1..=BACKUP_GENERATIONS {
        let bak = backups_dir.join(format!("{stem}.bak.{g}"));
        if !fs.exists(&bak) || matches!(fs.is_reparse_point(&bak), Ok(true)) {
            continue;
        }
        if let Ok(bytes) = fs.read_all(&bak)
            && let Ok(parsed) = serde_json::from_slice::<T>(&bytes)
        {
            return Some(parsed);
        }
    }
    None
}

fn open_note_state(
    fs: &dyn FsOps,
    vault_dir: &Path,
    wal_dir: &Path,
    backups_dir: &Path,
    entry: &VaultTabEntry,
    cfg: &StoreConfig,
) -> StorageResult<(VaultNoteState, Option<WalDivergence>)> {
    let note_path = vault_dir.join(&entry.file);
    if fs
        .is_rejected_reparse_point(&note_path, true)
        .map_err(|e| {
            StorageError::classify_io("is_rejected_reparse_point", e, Some(note_path.clone()))
        })?
    {
        return Err(StorageError::ReparsePointRejected { path: note_path });
    }

    let disk_exists = fs.exists(&note_path);
    let mut disk_body = String::new();
    let mut disk_was_corrupt = false;
    let mut needs_flush = false;

    if disk_exists {
        let raw = retry_io("read_note", cfg, false, || fs.read_all(&note_path))?;
        if raw.len() > MAX_DOC_BYTES {
            quarantine_bytes(fs, backups_dir, &entry.file, &raw);
            disk_body = recover_plain_backup(fs, backups_dir, &entry.id).unwrap_or_default();
            disk_was_corrupt = true;
            needs_flush = true;
        } else {
            match std::str::from_utf8(&raw) {
                Ok(text) => {
                    disk_body = canonicalize_lf(text);
                }
                Err(_) => {
                    quarantine_bytes(fs, backups_dir, &entry.file, &raw);
                    disk_body =
                        recover_plain_backup(fs, backups_dir, &entry.id).unwrap_or_default();
                    disk_was_corrupt = true;
                    needs_flush = true;
                }
            }
        }
    }

    let disk_sha256 = sha256_hex(disk_body.as_bytes());
    let wal_path = wal_dir.join(format!("{}.wal", entry.id));
    let mut wal = open_checked_wal(fs, &wal_path, cfg)?;
    let wal_bytes = retry_io("read_wal", cfg, false, || wal.read_all())?;
    let scan = decode_wal_stream(&wal_bytes);
    if scan.had_corruption {
        let _ = wal.truncate_and_sync(scan.valid_end_offset as u64);
    }

    let wal_base_path = wal_dir.join(format!("{}.wal.base", entry.id));
    let recorded_base = fs
        .exists(&wal_base_path)
        .then(|| fs.read_all(&wal_base_path).ok())
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| s.len() == 64);

    let mut content = disk_body.clone();
    let mut seq = 0u64;
    let mut divergence = None;

    if let Some(last_frame) = scan.frames.last() {
        seq = last_frame.seq;
        let wal_body = canonicalize_lf(&last_frame.body);
        if wal_body == disk_body {
            // Disk already matches WAL; truncate clean WAL.
            let _ = wal.truncate_and_sync(0);
            let _ = fs.remove_file(&wal_base_path);
        } else if let Some(base_hash) = recorded_base
            && disk_exists
            && !disk_was_corrupt
            && base_hash != disk_sha256
        {
            // External edit landed on disk while local WAL was uncheckpointed.
            // Preserve disk body intact and surface divergence without truncating WAL until materialized.
            divergence = Some(WalDivergence {
                tab_id: entry.id.clone(),
                file: entry.file.clone(),
                base_sha256: base_hash,
                wal_body,
                disk_body,
            });
        } else {
            content = wal_body;
            needs_flush = true;
        }
    }

    Ok((
        VaultNoteState {
            file: entry.file.clone(),
            wal,
            seq,
            content,
            disk_sha256,
            wal_frames_since_flush: if needs_flush { scan.frames.len() } else { 0 },
            wal_bytes_since_flush: if needs_flush {
                scan.valid_end_offset
            } else {
                0
            },
            checkpoint_pending: needs_flush,
        },
        divergence,
    ))
}

fn recover_plain_backup(fs: &dyn FsOps, backups_dir: &Path, stem: &str) -> Option<String> {
    for g in 1..=BACKUP_GENERATIONS {
        let bak = backups_dir.join(format!("{stem}.bak.{g}"));
        if !fs.exists(&bak) || matches!(fs.is_reparse_point(&bak), Ok(true)) {
            continue;
        }
        if let Ok(bytes) = fs.read_all(&bak)
            && bytes.len() <= MAX_DOC_BYTES
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            return Some(canonicalize_lf(text));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_store::{ThemeId, WindowCorner};
    use tempfile::TempDir;

    #[test]
    fn fresh_vault_creates_pure_markdown_with_zero_local_artifacts_in_vault() {
        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault
            .commit_tab("tab-1", "# Hello\r\nPlain markdown!")
            .unwrap();

        let vault_dir = vault.vault_dir().to_path_buf();
        let raw = std::fs::read_to_string(vault_dir.join("tab-1.md")).unwrap();
        assert_eq!(raw, "# Hello\nPlain markdown!");
        assert!(!raw.starts_with("---\n{"));

        // Verify zero .wal, .bak, or .lock files exist anywhere inside <vault_dir>.
        for entry in std::fs::read_dir(&vault_dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.ends_with(".wal"), "unexpected wal in vault: {name}");
            assert!(!name.contains(".bak"), "unexpected bak in vault: {name}");
            assert!(!name.ends_with(".lock"), "unexpected lock in vault: {name}");
        }
        assert!(vault_dir.join(".scratchpad/tabs.json").exists());
        assert!(vault_dir.join(".scratchpad/settings.json").exists());
        assert!(vault_dir.join(".scratchpad/.gitignore").exists());
        assert!(tmp.path().join("local-state.json").exists());
        assert!(tmp.path().join("instance.lock").exists());
    }

    #[test]
    fn rename_tab_renames_md_file_while_preserving_immutable_tab_id() {
        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault.commit_tab("tab-1", "meeting agenda").unwrap();
        vault
            .rename_tab("tab-1", Some("Weekly Sync".to_owned()))
            .unwrap();

        assert!(!vault.vault_dir().join("tab-1.md").exists());
        assert_eq!(
            std::fs::read_to_string(vault.vault_dir().join("Weekly Sync.md")).unwrap(),
            "meeting agenda"
        );
        assert_eq!(vault.vault_manifest().tabs[0].id, "tab-1");
        assert_eq!(vault.vault_manifest().tabs[0].file, "Weekly Sync.md");

        // Clearing title restores fallback <id>.md
        vault.rename_tab("tab-1", None).unwrap();
        assert!(vault.vault_dir().join("tab-1.md").exists());
        assert!(!vault.vault_dir().join("Weekly Sync.md").exists());
    }

    #[test]
    fn zero_byte_markdown_opens_cleanly_as_empty_note() {
        let tmp = TempDir::new().unwrap();
        let vault_dir = tmp.path().join("vault");
        std::fs::create_dir_all(&vault_dir).unwrap();
        std::fs::write(vault_dir.join("Empty Note.md"), b"").unwrap();

        let vault = VaultStorage::open(tmp.path()).unwrap();
        let tabs = vault.load_tabs();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].0.title.as_deref(), Some("Empty Note"));
        assert_eq!(tabs[0].1, "");
    }

    #[test]
    fn local_only_changes_do_not_dirty_vault_files() {
        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault
            .create_tab(Some("Second".to_owned()), "two", false)
            .unwrap();

        let tabs_before = std::fs::read(vault.vault_dir().join(".scratchpad/tabs.json")).unwrap();
        let settings_before =
            std::fs::read(vault.vault_dir().join(".scratchpad/settings.json")).unwrap();

        // Clicking a different tab and resizing the window must stay machine-local.
        vault.set_active_tab("tab-2").unwrap();
        let mut meta = vault.load_metadata();
        meta.window_width = 820.0;
        meta.settings.window_corner = WindowCorner::TopLeft;
        vault.save_metadata(&meta).unwrap();

        assert_eq!(
            std::fs::read(vault.vault_dir().join(".scratchpad/tabs.json")).unwrap(),
            tabs_before
        );
        assert_eq!(
            std::fs::read(vault.vault_dir().join(".scratchpad/settings.json")).unwrap(),
            settings_before
        );

        // Changing a portable setting updates .scratchpad/settings.json.
        meta.settings.theme_id = ThemeId::paper();
        vault.save_metadata(&meta).unwrap();
        let settings_after =
            std::fs::read_to_string(vault.vault_dir().join(".scratchpad/settings.json")).unwrap();
        assert!(settings_after.contains("\"paper\""));
    }

    #[test]
    fn wal_recovery_surfaces_divergence_instead_of_overwriting_external_edit() {
        let tmp = TempDir::new().unwrap();
        {
            let cfg = VaultConfig {
                flush_every_n_commits: 100, // keep commit in local WAL only
                ..VaultConfig::default()
            };
            let mut vault = VaultStorage::open_with_config(
                default_fs_ops(),
                tmp.path().to_path_buf(),
                None,
                cfg,
            )
            .unwrap();
            vault.commit_tab("tab-1", "initial").unwrap();
            vault.checkpoint_all().unwrap();
            // Now commit locally into WAL without flushing to vault.
            vault.commit_tab("tab-1", "local wal edit").unwrap();
        }
        // Simulate external edit (Dropbox/Git) modifying tab-1.md while app was closed.
        std::fs::write(tmp.path().join("vault/tab-1.md"), "external dropbox edit").unwrap();

        let mut reopened = VaultStorage::open(tmp.path()).unwrap();
        let divs = reopened.take_wal_divergences();
        assert_eq!(divs.len(), 1);
        assert_eq!(divs[0].wal_body, "local wal edit");
        assert_eq!(divs[0].disk_body, "external dropbox edit");
        assert_eq!(
            std::fs::read_to_string(reopened.vault_dir().join("tab-1.md")).unwrap(),
            "external dropbox edit"
        );
    }

    #[test]
    fn urgent_flush_recovers_from_local_wal_after_unflushed_commit() {
        let tmp = TempDir::new().unwrap();
        {
            let cfg = VaultConfig {
                flush_every_n_commits: 100,
                ..VaultConfig::default()
            };
            let mut vault = VaultStorage::open_with_config(
                default_fs_ops(),
                tmp.path().to_path_buf(),
                None,
                cfg,
            )
            .unwrap();
            vault.commit_tab("tab-1", "wal-only crash edit").unwrap();
            // Drop without checkpointing to simulate abrupt crash.
        }
        let reopened = VaultStorage::open(tmp.path()).unwrap();
        assert_eq!(reopened.load_tabs()[0].1, "wal-only crash edit");
        assert_eq!(
            std::fs::read_to_string(reopened.vault_dir().join("tab-1.md")).unwrap(),
            "wal-only crash edit"
        );
        // Ensure zero pending frames remain after recovery checkpoint.
        assert_eq!(
            std::fs::metadata(tmp.path().join("wal/tab-1.wal"))
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn merge_into_existing_preserves_target_files_and_appends_local_notes_without_overwrite() {
        let app_a = TempDir::new().unwrap();
        let shared_dir = TempDir::new().unwrap();

        // Populate shared_dir with an existing note named tab-1.md and portable settings.
        std::fs::create_dir_all(shared_dir.path().join(".scratchpad")).unwrap();
        std::fs::write(shared_dir.path().join("tab-1.md"), "remote note").unwrap();
        std::fs::write(
            shared_dir.path().join(".scratchpad/settings.json"),
            r#"{"version":1,"theme_id":"paper","font_family":"system","font_size":15.0,"font_weight":400,"content_max_width":0.0}"#,
        )
        .unwrap();

        let mut vault = VaultStorage::open(app_a.path()).unwrap();
        vault.commit_tab("tab-1", "local note").unwrap();
        assert!(vault.target_folder_has_existing_content(shared_dir.path()));

        // MoveExisting must refuse; MergeIntoExisting must preserve both.
        assert!(
            vault
                .switch_vault(
                    Some(shared_dir.path().to_path_buf()),
                    VaultSwitchMode::MoveExisting
                )
                .is_err()
        );
        vault
            .switch_vault(
                Some(shared_dir.path().to_path_buf()),
                VaultSwitchMode::MergeIntoExisting,
            )
            .unwrap();

        let tabs = vault.load_tabs();
        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().any(|(_, body)| body == "remote note"));
        assert!(tabs.iter().any(|(_, body)| body == "local note"));
        assert_eq!(
            std::fs::read_to_string(shared_dir.path().join("tab-1.md")).unwrap(),
            "remote note"
        );
        assert_eq!(vault.portable_settings().theme_id.as_str(), "paper");
    }

    #[test]
    fn delete_tab_with_backup_removes_conflict_file_and_saves_backup() {
        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault.commit_tab("tab-1", "original body").unwrap();
        let conflict = vault
            .create_conflict_copy_tab(
                "tab-1",
                "tab-1.conflict-dev-20270101-120000.md".to_owned(),
                "conflict body",
            )
            .unwrap();

        let conflicts = vault.list_conflict_tabs();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].0, conflict.id);
        assert_eq!(conflicts[0].1.as_deref(), Some("tab-1"));

        let backup = vault
            .delete_tab_with_backup(&conflict.id)
            .unwrap()
            .expect("backup path");
        assert!(backup.exists());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "conflict body");
        assert!(
            !vault
                .vault_dir()
                .join("tab-1.conflict-dev-20270101-120000.md")
                .exists()
        );
        assert!(vault.list_conflict_tabs().is_empty());
    }

    #[test]
    fn cross_vault_backups_never_leak_into_switched_corrupt_vault() {
        let app_dir = TempDir::new().unwrap();
        let vault_b_dir = TempDir::new().unwrap();

        let mut vault = VaultStorage::open(app_dir.path()).unwrap();
        vault.commit_tab("tab-1", "Vault A private secret").unwrap();
        vault
            .commit_tab("tab-1", "Vault A private secret v2")
            .unwrap();

        // Vault B has a corrupt non-UTF-8 tab-1.md and valid tabs.json.
        std::fs::create_dir_all(vault_b_dir.path().join(".scratchpad")).unwrap();
        std::fs::write(vault_b_dir.path().join("tab-1.md"), [0xFF, 0xFE, 0x00]).unwrap();
        std::fs::write(
            vault_b_dir.path().join(".scratchpad/tabs.json"),
            r#"{"version":1,"next_tab_seq":2,"tabs":[{"id":"tab-1","file":"tab-1.md"}]}"#,
        )
        .unwrap();

        vault
            .switch_vault(
                Some(vault_b_dir.path().to_path_buf()),
                VaultSwitchMode::OpenExisting,
            )
            .unwrap();

        let tabs = vault.load_tabs();
        assert_eq!(tabs.len(), 1);
        assert!(
            !tabs[0].1.contains("Vault A"),
            "Vault A backup must never leak into Vault B"
        );
    }

    #[test]
    fn close_last_tab_without_replacement_flag_keeps_notes_and_manifest_in_sync() {
        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        let (active_id, _) = vault.close_tab("tab-1", false).unwrap();
        vault
            .commit_tab(&active_id, "survives after close")
            .unwrap();
        assert_eq!(vault.load_tabs()[0].1, "survives after close");
    }

    #[test]
    fn cycle1_security_and_edge_invariants_hold() {
        assert!(!is_safe_note_filename("CON .foo.md"));

        let tmp = TempDir::new().unwrap();
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        assert!(
            vault
                .create_conflict_copy_tab("tab-1", "../escape.md".to_owned(), "bad")
                .is_err()
        );

        // Self-merge using explicit path to default vault must not duplicate notes.
        let default_path = tmp.path().join("vault");
        vault
            .switch_vault(Some(default_path), VaultSwitchMode::MergeIntoExisting)
            .unwrap();
        assert_eq!(vault.load_tabs().len(), 1);

        // u64::MAX tab sequence must not infinite-loop.
        let mut manifest = VaultManifest {
            version: VAULT_MANIFEST_VERSION,
            next_tab_seq: u64::MAX,
            tabs: vec![VaultTabEntry {
                id: format!("tab-{}", u64::MAX),
                file: "a.md".to_owned(),
                title: None,
                pinned: false,
            }],
        };
        let next = manifest.allocate_id();
        assert_eq!(next, "tab-1");
    }
}
