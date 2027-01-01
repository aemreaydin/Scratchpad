pub mod folder;
pub mod ledger;
pub mod merge;
pub mod provider;

pub use folder::FolderSyncProvider;
pub use ledger::{
    ChangeDisposition, LedgerEntry, SYNC_LEDGER_VERSION, SyncLedger, VaultFileKind, VaultRelPath,
    classify_change, is_ignored_vault_entry, is_safe_theme_filename, is_vault_themes_dir,
    is_vault_tmp_path,
};
pub use merge::{
    conflict_note_filename, conflict_theme_filename, format_conflict_timestamp,
    is_conflict_note_filename, merge_vault_manifests, parse_incoming_portable_settings,
};
pub use provider::{
    LocalChange, LocalChangeKind, PullBatch, PushItemOutcome, RemoteChange, RemoteChangeKind,
    SyncError, SyncProvider, SyncProviderKind, SyncResult, SyncStatus,
};

use crate::format::canonicalize_lf;
use crate::store::now_unix_ms;
use crate::vault::VaultStorage;
use crate::vault_model::{PortableSettings, VaultManifest, sha256_canonical_markdown, sha256_hex};
use crate::workspace_store::{StorageBackend, TabRecord};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveDirtyNote {
    pub tab_id: String,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SyncEvent {
    StatusChanged(SyncStatus),
    TabReloaded {
        tab_id: String,
        markdown: String,
        title: Option<String>,
        file: String,
    },
    TabsReconciled {
        tabs: Vec<(TabRecord, String)>,
        active_tab_id: String,
    },
    TabRemovedExternally {
        tab_id: String,
    },
    ConflictCreated {
        original_tab_id: String,
        conflict_tab_id: String,
        conflict_file: String,
    },
    SettingsReloaded(PortableSettings),
    ThemesReloaded,
    SyncWarning(String),
}

/// Core reconciliation engine shared identically by Phase 1 (`FolderSyncProvider`)
/// and Phase 2 (`HostedSyncProvider`).
pub struct SyncEngine {
    ledger: SyncLedger,
}

impl SyncEngine {
    pub fn open(vault: &VaultStorage) -> SyncResult<Self> {
        let mut ledger =
            SyncLedger::load(&*vault.fs_ops(), vault.app_data_dir(), vault.store_config())?;
        let was_empty = ledger.entries.is_empty();
        if was_empty {
            seed_ledger_from_vault(vault, &mut ledger);
            let _ = ledger.save(&*vault.fs_ops(), vault.app_data_dir(), vault.store_config());
        }
        Ok(Self { ledger })
    }

    pub fn ledger(&self) -> &SyncLedger {
        &self.ledger
    }

    /// Resets the ledger (e.g. after switching vaults) and seeds it from the new vault's disk state.
    pub fn reset_for_vault(&mut self, vault: &VaultStorage) -> SyncResult<()> {
        self.ledger = SyncLedger::default();
        seed_ledger_from_vault(vault, &mut self.ledger);
        self.ledger
            .save(&*vault.fs_ops(), vault.app_data_dir(), vault.store_config())?;
        Ok(())
    }

    /// Records the current vault's files into the ledger for self-write echo suppression
    /// (used in Phase 1 `FolderByo` / `LocalOnly` immediately after local saves).
    pub fn record_local_vault_state(&mut self, vault: &VaultStorage) -> SyncResult<()> {
        let fs = vault.fs_ops();
        let snapshot = vault.snapshot_portable_files();
        let mut live_paths = BTreeSet::new();
        for (rel, (_bytes, sha256)) in snapshot {
            let full = rel.to_fs_path(vault.vault_dir());
            if let Ok(stat) = fs.file_stat(&full) {
                let prev_rev = self.ledger.base_remote_rev(&rel);
                self.ledger.record_synced(
                    rel.clone(),
                    sha256,
                    stat.size_bytes,
                    stat.mtime_unix_ms,
                    prev_rev,
                );
                live_paths.insert(rel);
            }
        }
        // Mark any files removed locally as deleted in the ledger so pull_changes doesn't misclassify.
        let tracked: Vec<VaultRelPath> = self.ledger.entries.keys().cloned().collect();
        for rel in tracked {
            if !live_paths.contains(&rel) && !self.ledger.entries[&rel].deleted {
                let prev_rev = self.ledger.base_remote_rev(&rel);
                self.ledger.record_deleted(rel, prev_rev);
            }
        }
        self.ledger
            .save(&*fs, vault.app_data_dir(), vault.store_config())?;
        Ok(())
    }

    /// Runs a full pull → 3-way classify → merge/conflict → push → ledger-save cycle.
    pub fn reconcile(
        &mut self,
        vault: &mut VaultStorage,
        provider: &dyn SyncProvider,
        active_dirty: Option<&ActiveDirtyNote>,
    ) -> SyncResult<Vec<SyncEvent>> {
        let mut events = Vec::new();
        let is_hosted = provider.kind() == SyncProviderKind::Hosted;

        // 1. Materialize any startup WAL divergences discovered when VaultStorage opened.
        for div in vault.take_wal_divergences() {
            let existing = vault.list_vault_markdown_files();
            let conflict_file = conflict_note_filename(
                &div.file,
                &vault.local_state().device_id,
                now_unix_ms(),
                existing.iter().map(String::as_str),
            );
            let entry = vault.create_conflict_copy_tab(
                &div.tab_id,
                conflict_file.clone(),
                &div.wal_body,
            )?;
            events.push(SyncEvent::ConflictCreated {
                original_tab_id: div.tab_id,
                conflict_tab_id: entry.id,
                conflict_file,
            });
        }

        if !provider.is_available() {
            events.push(SyncEvent::StatusChanged(SyncStatus::FolderUnavailable {
                reason: "vault folder is currently unreachable".to_owned(),
            }));
            return Ok(events);
        }

        // 2. Pull all pending batches (supports paginated Phase 2 cursors).
        let mut pulled_changes: Vec<RemoteChange> = Vec::new();
        let mut cursor = self.ledger.remote_cursor.clone();
        loop {
            let batch = provider.pull_changes(cursor.as_deref(), &self.ledger)?;
            pulled_changes.extend(batch.changes);
            if let Some(next) = batch.next_cursor {
                cursor = Some(next);
            }
            if !batch.has_more {
                break;
            }
        }
        self.ledger.remote_cursor = cursor;

        // Order incoming changes deterministically: notes first, then settings/themes, then tabs.json last
        // so tabs.json union-merge sees every newly added or removed .md file on disk.
        let mut note_changes = Vec::new();
        let mut manifest_changes = Vec::new();
        let mut settings_changes = Vec::new();
        let mut theme_changes = Vec::new();
        for ch in pulled_changes {
            match ch.path.kind() {
                VaultFileKind::Note => note_changes.push(ch),
                VaultFileKind::TabsManifest => manifest_changes.push(ch),
                VaultFileKind::PortableSettings => settings_changes.push(ch),
                VaultFileKind::CustomTheme => theme_changes.push(ch),
            }
        }

        let mut tabs_changed = false;

        for change in note_changes {
            self.apply_remote_note_change(
                vault,
                change,
                is_hosted,
                active_dirty,
                &mut tabs_changed,
                &mut events,
            )?;
        }

        for change in settings_changes {
            self.apply_remote_settings_change(vault, change, is_hosted, &mut events)?;
        }

        for change in theme_changes {
            self.apply_remote_theme_change(vault, change, is_hosted, &mut events)?;
        }

        for change in manifest_changes {
            self.apply_remote_manifest_change(
                vault,
                change,
                is_hosted,
                &mut tabs_changed,
                &mut events,
            )?;
        }

        // Adopt any newly added external *.md files that arrived without a tabs.json update
        // (e.g., created in VS Code or Dropbox's own native conflicted copy).
        let disk_mds = vault.list_vault_markdown_files();
        let merged =
            merge_vault_manifests(vault.vault_manifest(), vault.vault_manifest(), &disk_mds);
        if merged.tabs != vault.vault_manifest().tabs {
            vault.apply_reconciled_manifest(merged, true)?;
            tabs_changed = true;
        }

        if tabs_changed {
            events.push(SyncEvent::TabsReconciled {
                tabs: vault.load_tabs(),
                active_tab_id: vault.active_tab_id().to_owned(),
            });
        }

        // 3. Push local-only changes for remote providers (Phase 2 HostedSyncProvider)
        // and any conflict/merged artifacts not yet reflected on the provider.
        if is_hosted {
            self.push_hosted_local_changes(vault, provider, active_dirty, &mut events)?;
        } else {
            // In FolderByo, refresh ledger entries for any vault files we created/updated during reconcile
            // (conflict copies, merged tabs.json) so the next watcher event is a clean NoOp.
            self.record_local_vault_state(vault)?;
        }

        self.ledger
            .save(&*vault.fs_ops(), vault.app_data_dir(), vault.store_config())?;

        let conflict_count = vault
            .vault_manifest()
            .tabs
            .iter()
            .filter(|t| is_conflict_note_filename(&t.file))
            .count();
        let status = if conflict_count > 0 {
            SyncStatus::ConflictCount(conflict_count)
        } else {
            SyncStatus::Idle
        };
        events.push(SyncEvent::StatusChanged(status));

        Ok(events)
    }

    fn apply_remote_note_change(
        &mut self,
        vault: &mut VaultStorage,
        change: RemoteChange,
        write_to_disk: bool,
        active_dirty: Option<&ActiveDirtyNote>,
        tabs_changed: &mut bool,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        let filename = change.path.filename().to_owned();
        let existing_tab_id = vault.tab_id_for_file(&filename);
        let base_hash = self.ledger.base_hash(&change.path).map(str::to_owned);
        let incoming_hash = change.incoming_sha256().map(str::to_owned);

        let (local_hash, local_body, is_active_dirty) = match &existing_tab_id {
            Some(tid) => {
                if let Some(dirty) = active_dirty
                    && dirty.tab_id == *tid
                {
                    let h = sha256_canonical_markdown(&dirty.markdown);
                    (Some(h), Some(canonicalize_lf(&dirty.markdown)), true)
                } else {
                    let body = vault.note_content(tid).unwrap_or_default().to_owned();
                    let h = sha256_hex(body.as_bytes());
                    (Some(h), Some(body), false)
                }
            }
            None => (None, None, false),
        };

        let disposition = classify_change(
            base_hash.as_deref(),
            local_hash.as_deref(),
            incoming_hash.as_deref(),
        );

        match disposition {
            ChangeDisposition::NoOp | ChangeDisposition::Converged => {
                self.record_remote_change_in_ledger(vault, &change);
            }
            ChangeDisposition::PushLocal => {
                // Local-only edit: will be pushed in step 3 for HostedSyncProvider.
            }
            ChangeDisposition::ApplyIncoming => match &change.kind {
                RemoteChangeKind::Upsert { bytes, .. } => {
                    let Ok(raw_text) = std::str::from_utf8(bytes) else {
                        vault.quarantine_local_backup(&filename, bytes);
                        events.push(SyncEvent::SyncWarning(format!(
                            "Quarantined non-UTF-8 external note: {filename}"
                        )));
                        return Ok(());
                    };
                    let canonical = canonicalize_lf(raw_text);
                    if let Some(tid) = existing_tab_id {
                        vault.apply_external_note_reload(&tid, &canonical, write_to_disk)?;
                        let title = vault.tab_entry_by_id(&tid).and_then(|e| e.title.clone());
                        events.push(SyncEvent::TabReloaded {
                            tab_id: tid,
                            markdown: canonical,
                            title,
                            file: filename,
                        });
                    } else {
                        if write_to_disk {
                            vault.write_portable_file_bytes(&change.path, canonical.as_bytes())?;
                        }
                        *tabs_changed = true;
                    }
                    self.record_remote_change_in_ledger(vault, &change);
                }
                RemoteChangeKind::Delete { remote_rev } => {
                    if write_to_disk {
                        vault.remove_portable_file(&change.path);
                    }
                    if let Some(tid) = existing_tab_id {
                        vault.remove_externally_deleted_tab(&tid, !write_to_disk)?;
                        *tabs_changed = true;
                        events.push(SyncEvent::TabRemovedExternally { tab_id: tid });
                    }
                    self.ledger.record_deleted(change.path, *remote_rev);
                }
            },
            ChangeDisposition::Conflict => match &change.kind {
                RemoteChangeKind::Upsert { bytes, .. } => {
                    let Ok(raw_text) = std::str::from_utf8(bytes) else {
                        vault.quarantine_local_backup(&filename, bytes);
                        events.push(SyncEvent::SyncWarning(format!(
                            "Quarantined non-UTF-8 conflicting note: {filename}"
                        )));
                        return Ok(());
                    };
                    let incoming_text = canonicalize_lf(raw_text);
                    let existing_files = vault.list_vault_markdown_files();

                    if is_active_dirty {
                        // Mid-typing protection: keep user's active buffer untouched and save incoming copy.
                        let conflict_file = conflict_note_filename(
                            &filename,
                            "external",
                            now_unix_ms(),
                            existing_files.iter().map(String::as_str),
                        );
                        let orig_id =
                            existing_tab_id.unwrap_or_else(|| vault.active_tab_id().to_owned());
                        let entry = vault.create_conflict_copy_tab(
                            &orig_id,
                            conflict_file.clone(),
                            &incoming_text,
                        )?;
                        *tabs_changed = true;
                        events.push(SyncEvent::ConflictCreated {
                            original_tab_id: orig_id,
                            conflict_tab_id: entry.id,
                            conflict_file,
                        });
                        // Update ledger base to incoming so user's next flush wins cleanly without re-conflicting.
                        self.record_remote_change_in_ledger(vault, &change);
                    } else {
                        // Offline/inactive divergence: local diverged copy becomes conflict file, incoming becomes canonical.
                        let conflict_file = conflict_note_filename(
                            &filename,
                            &vault.local_state().device_id,
                            now_unix_ms(),
                            existing_files.iter().map(String::as_str),
                        );
                        let orig_id = existing_tab_id
                            .clone()
                            .unwrap_or_else(|| vault.active_tab_id().to_owned());
                        let local_text = local_body.unwrap_or_default();
                        let entry = vault.create_conflict_copy_tab(
                            &orig_id,
                            conflict_file.clone(),
                            &local_text,
                        )?;
                        if let Some(tid) = existing_tab_id {
                            vault.apply_external_note_reload(
                                &tid,
                                &incoming_text,
                                write_to_disk,
                            )?;
                            let title = vault.tab_entry_by_id(&tid).and_then(|e| e.title.clone());
                            events.push(SyncEvent::TabReloaded {
                                tab_id: tid,
                                markdown: incoming_text,
                                title,
                                file: filename,
                            });
                        } else if write_to_disk {
                            vault.write_portable_file_bytes(
                                &change.path,
                                incoming_text.as_bytes(),
                            )?;
                        }
                        *tabs_changed = true;
                        events.push(SyncEvent::ConflictCreated {
                            original_tab_id: orig_id,
                            conflict_tab_id: entry.id,
                            conflict_file,
                        });
                        self.record_remote_change_in_ledger(vault, &change);
                    }
                }
                RemoteChangeKind::Delete { remote_rev } => {
                    // External delete collided with unsaved local edits: preserve local note on disk!
                    if let Some(body) = local_body {
                        vault.write_portable_file_bytes(&change.path, body.as_bytes())?;
                        let hash = sha256_hex(body.as_bytes());
                        if let Some(tid) = existing_tab_id {
                            let _ = vault.apply_external_note_reload(&tid, &body, false);
                        }
                        let stat = vault
                            .fs_ops()
                            .file_stat(&change.path.to_fs_path(vault.vault_dir()))
                            .unwrap_or(crate::fs_ops::FileStat {
                                size_bytes: body.len() as u64,
                                mtime_unix_ms: 0,
                            });
                        self.ledger.record_synced(
                            change.path,
                            hash,
                            stat.size_bytes,
                            stat.mtime_unix_ms,
                            *remote_rev,
                        );
                        events.push(SyncEvent::SyncWarning(format!(
                            "Preserved local edits to externally deleted note: {filename}"
                        )));
                    }
                }
            },
        }
        Ok(())
    }

    fn apply_remote_manifest_change(
        &mut self,
        vault: &mut VaultStorage,
        change: RemoteChange,
        write_to_disk: bool,
        tabs_changed: &mut bool,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        match &change.kind {
            RemoteChangeKind::Upsert { bytes, .. } => {
                let Ok(incoming_manifest) = serde_json::from_slice::<VaultManifest>(bytes) else {
                    vault.quarantine_local_backup("tabs.json", bytes);
                    events.push(SyncEvent::SyncWarning(
                        "Quarantined corrupt external tabs.json".to_owned(),
                    ));
                    return Ok(());
                };
                let disk_mds = vault.list_vault_markdown_files();
                let merged =
                    merge_vault_manifests(vault.vault_manifest(), &incoming_manifest, &disk_mds);
                let persist = write_to_disk || merged != incoming_manifest.sanitized();
                if merged != *vault.vault_manifest() || persist {
                    vault.apply_reconciled_manifest(merged, persist)?;
                    *tabs_changed = true;
                }
                self.record_remote_change_in_ledger(vault, &change);
            }
            RemoteChangeKind::Delete { .. } => {
                // Never drop tabs just because tabs.json was deleted externally; rebuild from disk .md files.
                let disk_mds = vault.list_vault_markdown_files();
                let rebuilt = merge_vault_manifests(
                    vault.vault_manifest(),
                    &VaultManifest::default(),
                    &disk_mds,
                );
                vault.apply_reconciled_manifest(rebuilt, true)?;
                *tabs_changed = true;
            }
        }
        Ok(())
    }

    fn apply_remote_settings_change(
        &mut self,
        vault: &mut VaultStorage,
        change: RemoteChange,
        write_to_disk: bool,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        if let RemoteChangeKind::Upsert { bytes, .. } = &change.kind {
            if let Some(parsed) = parse_incoming_portable_settings(bytes) {
                let changed = parsed != *vault.portable_settings();
                vault.apply_reconciled_portable_settings(parsed.clone(), write_to_disk)?;
                self.record_remote_change_in_ledger(vault, &change);
                if changed {
                    events.push(SyncEvent::SettingsReloaded(parsed));
                }
            } else {
                vault.quarantine_local_backup("settings.json", bytes);
                events.push(SyncEvent::SyncWarning(
                    "Quarantined corrupt external settings.json".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn apply_remote_theme_change(
        &mut self,
        vault: &mut VaultStorage,
        change: RemoteChange,
        write_to_disk: bool,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        if !write_to_disk {
            // In FolderByo, pull_changes already confirmed the vault disk file changed vs ledger.
            match &change.kind {
                RemoteChangeKind::Upsert { .. } => {
                    self.record_remote_change_in_ledger(vault, &change);
                }
                RemoteChangeKind::Delete { remote_rev } => {
                    self.ledger.record_deleted(change.path, *remote_rev);
                }
            }
            events.push(SyncEvent::ThemesReloaded);
            return Ok(());
        }

        let base_hash = self.ledger.base_hash(&change.path).map(str::to_owned);
        let full_path = change.path.to_fs_path(vault.vault_dir());
        let local_bytes = if vault.fs_ops().exists(&full_path) {
            vault.fs_ops().read_all(&full_path).ok()
        } else {
            None
        };
        let local_hash = local_bytes.as_deref().map(sha256_hex);
        let incoming_hash = change.incoming_sha256().map(str::to_owned);
        let disposition = classify_change(
            base_hash.as_deref(),
            local_hash.as_deref(),
            incoming_hash.as_deref(),
        );

        match disposition {
            ChangeDisposition::NoOp | ChangeDisposition::Converged => {
                self.record_remote_change_in_ledger(vault, &change);
            }
            ChangeDisposition::PushLocal => {}
            ChangeDisposition::ApplyIncoming => {
                match &change.kind {
                    RemoteChangeKind::Upsert { bytes, .. } => {
                        if write_to_disk {
                            vault.write_portable_file_bytes(&change.path, bytes)?;
                        }
                        self.record_remote_change_in_ledger(vault, &change);
                    }
                    RemoteChangeKind::Delete { remote_rev } => {
                        if write_to_disk {
                            vault.remove_portable_file(&change.path);
                        }
                        self.ledger.record_deleted(change.path, *remote_rev);
                    }
                }
                events.push(SyncEvent::ThemesReloaded);
            }
            ChangeDisposition::Conflict => {
                if let RemoteChangeKind::Upsert { bytes, .. } = &change.kind {
                    if let Some(loc_bytes) = local_bytes {
                        let existing_themes: Vec<String> = vault
                            .fs_ops()
                            .list_dir(&vault.themes_dir())
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|p| {
                                p.file_name().and_then(|n| n.to_str()).map(str::to_owned)
                            })
                            .collect();
                        let conflict_name = conflict_theme_filename(
                            change.path.filename(),
                            &vault.local_state().device_id,
                            now_unix_ms(),
                            existing_themes.iter().map(String::as_str),
                        );
                        if let Some(conflict_rel) = VaultRelPath::custom_theme(&conflict_name) {
                            let _ = vault.write_portable_file_bytes(&conflict_rel, &loc_bytes);
                        }
                    }
                    if write_to_disk {
                        vault.write_portable_file_bytes(&change.path, bytes)?;
                    }
                    self.record_remote_change_in_ledger(vault, &change);
                    events.push(SyncEvent::ThemesReloaded);
                    events.push(SyncEvent::SyncWarning(format!(
                        "Saved conflict copy for custom theme {}",
                        change.path.filename()
                    )));
                }
            }
        }
        Ok(())
    }

    fn push_hosted_local_changes(
        &mut self,
        vault: &mut VaultStorage,
        provider: &dyn SyncProvider,
        active_dirty: Option<&ActiveDirtyNote>,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        let local_files = vault.snapshot_portable_files();
        let mut to_push = Vec::new();

        for (rel, (bytes, sha256)) in &local_files {
            if self.ledger.base_hash(rel) != Some(sha256.as_str()) {
                to_push.push(LocalChange {
                    path: rel.clone(),
                    base_sha256: self.ledger.base_hash(rel).map(str::to_owned),
                    base_remote_rev: self.ledger.base_remote_rev(rel),
                    kind: LocalChangeKind::Upsert {
                        bytes: bytes.clone(),
                        sha256: sha256.clone(),
                    },
                });
            }
        }

        // Detect locally deleted files that are still non-deleted in the ledger.
        let tracked: Vec<VaultRelPath> = self
            .ledger
            .entries
            .iter()
            .filter(|(_, e)| !e.deleted)
            .map(|(p, _)| p.clone())
            .collect();
        for rel in tracked {
            if !local_files.contains_key(&rel) {
                to_push.push(LocalChange {
                    path: rel.clone(),
                    base_sha256: self.ledger.base_hash(&rel).map(str::to_owned),
                    base_remote_rev: self.ledger.base_remote_rev(&rel),
                    kind: LocalChangeKind::Delete,
                });
            }
        }

        if to_push.is_empty() {
            return Ok(());
        }

        let outcomes = provider.push_changes(&to_push, &self.ledger)?;
        let mut tabs_changed = false;
        let mut follow_up_push = false;

        for outcome in outcomes {
            match outcome {
                PushItemOutcome::Accepted {
                    path,
                    sha256,
                    size_bytes,
                    mtime_unix_ms,
                    remote_rev,
                } => match sha256 {
                    Some(h) => {
                        self.ledger
                            .record_synced(path, h, size_bytes, mtime_unix_ms, remote_rev);
                    }
                    None => {
                        self.ledger.record_deleted(path, remote_rev);
                    }
                },
                PushItemOutcome::Conflict { server_change, .. } => {
                    // Server rejected push with 409 Conflict: apply identical SyncEngine conflict logic!
                    follow_up_push = true;
                    match server_change.path.kind() {
                        VaultFileKind::Note => {
                            self.apply_remote_note_change(
                                vault,
                                server_change,
                                true,
                                active_dirty,
                                &mut tabs_changed,
                                events,
                            )?;
                        }
                        VaultFileKind::TabsManifest => {
                            self.apply_remote_manifest_change(
                                vault,
                                server_change,
                                true,
                                &mut tabs_changed,
                                events,
                            )?;
                        }
                        VaultFileKind::PortableSettings => {
                            self.apply_remote_settings_change(vault, server_change, true, events)?;
                        }
                        VaultFileKind::CustomTheme => {
                            self.apply_remote_theme_change(vault, server_change, true, events)?;
                        }
                    }
                }
            }
        }

        if tabs_changed {
            events.push(SyncEvent::TabsReconciled {
                tabs: vault.load_tabs(),
                active_tab_id: vault.active_tab_id().to_owned(),
            });
        }

        // Push any newly created conflict copies or merged tabs.json immediately in a single pass.
        if follow_up_push {
            let post_files = vault.snapshot_portable_files();
            let mut extra = Vec::new();
            for (rel, (bytes, sha256)) in &post_files {
                if self.ledger.base_hash(rel) != Some(sha256.as_str()) {
                    extra.push(LocalChange {
                        path: rel.clone(),
                        base_sha256: self.ledger.base_hash(rel).map(str::to_owned),
                        base_remote_rev: self.ledger.base_remote_rev(rel),
                        kind: LocalChangeKind::Upsert {
                            bytes: bytes.clone(),
                            sha256: sha256.clone(),
                        },
                    });
                }
            }
            if !extra.is_empty() {
                for outcome in provider.push_changes(&extra, &self.ledger)? {
                    if let PushItemOutcome::Accepted {
                        path,
                        sha256: Some(h),
                        size_bytes,
                        mtime_unix_ms,
                        remote_rev,
                    } = outcome
                    {
                        self.ledger
                            .record_synced(path, h, size_bytes, mtime_unix_ms, remote_rev);
                    }
                }
            }
        }

        Ok(())
    }

    fn record_remote_change_in_ledger(&mut self, vault: &VaultStorage, change: &RemoteChange) {
        match &change.kind {
            RemoteChangeKind::Upsert {
                sha256,
                size_bytes,
                mtime_unix_ms,
                remote_rev,
                ..
            } => {
                let full = change.path.to_fs_path(vault.vault_dir());
                let (sz, mt) = vault
                    .fs_ops()
                    .file_stat(&full)
                    .map_or((*size_bytes, *mtime_unix_ms), |s| {
                        (s.size_bytes, s.mtime_unix_ms)
                    });
                self.ledger
                    .record_synced(change.path.clone(), sha256.clone(), sz, mt, *remote_rev);
            }
            RemoteChangeKind::Delete { remote_rev } => {
                self.ledger.record_deleted(change.path.clone(), *remote_rev);
            }
        }
    }
}

fn seed_ledger_from_vault(vault: &VaultStorage, ledger: &mut SyncLedger) {
    let fs = vault.fs_ops();
    let files: BTreeMap<VaultRelPath, (Vec<u8>, String)> = vault.snapshot_portable_files();
    for (rel, (_bytes, sha256)) in files {
        let full = rel.to_fs_path(vault.vault_dir());
        if let Ok(stat) = fs.file_stat(&full) {
            ledger.record_synced(rel, sha256, stat.size_bytes, stat.mtime_unix_ms, None);
        }
    }
}
