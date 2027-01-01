use scratchpad_storage::sync::{
    ActiveDirtyNote, FolderSyncProvider, LocalChange, LocalChangeKind, PullBatch, PushItemOutcome,
    RemoteChange, RemoteChangeKind, SyncEngine, SyncEvent, SyncLedger, SyncProvider,
    SyncProviderKind, SyncResult, SyncStatus, VaultRelPath, is_conflict_note_filename,
};
use scratchpad_storage::{
    StorageBackend, ThemeId, VaultConfig, VaultStorage, VaultSwitchMode, WindowCorner,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

fn make_folder_provider(vault: &VaultStorage) -> FolderSyncProvider {
    FolderSyncProvider::new(
        vault.fs_ops(),
        vault.vault_dir().to_path_buf(),
        vault.is_custom_vault(),
        vault.store_config().clone(),
    )
}

#[test]
fn folder_sync_sequential_edit_and_self_write_echo_suppression() {
    let shared = TempDir::new().unwrap();
    let app_a = TempDir::new().unwrap();
    let app_b = TempDir::new().unwrap();

    let mut a = VaultStorage::open(app_a.path()).unwrap();
    a.commit_tab("tab-1", "v1 from A").unwrap();
    a.rename_tab("tab-1", Some("Notes".to_owned())).unwrap();
    a.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    )
    .unwrap();
    let mut eng_a = SyncEngine::open(&a).unwrap();

    let mut b = VaultStorage::open(app_b.path()).unwrap();
    b.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::OpenExisting,
    )
    .unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();

    // Machine A writes an update and records its own write for echo suppression.
    a.commit_tab("tab-1", "v2 edited on A").unwrap();
    eng_a.record_local_vault_state(&a).unwrap();

    // Immediate reconcile on Machine A must NOT trigger a self-write TabReloaded loop.
    let prov_a = make_folder_provider(&a);
    let ev_a = eng_a.reconcile(&mut a, &prov_a, None).unwrap();
    assert!(
        !ev_a
            .iter()
            .any(|e| matches!(e, SyncEvent::TabReloaded { .. })),
        "self-write echo should be suppressed: {ev_a:?}"
    );

    // Machine B reconciles and picks up Machine A's edit cleanly.
    let prov_b = make_folder_provider(&b);
    let ev_b = eng_b.reconcile(&mut b, &prov_b, None).unwrap();
    assert!(ev_b.iter().any(|e| matches!(
        e,
        SyncEvent::TabReloaded { tab_id, markdown, .. }
            if tab_id == "tab-1" && markdown == "v2 edited on A"
    )));
    assert_eq!(b.load_tabs()[0].1, "v2 edited on A");
}

#[test]
fn folder_sync_active_mid_typing_collision_preserves_user_buffer() {
    let shared = TempDir::new().unwrap();
    let app_a = TempDir::new().unwrap();
    let app_b = TempDir::new().unwrap();

    let mut a = VaultStorage::open(app_a.path()).unwrap();
    a.commit_tab("tab-1", "shared base").unwrap();
    a.rename_tab("tab-1", Some("Draft".to_owned())).unwrap();
    a.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    )
    .unwrap();

    let mut b = VaultStorage::open(app_b.path()).unwrap();
    b.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::OpenExisting,
    )
    .unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();

    // Machine A updates Draft.md on disk while Machine B is mid-typing in tab-1.
    a.commit_tab("tab-1", "edit from machine A").unwrap();

    let dirty_b = ActiveDirtyNote {
        tab_id: "tab-1".to_owned(),
        markdown: "unsaved typing on machine B".to_owned(),
    };
    let prov_b = make_folder_provider(&b);
    let ev_b = eng_b.reconcile(&mut b, &prov_b, Some(&dirty_b)).unwrap();

    // Never reload/clobber the active typing buffer; external edit saved as conflict-external copy.
    assert!(
        !ev_b
            .iter()
            .any(|e| matches!(e, SyncEvent::TabReloaded { tab_id, .. } if tab_id == "tab-1")),
        "mid-typing tab must not be overwritten: {ev_b:?}"
    );
    let conflict_file = ev_b
        .iter()
        .find_map(|e| match e {
            SyncEvent::ConflictCreated { conflict_file, .. } => Some(conflict_file.clone()),
            _ => None,
        })
        .expect("ConflictCreated event");
    assert!(conflict_file.contains(".conflict-external-"));
    assert_eq!(
        std::fs::read_to_string(shared.path().join(&conflict_file)).unwrap(),
        "edit from machine A"
    );
    assert!(
        ev_b.iter()
            .any(|e| matches!(e, SyncEvent::StatusChanged(SyncStatus::ConflictCount(1))))
    );
}

