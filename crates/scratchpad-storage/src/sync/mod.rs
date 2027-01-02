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
        vault_switched: bool,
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
        self.record_local_vault_state_excluding(vault, &BTreeSet::new(), true)
    }

    fn record_local_vault_state_excluding(
        &mut self,
        vault: &VaultStorage,
        skip_paths: &BTreeSet<VaultRelPath>,
        persist_ledger: bool,
    ) -> SyncResult<()> {
        let before = persist_ledger.then(|| self.ledger.clone());
        let fs = vault.fs_ops();
        let hashes = vault.portable_file_hashes();
        let tracked_in_vault: BTreeSet<VaultRelPath> =
            hashes.iter().map(|(rel, _)| rel.clone()).collect();
        let tracked_in_vault_lower: BTreeSet<String> = tracked_in_vault
            .iter()
            .map(|r| r.as_str().to_ascii_lowercase())
            .collect();
        for (rel, local_sha) in hashes {
            if skip_paths.contains(&rel) {
                continue;
            }
            self.ledger.rekey_case_variant(&rel);
            let full = rel.to_fs_path(vault.vault_dir());
            let Ok(stat) = fs.file_stat(&full) else {
                continue;
            };
            // Fast path: skip disk read + re-hash when ledger already matches local_sha and stat.
            if let Some(entry) = self.ledger.entries.get(&rel)
                && !entry.deleted
                && entry.sha256 == local_sha
                && entry.size_bytes == stat.size_bytes
                && entry.mtime_unix_ms == stat.mtime_unix_ms
            {
                continue;
            }
            // Verify on-disk bytes actually match local_sha before stamping (size, mtime)
            // so a concurrent external edit waiting for debounce is never masked as synced.
            let Ok(raw) = fs.read_all(&full) else {
                continue;
            };
            let disk_sha = match rel.kind() {
                VaultFileKind::Note => match std::str::from_utf8(&raw) {
                    Ok(t) => sha256_canonical_markdown(t),
                    Err(_) => continue,
                },
                _ => sha256_hex(&raw),
            };
            if disk_sha != local_sha {
                continue;
            }
            let prev_rev = self.ledger.base_remote_rev(&rel);
            self.ledger.record_synced(
                rel,
                local_sha,
                stat.size_bytes,
                stat.mtime_unix_ms,
                prev_rev,
            );
        }
        // Only mark locally removed files deleted when absent from BOTH vault state AND disk
        // (never mask an external deletion of a tab still tracked in vault.manifest).
        let tracked: Vec<VaultRelPath> = self.ledger.entries.keys().cloned().collect();
        for rel in tracked {
            if skip_paths.contains(&rel) || rel.kind() == VaultFileKind::CustomTheme {
                continue;
            }
            let still_tracked = tracked_in_vault.contains(&rel)
                || (cfg!(any(windows, target_os = "macos"))
                    && tracked_in_vault_lower.contains(&rel.as_str().to_ascii_lowercase()));
            if !still_tracked
                && !self.ledger.entries[&rel].deleted
                && !fs.exists(&rel.to_fs_path(vault.vault_dir()))
            {
                let prev_rev = self.ledger.base_remote_rev(&rel);
                self.ledger.record_deleted(rel, prev_rev);
            }
        }
        if let Some(prev) = before
            && self.ledger != prev
        {
            self.ledger
                .save(&*fs, vault.app_data_dir(), vault.store_config())?;
        }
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

        if !provider.is_available() {
            events.push(SyncEvent::StatusChanged(SyncStatus::FolderUnavailable {
                reason: "vault folder is currently unreachable".to_owned(),
            }));
            return Ok(events);
        }

        let ledger_before = self.ledger.clone();
        let mut tabs_changed = false;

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
            tabs_changed = true;
            events.push(SyncEvent::ConflictCreated {
                original_tab_id: div.tab_id,
                conflict_tab_id: entry.id,
                conflict_file,
            });
        }

        // 2. Pull all pending batches (supports paginated Phase 2 cursors with safety cap).
        const MAX_PULL_PAGES: usize = 1024;
        let mut pulled_changes: Vec<RemoteChange> = Vec::new();
        let mut cursor = self.ledger.remote_cursor.clone();
        for _ in 0..MAX_PULL_PAGES {
            let batch = provider.pull_changes(cursor.as_deref(), &self.ledger)?;
            for warning in batch.warnings {
                events.push(SyncEvent::SyncWarning(warning));
            }
            pulled_changes.extend(batch.changes);
            let prev_cursor = cursor.clone();
            if let Some(next) = batch.next_cursor {
                cursor = Some(next);
            }
            if !batch.has_more || (cursor.is_some() && cursor == prev_cursor) {
                break;
            }
        }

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

        // Detect external tab renames ONLY when the target file actually arrived (in note_changes or on disk),
        // so partial cloud syncs (tabs.json + Delete(old) before New.md arrives) still back up the old note.
        let mut available_targets: BTreeMap<String, Option<String>> = BTreeMap::new();
        for f in vault.list_vault_markdown_files() {
            available_targets.insert(f.to_ascii_lowercase(), None);
        }
        for ch in &note_changes {
            if let RemoteChangeKind::Upsert { bytes, .. } = &ch.kind {
                let text = std::str::from_utf8(bytes).ok().map(canonicalize_lf);
                available_targets.insert(ch.path.filename().to_ascii_lowercase(), text);
            }
        }

        let mut renamed_tabs: BTreeMap<String, (String, String)> = BTreeMap::new();
        for mch in &manifest_changes {
            if let RemoteChangeKind::Upsert { bytes, .. } = &mch.kind
                && let Ok(incoming_manifest) = serde_json::from_slice::<VaultManifest>(bytes)
            {
                for inc_tab in &incoming_manifest.tabs {
                    if let Some(loc_tab) = vault.tab_entry_by_id(&inc_tab.id)
                        && !loc_tab.file.eq_ignore_ascii_case(&inc_tab.file)
                        && available_targets.contains_key(&inc_tab.file.to_ascii_lowercase())
                    {
                        renamed_tabs.insert(
                            loc_tab.file.to_ascii_lowercase(),
                            (loc_tab.id.clone(), inc_tab.file.clone()),
                        );
                    }
                }
            }
        }

        let mut active_conflict_paths: BTreeSet<VaultRelPath> = BTreeSet::new();

        for change in note_changes {
            if matches!(change.kind, RemoteChangeKind::Delete { .. })
                && let Some((tid, new_file)) =
                    renamed_tabs.get(&change.path.filename().to_ascii_lowercase())
            {
                let target_body = available_targets
                    .get(&new_file.to_ascii_lowercase())
                    .and_then(|opt| opt.as_deref());
                self.reconcile_renamed_tab_delete(
                    vault,
                    &change,
                    tid,
                    new_file,
                    target_body,
                    is_hosted,
                    active_dirty,
                    &mut tabs_changed,
                    &mut active_conflict_paths,
                    &mut events,
                )?;
                continue;
            }
            self.apply_remote_note_change(
                vault,
                change,
                is_hosted,
                active_dirty,
                &mut tabs_changed,
                &mut active_conflict_paths,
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
        // Only fabricate a fresh empty tab if zero tabs remain after ALL manifest/disk reconciliation.
        if vault.ensure_at_least_one_tab(true)? {
            tabs_changed = true;
        }

        if tabs_changed {
            events.push(SyncEvent::TabsReconciled {
                tabs: vault.load_tabs(),
                active_tab_id: vault.active_tab_id().to_owned(),
                vault_switched: false,
            });
        }

        // Advance remote cursor only after all pulled changes have been safely applied.
        self.ledger.remote_cursor = cursor;

        // 3. Push local-only changes for remote providers (Phase 2 HostedSyncProvider)
        // and any conflict/merged artifacts not yet reflected on the provider.
        if is_hosted {
            self.push_hosted_local_changes(
                vault,
                provider,
                active_dirty,
                &active_conflict_paths,
                &mut events,
            )?;
        } else {
            // In FolderByo, refresh ledger entries for vault files we updated during reconcile
            // without overwriting active-dirty conflict entries or un-reconciled external edits.
            self.record_local_vault_state_excluding(vault, &active_conflict_paths, false)?;
        }

        if self.ledger != ledger_before {
            self.ledger
                .save(&*vault.fs_ops(), vault.app_data_dir(), vault.store_config())?;
        }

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

    #[allow(clippy::too_many_arguments)]
    fn reconcile_renamed_tab_delete(
        &mut self,
        vault: &mut VaultStorage,
        change: &RemoteChange,
        tid: &str,
        new_file: &str,
        incoming_target_body: Option<&str>,
        is_hosted: bool,
        active_dirty: Option<&ActiveDirtyNote>,
        tabs_changed: &mut bool,
        active_conflict_paths: &mut BTreeSet<VaultRelPath>,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        let base_hash = self.ledger.base_hash_os(&change.path).map(str::to_owned);
        let target_body = incoming_target_body.map(str::to_owned).or_else(|| {
            let p = vault.vault_dir().join(new_file);
            vault
                .fs_ops()
                .read_all(&p)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .map(|s| canonicalize_lf(&s))
        });
        let incoming_hash = target_body.as_deref().map(|b| sha256_hex(b.as_bytes()));
        let (local_hash, local_body, is_active_dirty) = if let Some(dirty) = active_dirty
            && dirty.tab_id == tid
        {
            let body = canonicalize_lf(&dirty.markdown);
            let h = sha256_hex(body.as_bytes());
            (Some(h), Some(body), true)
        } else {
            let body = vault.note_content(tid).unwrap_or_default().to_owned();
            let h = sha256_hex(body.as_bytes());
            (Some(h), Some(body), false)
        };
        let disposition = classify_change(
            base_hash.as_deref(),
            local_hash.as_deref(),
            incoming_hash.as_deref(),
        );
        if disposition == ChangeDisposition::Conflict
            && let Some(inc_text) = target_body
        {
            let existing_files = vault.list_vault_markdown_files();
            if is_active_dirty {
                let conflict_file = conflict_note_filename(
                    new_file,
                    "external",
                    now_unix_ms(),
                    existing_files.iter().map(String::as_str),
                );
                let entry =
                    vault.create_conflict_copy_tab(tid, conflict_file.clone(), &inc_text)?;
                if let Some(new_rel) = VaultRelPath::note(new_file) {
                    active_conflict_paths.insert(new_rel);
                }
                *tabs_changed = true;
                events.push(SyncEvent::ConflictCreated {
                    original_tab_id: tid.to_owned(),
                    conflict_tab_id: entry.id,
                    conflict_file,
                });
            } else if let Some(loc_text) = local_body {
                let conflict_file = conflict_note_filename(
                    new_file,
                    &vault.local_state().device_id,
                    now_unix_ms(),
                    existing_files.iter().map(String::as_str),
                );
                let entry =
                    vault.create_conflict_copy_tab(tid, conflict_file.clone(), &loc_text)?;
                *tabs_changed = true;
                events.push(SyncEvent::ConflictCreated {
                    original_tab_id: tid.to_owned(),
                    conflict_tab_id: entry.id,
                    conflict_file,
                });
            }
        }
        if is_hosted {
            vault.remove_portable_file(&change.path);
        }
        self.ledger
            .record_deleted(change.path.clone(), change.remote_rev());
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_remote_note_change(
        &mut self,
        vault: &mut VaultStorage,
        change: RemoteChange,
        write_to_disk: bool,
        active_dirty: Option<&ActiveDirtyNote>,
        tabs_changed: &mut bool,
        active_conflict_paths: &mut BTreeSet<VaultRelPath>,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        let filename = change.path.filename().to_owned();
        let existing_tab_id = vault.tab_id_for_file(&filename);
        self.ledger.rekey_case_variant(&change.path);
        let base_hash = self.ledger.base_hash_os(&change.path).map(str::to_owned);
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
                        vault.remove_externally_deleted_tab_deferred(&tid, false)?;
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
                        // Update ledger base to incoming so user's next flush wins cleanly without re-conflicting,
                        // and defer pushing stale pre-typing bytes during this reconcile pass.
                        active_conflict_paths.insert(change.path.clone());
                        self.record_remote_change_in_ledger(vault, &change);
                    } else if let Some(tid) = existing_tab_id {
                        // Offline/inactive divergence: local diverged copy becomes conflict file, incoming becomes canonical.
                        let conflict_file = conflict_note_filename(
                            &filename,
                            &vault.local_state().device_id,
                            now_unix_ms(),
                            existing_files.iter().map(String::as_str),
                        );
                        let local_text = local_body.unwrap_or_default();
                        let entry = vault.create_conflict_copy_tab(
                            &tid,
                            conflict_file.clone(),
                            &local_text,
                        )?;
                        vault.apply_external_note_reload(&tid, &incoming_text, write_to_disk)?;
                        let title = vault.tab_entry_by_id(&tid).and_then(|e| e.title.clone());
                        events.push(SyncEvent::TabReloaded {
                            tab_id: tid.clone(),
                            markdown: incoming_text,
                            title,
                            file: filename,
                        });
                        *tabs_changed = true;
                        events.push(SyncEvent::ConflictCreated {
                            original_tab_id: tid,
                            conflict_tab_id: entry.id,
                            conflict_file,
                        });
                        self.record_remote_change_in_ledger(vault, &change);
                    } else {
                        // Delete-vs-edit conflict: accept incoming edited note as restored rather than writing an empty conflict copy.
                        if write_to_disk {
                            vault.write_portable_file_bytes(
                                &change.path,
                                incoming_text.as_bytes(),
                            )?;
                        }
                        *tabs_changed = true;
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
                        if write_to_disk {
                            // Hosted mode: clear ledger entry so push_hosted_local_changes re-uploads the preserved note.
                            self.ledger.entries.remove(&change.path);
                        } else {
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
                        }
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

        self.ledger.rekey_case_variant(&change.path);
        let base_hash = self.ledger.base_hash_os(&change.path).map(str::to_owned);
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
                        vault.write_portable_file_bytes(&change.path, bytes)?;
                        self.record_remote_change_in_ledger(vault, &change);
                    }
                    RemoteChangeKind::Delete { remote_rev } => {
                        vault.remove_portable_file(&change.path);
                        self.ledger.record_deleted(change.path, *remote_rev);
                    }
                }
                events.push(SyncEvent::ThemesReloaded);
            }
            ChangeDisposition::Conflict => match &change.kind {
                RemoteChangeKind::Upsert { bytes, .. } => {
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
                    vault.write_portable_file_bytes(&change.path, bytes)?;
                    self.record_remote_change_in_ledger(vault, &change);
                    events.push(SyncEvent::ThemesReloaded);
                    events.push(SyncEvent::SyncWarning(format!(
                        "Saved conflict copy for custom theme {}",
                        change.path.filename()
                    )));
                }
                RemoteChangeKind::Delete { .. } => {
                    // Preserve locally modified theme and drop stale ledger entry so Hosted push re-uploads it cleanly.
                    self.ledger.entries.remove(&change.path);
                    events.push(SyncEvent::SyncWarning(format!(
                        "Preserved local edits to externally deleted theme {}",
                        change.path.filename()
                    )));
                }
            },
        }
        Ok(())
    }

    fn push_hosted_local_changes(
        &mut self,
        vault: &mut VaultStorage,
        provider: &dyn SyncProvider,
        active_dirty: Option<&ActiveDirtyNote>,
        skip_paths: &BTreeSet<VaultRelPath>,
        events: &mut Vec<SyncEvent>,
    ) -> SyncResult<()> {
        let local_files = vault.snapshot_portable_files();
        let mut to_push = Vec::new();

        for (rel, (bytes, sha256)) in &local_files {
            if skip_paths.contains(rel) {
                continue;
            }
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
        let mut follow_up_skip: BTreeSet<VaultRelPath> = skip_paths.clone();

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
                                &mut follow_up_skip,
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
                vault_switched: false,
            });
        }

        // Push any newly created conflict copies or merged tabs.json immediately in a single pass.
        if follow_up_push {
            let post_files = vault.snapshot_portable_files();
            let mut extra = Vec::new();
            for (rel, (bytes, sha256)) in &post_files {
                if follow_up_skip.contains(rel) {
                    continue;
                }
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