#[test]
fn folder_sync_offline_wal_divergence_creates_conflict_copy_without_overwrite() {
    let app_b = TempDir::new().unwrap();
    {
        let cfg = VaultConfig {
            flush_every_n_commits: 100,
            ..VaultConfig::default()
        };
        let mut b = VaultStorage::open_with_config(
            scratchpad_storage::VaultStorage::open(TempDir::new().unwrap().path())
                .unwrap()
                .fs_ops(),
            app_b.path().to_path_buf(),
            None,
            cfg,
        )
        .unwrap();
        b.commit_tab("tab-1", "base").unwrap();
        b.checkpoint_all().unwrap();
        // Local edit remains only in WAL (simulating abrupt crash offline).
        b.commit_tab("tab-1", "offline WAL text").unwrap();
    }

    // External Dropbox update lands on disk while closed.
    std::fs::write(app_b.path().join("vault/tab-1.md"), "remote dropbox text").unwrap();

    let mut b = VaultStorage::open(app_b.path()).unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();
    let prov_b = make_folder_provider(&b);
    let ev = eng_b.reconcile(&mut b, &prov_b, None).unwrap();

    assert!(
        ev.iter()
            .any(|e| matches!(e, SyncEvent::ConflictCreated { .. }))
    );
    let tabs = b.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].1, "remote dropbox text");
    assert_eq!(tabs[1].1, "offline WAL text");
    assert!(is_conflict_note_filename(&b.vault_manifest().tabs[1].file));
}

#[test]
fn folder_sync_dropbox_native_conflict_adopted_and_tabs_union_merged() {
    let shared = TempDir::new().unwrap();
    let app_a = TempDir::new().unwrap();
    let app_b = TempDir::new().unwrap();

    let mut a = VaultStorage::open(app_a.path()).unwrap();
    a.commit_tab("tab-1", "base").unwrap();
    a.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    )
    .unwrap();
    let mut eng_a = SyncEngine::open(&a).unwrap();

    let mut b = VaultStorage::open(app_b.path()).unwrap();
    b.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::OpenExisting,
    )
    .unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();

    // Machine A creates a tab; Dropbox also drops a native conflicted copy file directly into the folder.
    a.create_tab(Some("From A".to_owned()), "note A", false)
        .unwrap();
    eng_a.record_local_vault_state(&a).unwrap();
    std::fs::write(
        shared.path().join("tab-1 (MacBook conflicted copy).md"),
        "dropbox native conflict body",
    )
    .unwrap();

    let prov_b = make_folder_provider(&b);
    let ev_b = eng_b.reconcile(&mut b, &prov_b, None).unwrap();
    assert!(
        ev_b.iter()
            .any(|e| matches!(e, SyncEvent::TabsReconciled { .. }))
    );

    let tabs_b = b.load_tabs();
    assert_eq!(tabs_b.len(), 3);
    assert!(tabs_b.iter().any(|(_, body)| body == "note A"));
    assert!(
        tabs_b
            .iter()
            .any(|(_, body)| body == "dropbox native conflict body")
    );
}

#[test]
fn folder_sync_external_delete_backs_up_clean_and_preserves_dirty() {
    let shared = TempDir::new().unwrap();
    let app_a = TempDir::new().unwrap();

    let mut a = VaultStorage::open(app_a.path()).unwrap();
    a.commit_tab("tab-1", "keep me").unwrap();
    a.create_tab(Some("CleanDel".to_owned()), "clean body", false)
        .unwrap();
    a.create_tab(Some("DirtyDel".to_owned()), "base dirty", false)
        .unwrap();
    a.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    )
    .unwrap();
    let mut eng = SyncEngine::open(&a).unwrap();

    // Externally delete both CleanDel.md and DirtyDel.md.
    std::fs::remove_file(shared.path().join("CleanDel.md")).unwrap();
    std::fs::remove_file(shared.path().join("DirtyDel.md")).unwrap();

    // DirtyDel has unsaved local edits in memory.
    let dirty = ActiveDirtyNote {
        tab_id: "tab-3".to_owned(),
        markdown: "unsaved local rescue".to_owned(),
    };
    let prov = make_folder_provider(&a);
    let ev = eng.reconcile(&mut a, &prov, Some(&dirty)).unwrap();

    // CleanDel closed & backed up in <app_data_dir>/backups/deleted/.
    assert!(
        ev.iter()
            .any(|e| matches!(e, SyncEvent::TabRemovedExternally { tab_id } if tab_id == "tab-2"))
    );
    let deleted_backups = std::fs::read_dir(app_a.path().join("backups/deleted"))
        .unwrap()
        .flatten()
        .count();
    assert!(deleted_backups >= 1);

    // DirtyDel was NOT lost — re-materialized on disk with local edits intact!
    assert_eq!(
        std::fs::read_to_string(shared.path().join("DirtyDel.md")).unwrap(),
        "unsaved local rescue"
    );
}

#[test]
fn folder_sync_settings_and_themes_reload_without_touching_local_window_state() {
    let shared = TempDir::new().unwrap();
    let app_a = TempDir::new().unwrap();
    let app_b = TempDir::new().unwrap();

    let mut a = VaultStorage::open(app_a.path()).unwrap();
    a.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    )
    .unwrap();
    let mut eng_a = SyncEngine::open(&a).unwrap();

    let mut b = VaultStorage::open(app_b.path()).unwrap();
    let mut meta_b = b.load_metadata();
    meta_b.window_width = 777.0;
    meta_b.settings.window_corner = WindowCorner::BottomRight;
    b.save_metadata(&meta_b).unwrap();
    b.switch_vault(
        Some(shared.path().to_path_buf()),
        VaultSwitchMode::OpenExisting,
    )
    .unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();

    // Machine A updates portable settings + adds a custom theme.
    let mut meta_a = a.load_metadata();
    meta_a.settings.theme_id = ThemeId::paper();
    meta_a.settings.font_size = 19.0;
    a.save_metadata(&meta_a).unwrap();
    std::fs::write(
        a.themes_dir().join("aurora.ghostty"),
        "background = #0b1021\nforeground = #e2e8f0\n",
    )
    .unwrap();
    eng_a.record_local_vault_state(&a).unwrap();

    let prov_b = make_folder_provider(&b);
    let ev_b = eng_b.reconcile(&mut b, &prov_b, None).unwrap();
    assert!(
        ev_b.iter()
            .any(|e| matches!(e, SyncEvent::SettingsReloaded(_)))
    );
    assert!(ev_b.iter().any(|e| matches!(e, SyncEvent::ThemesReloaded)));

    let loaded_b = b.load_metadata();
    assert_eq!(loaded_b.settings.theme_id, ThemeId::paper());
    assert_eq!(loaded_b.settings.font_size, 19.0);
    // Machine B's local window bounds stayed untouched.
    assert_eq!(loaded_b.window_width, 777.0);
    assert_eq!(loaded_b.settings.window_corner, WindowCorner::BottomRight);
}

// --- Phase 2 Seam Verification: In-Memory Mock HostedSyncProvider ---

#[derive(Clone)]
struct ServerObject {
    rev: u64,
    bytes: Option<Vec<u8>>,
    sha256: Option<String>,
}

#[derive(Default)]
struct MockHostedServer {
    objects: BTreeMap<VaultRelPath, ServerObject>,
    log: Vec<(u64, VaultRelPath, ServerObject)>,
    next_cursor: u64,
    page_size: usize,
}

impl MockHostedServer {
    fn new(page_size: usize) -> Self {
        Self {
            page_size: page_size.max(1),
            ..Default::default()
        }
    }
}

struct MockHostedSyncProvider {
    server: Arc<Mutex<MockHostedServer>>,
}

impl SyncProvider for MockHostedSyncProvider {
    fn kind(&self) -> SyncProviderKind {
        SyncProviderKind::Hosted
    }

    fn is_available(&self) -> bool {
        true
    }

    fn pull_changes(&self, cursor: Option<&str>, _ledger: &SyncLedger) -> SyncResult<PullBatch> {
        let srv = self.server.lock().unwrap();
        let since: u64 = cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
        let matching: Vec<_> = srv.log.iter().filter(|(c, _, _)| *c > since).collect();
        let has_more = matching.len() > srv.page_size;
        let slice = &matching[..matching.len().min(srv.page_size)];

        let mut changes = Vec::new();
        let mut last_cursor = since;
        for (c, path, obj) in slice {
            last_cursor = *c;
            let kind = match (&obj.bytes, &obj.sha256) {
                (Some(bytes), Some(sha)) => RemoteChangeKind::Upsert {
                    bytes: bytes.clone(),
                    sha256: sha.clone(),
                    size_bytes: bytes.len() as u64,
                    mtime_unix_ms: 0,
                    remote_rev: Some(obj.rev),
                },
                _ => RemoteChangeKind::Delete {
                    remote_rev: Some(obj.rev),
                },
            };
            changes.push(RemoteChange {
                path: path.clone(),
                kind,
            });
        }

        Ok(PullBatch {
            changes,
            next_cursor: Some(last_cursor.to_string()),
            has_more,
        })
    }

    fn push_changes(
        &self,
        changes: &[LocalChange],
        _ledger: &SyncLedger,
    ) -> SyncResult<Vec<PushItemOutcome>> {
        let mut srv = self.server.lock().unwrap();
        let mut out = Vec::with_capacity(changes.len());

        for ch in changes {
            let current = srv.objects.get(&ch.path).cloned();
            let current_rev = current.as_ref().map(|o| o.rev);
            if current_rev != ch.base_remote_rev {
                // Optimistic concurrency mismatch -> HTTP 409 Conflict equivalent.
                let server_obj = current.unwrap();
                let kind = match (&server_obj.bytes, &server_obj.sha256) {
                    (Some(bytes), Some(sha)) => RemoteChangeKind::Upsert {
                        bytes: bytes.clone(),
                        sha256: sha.clone(),
                        size_bytes: bytes.len() as u64,
                        mtime_unix_ms: 0,
                        remote_rev: Some(server_obj.rev),
                    },
                    _ => RemoteChangeKind::Delete {
                        remote_rev: Some(server_obj.rev),
                    },
                };
                out.push(PushItemOutcome::Conflict {
                    path: ch.path.clone(),
                    server_change: RemoteChange {
                        path: ch.path.clone(),
                        kind,
                    },
                });
                continue;
            }

            let new_rev = current_rev.unwrap_or(0) + 1;
            srv.next_cursor += 1;
            let cursor = srv.next_cursor;
            let (obj, sha_opt, sz) = match &ch.kind {
                LocalChangeKind::Upsert { bytes, sha256 } => (
                    ServerObject {
                        rev: new_rev,
                        bytes: Some(bytes.clone()),
                        sha256: Some(sha256.clone()),
                    },
                    Some(sha256.clone()),
                    bytes.len() as u64,
                ),
                LocalChangeKind::Delete => (
                    ServerObject {
                        rev: new_rev,
                        bytes: None,
                        sha256: None,
                    },
                    None,
                    0,
                ),
            };
            srv.objects.insert(ch.path.clone(), obj.clone());
            srv.log.push((cursor, ch.path.clone(), obj));
            out.push(PushItemOutcome::Accepted {
                path: ch.path.clone(),
                sha256: sha_opt,
                size_bytes: sz,
                mtime_unix_ms: 0,
                remote_rev: Some(new_rev),
            });
        }
        Ok(out)
    }
}

#[test]
fn mock_hosted_sync_provider_pagination_and_409_conflict_convergence() {
    let server = Arc::new(Mutex::new(MockHostedServer::new(2))); // small page size forces pagination!
    let prov_a = MockHostedSyncProvider {
        server: server.clone(),
    };
    let prov_b = MockHostedSyncProvider {
        server: server.clone(),
    };

    let app_a = TempDir::new().unwrap();
    let app_b = TempDir::new().unwrap();

    // Machine A creates 3 notes and pushes via HostedSyncProvider.
    let mut a = VaultStorage::open(app_a.path()).unwrap();
    let mut eng_a = SyncEngine::open(&a).unwrap();
    // Reset ledger cursor/entries to empty so Machine A pushes its initial vault to the empty server.
    eng_a.reset_for_vault(&a).unwrap();
    a.commit_tab("tab-1", "shared v1").unwrap();
    a.rename_tab("tab-1", Some("Shared".to_owned())).unwrap();
    a.create_tab(Some("Second".to_owned()), "note two", false)
        .unwrap();
    a.create_tab(Some("Third".to_owned()), "note three", false)
        .unwrap();
    eng_a.reconcile(&mut a, &prov_a, None).unwrap();

    // Machine B starts fresh and pulls all pages (page_size = 2 => multiple paginated pull batches).
    let mut b = VaultStorage::open(app_b.path()).unwrap();
    let mut eng_b = SyncEngine::open(&b).unwrap();
    eng_b.reconcile(&mut b, &prov_b, None).unwrap();

    assert!(b.load_tabs().iter().any(|(_, md)| md == "shared v1"));
    assert!(b.load_tabs().iter().any(|(_, md)| md == "note two"));
    assert!(b.load_tabs().iter().any(|(_, md)| md == "note three"));

    // Offline concurrent edits on Shared.md on BOTH Machine A and Machine B!
    let shared_id_a = a.tab_id_for_file("Shared.md").unwrap();
    let shared_id_b = b.tab_id_for_file("Shared.md").unwrap();
    a.commit_tab(&shared_id_a, "edit from A offline").unwrap();
    b.commit_tab(&shared_id_b, "edit from B offline").unwrap();

    // Machine A pushes first (succeeds cleanly).
    eng_a.reconcile(&mut a, &prov_a, None).unwrap();

    // Machine B pushes WITHOUT pulling first -> wait: reconcile pulls first OR hits 409; either way
    // SyncEngine resolves the conflict losslessly and pushes the conflict copy!
    let ev_b = eng_b.reconcile(&mut b, &prov_b, None).unwrap();
    assert!(
        ev_b.iter()
            .any(|e| matches!(e, SyncEvent::ConflictCreated { .. })),
        "concurrent offline edit must emit ConflictCreated: {ev_b:?}"
    );

    // Machine A pulls Machine B's pushed conflict copy -> both machines converge identically!
    eng_a.reconcile(&mut a, &prov_a, None).unwrap();

    let bodies_a: Vec<String> = a.load_tabs().into_iter().map(|(_, m)| m).collect();
    let bodies_b: Vec<String> = b.load_tabs().into_iter().map(|(_, m)| m).collect();
    assert!(bodies_a.contains(&"edit from A offline".to_owned()));
    assert!(bodies_a.contains(&"edit from B offline".to_owned()));
    assert!(bodies_b.contains(&"edit from A offline".to_owned()));
    assert!(bodies_b.contains(&"edit from B offline".to_owned()));
}
