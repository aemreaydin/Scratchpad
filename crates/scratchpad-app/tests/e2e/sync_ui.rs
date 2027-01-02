use crate::{
    HermeticWindowController, MockUpdateController, open_scratchpad_window,
    open_settings_window_with_sync,
};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use parking_lot::Mutex;
use scratchpad_app::settings_view::SettingsSection;
use scratchpad_app::sync_service::{
    ConflictSummary, HostedSyncUiController, LiveSyncUiController, SyncRuntimeState, SyncService,
    SyncUiController, SyncUiSnapshot,
};
use scratchpad_app::update_service::UpdateState;
use scratchpad_app::view::SharedAppState;
use scratchpad_platform::LogicalSize;
use scratchpad_storage::sync::{SyncEvent, SyncProviderKind, SyncStatus};
use scratchpad_storage::{
    AppSettings, SavedWindowPos, StorageBackend, ThemeId, VaultStorage, VaultSwitchMode,
    WindowCorner,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use tempfile::TempDir;

struct MockSyncUiController {
    snapshot: Mutex<SyncUiSnapshot>,
    next_pick: Mutex<Option<PathBuf>>,
    non_empty_paths: Mutex<Vec<PathBuf>>,
    switch_calls: Mutex<Vec<(Option<PathBuf>, VaultSwitchMode)>>,
    reconcile_calls: AtomicUsize,
    reveal_calls: AtomicUsize,
    default_dir: PathBuf,
}

impl MockSyncUiController {
    fn new(default_dir: PathBuf) -> Self {
        Self {
            snapshot: Mutex::new(SyncUiSnapshot::local_default(default_dir.clone())),
            next_pick: Mutex::new(None),
            non_empty_paths: Mutex::new(Vec::new()),
            switch_calls: Mutex::new(Vec::new()),
            reconcile_calls: AtomicUsize::new(0),
            reveal_calls: AtomicUsize::new(0),
            default_dir,
        }
    }

    fn set_next_pick(&self, path: Option<PathBuf>) {
        *self.next_pick.lock() = path;
    }

    fn mark_non_empty(&self, path: PathBuf) {
        self.non_empty_paths.lock().push(path);
    }

    fn set_snapshot(&self, snap: SyncUiSnapshot) {
        *self.snapshot.lock() = snap;
    }
}

impl SyncUiController for MockSyncUiController {
    fn snapshot(&self) -> SyncUiSnapshot {
        self.snapshot.lock().clone()
    }

    fn pick_folder(&self) -> Option<PathBuf> {
        self.next_pick.lock().clone()
    }

    fn target_has_existing_content(&self, target: &Path) -> bool {
        self.non_empty_paths.lock().iter().any(|p| p == target)
    }

    fn switch_vault(
        &self,
        target: PathBuf,
        mode: VaultSwitchMode,
    ) -> Result<SyncUiSnapshot, String> {
        self.switch_calls.lock().push((Some(target.clone()), mode));
        let mut snap = self.snapshot.lock();
        snap.vault_dir = target;
        snap.is_custom_vault = true;
        snap.provider_kind = SyncProviderKind::FolderByo;
        snap.status = SyncStatus::Idle;
        snap.last_synced_unix = Some(1_767_225_600);
        Ok(snap.clone())
    }

    fn reset_to_default_vault(&self, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String> {
        self.switch_calls.lock().push((None, mode));
        let mut snap = self.snapshot.lock();
        snap.vault_dir = self.default_dir.clone();
        snap.is_custom_vault = false;
        snap.provider_kind = SyncProviderKind::LocalOnly;
        snap.status = SyncStatus::Idle;
        snap.unresolved_conflicts.clear();
        Ok(snap.clone())
    }

    fn trigger_reconcile(&self) {
        self.reconcile_calls.fetch_add(1, Ordering::Relaxed);
    }

    fn reveal_vault_folder(&self) -> bool {
        self.reveal_calls.fetch_add(1, Ordering::Relaxed);
        true
    }
}

struct StubHostedSyncController;

impl HostedSyncUiController for StubHostedSyncController {
    fn account_email(&self) -> Option<String> {
        Some("user@example.com".to_owned())
    }

    fn plan_label(&self) -> String {
        "Scratchpad Sync — Active".to_owned()
    }

    fn is_signed_in(&self) -> bool {
        true
    }
}

fn make_vault_shared_state(
    app_dir: &Path,
) -> (
    Arc<SharedAppState>,
    Arc<HermeticWindowController>,
    async_channel::Receiver<Option<SettingsSection>>,
) {
    let storage: Box<dyn StorageBackend> =
        Box::new(VaultStorage::open(app_dir).expect("open vault storage"));
    let meta = storage.load_metadata().sanitized();
    let active = storage.active_tab_id().to_owned();
    let (pos_wake_tx, _) = async_channel::bounded(4);
    let (open_settings_tx, open_settings_rx) = async_channel::bounded(8);
    let (idle_wake_tx, _) = async_channel::bounded(4);
    let controller = Arc::new(HermeticWindowController::default());
    let shared = Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: controller.clone(),
        raw_hwnd: AtomicIsize::new(42),
        prev_foreground: AtomicIsize::new(0),
        active_tab_id: Mutex::new(active),
        pinned: Mutex::new(meta.pinned),
        window_size: Mutex::new(LogicalSize {
            width: meta.window_width,
            height: meta.window_height,
        }),
        manual_window_pos: Mutex::new(meta.manual_window_pos),
        settings: Mutex::new(meta.settings),
        last_run_version: Mutex::new(meta.last_run_version),
        pending_update_notice: Mutex::new(meta.pending_update_notice_version),
        pending_update_handoff: Mutex::new(None),
        meta_save_gen: AtomicU64::new(0),
        save_gens: Mutex::new(scratchpad_app::view::SaveGenerations::default()),
        settings_open: AtomicBool::new(false),
        is_dragging: AtomicBool::new(false),
        in_size_move: Mutex::new(Arc::new(AtomicBool::new(false))),
        pending_pos_cmd: Mutex::new(None),
        pos_wake_tx,
        open_settings_tx,
        idle_wake_tx,
        last_dismiss_instant: Mutex::new(None),
        suppress_blur_until: Mutex::new(None),
        render_count: AtomicUsize::new(0),
        last_render_qpc: AtomicI64::new(0),
        sync_handle: Mutex::new(None),
        sync_runtime_state: Arc::new(Mutex::new(SyncRuntimeState::default())),
        active_dirty_note: Arc::new(Mutex::new(None)),
    });
    (shared, controller, open_settings_rx)
}

#[gpui_kit::test]
async fn settings_sync_section_move_open_merge_conflict_confirm_and_reset(cx: &mut TestAppContext) {
    let default_dir = PathBuf::from(r"C:\Scratchpad\default-vault");
    let empty_target = PathBuf::from(r"C:\Dropbox\Scratchpad-Empty");
    let populated_target = PathBuf::from(r"C:\Dropbox\Scratchpad-Existing");

    let mock_sync = Arc::new(MockSyncUiController::new(default_dir.clone()));
    mock_sync.mark_non_empty(populated_target.clone());
    let opened_tabs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let opened_cb = opened_tabs.clone();

    let (handle, view, _upd_rx) = open_settings_window_with_sync(
        cx,
        AppSettings::default(),
        SettingsSection::Sync,
        false,
        UpdateState::Idle,
        Arc::new(MockUpdateController::default()),
        mock_sync.clone(),
        Arc::new(move |tab_id, _| {
            opened_cb.lock().push(tab_id);
        }),
        Arc::new(|_, _| {}),
    )
    .await;

    // Initial state: Default vault, Reset button hidden, Phase 2 hosted account slot hidden.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("sync-vault-path-card").visible());
        assert!(window.find("sync-vault-badge").visible());
        assert!(window.find("btn-sync-move-folder").visible());
        assert!(window.find("btn-sync-open-existing").visible());
        assert!(window.find("btn-sync-reveal-folder").visible());
        assert!(window.find("sync-status-summary").visible());
        assert!(window.find("btn-sync-now").visible());
        assert!(window.try_find("btn-sync-reset-default").is_none());
        assert!(window.try_find("sync-hosted-account-card").is_none());
    })
    .unwrap();

    // MoveExisting into an empty target switches cleanly without conflict confirmation.
    mock_sync.set_next_pick(Some(empty_target.clone()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |v, cx| {
            v.trigger_pick_folder(VaultSwitchMode::MoveExisting, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let snap = view.read(cx).sync_snapshot.clone();
        assert!(snap.is_custom_vault);
        assert_eq!(snap.vault_dir, empty_target);
        assert!(window.find("btn-sync-reset-default").visible());
        assert!(window.try_find("sync-folder-conflict-confirm").is_none());
    })
    .unwrap();

    // MoveExisting into a populated folder MUST show inline confirmation instead of overwriting.
    mock_sync.set_next_pick(Some(populated_target.clone()));
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |v, cx| {
            v.trigger_pick_folder(VaultSwitchMode::MoveExisting, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).pending_folder_conflict.as_ref(),
            Some(&populated_target)
        );
        assert!(window.find("sync-folder-conflict-confirm").visible());
        assert!(window.find("btn-sync-conflict-open").visible());
        assert!(window.find("btn-sync-conflict-merge").visible());
    })
    .unwrap();

    // Resolve confirmation via MergeIntoExisting.
    cx.update_window(handle, |_, _, cx| {
        view.update(cx, |v, cx| {
            v.resolve_pending_folder_conflict(Some(VaultSwitchMode::MergeIntoExisting), cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).pending_folder_conflict.is_none());
        assert_eq!(view.read(cx).sync_snapshot.vault_dir, populated_target);
        assert!(
            mock_sync
                .switch_calls
                .lock()
                .iter()
                .any(|(p, m)| p.as_ref() == Some(&populated_target)
                    && *m == VaultSwitchMode::MergeIntoExisting)
        );
    })
    .unwrap();

    // FolderUnavailable alert renders in Sync Status group.
    let mut err_snap = mock_sync.snapshot();
    err_snap.status = SyncStatus::FolderUnavailable {
        reason: "drive unmounted".to_owned(),
    };
    mock_sync.set_snapshot(err_snap);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| v.refresh_sync_snapshot(cx));
        window.render_frame(cx);
        assert!(window.find("sync-folder-unavailable-alert").visible());
    })
    .unwrap();

    // Conflict alert & Open button render in Sync Status group when conflicts exist.
    let mut conflict_snap = mock_sync.snapshot();
    conflict_snap.status = SyncStatus::ConflictCount(1);
    conflict_snap.unresolved_conflicts = vec![ConflictSummary {
        conflict_tab_id: "tab-2".to_owned(),
        original_tab_id: Some("tab-1".to_owned()),
        conflict_file: "tab-1.conflict-laptop-20270101-120000.md".to_owned(),
    }];
    mock_sync.set_snapshot(conflict_snap);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| v.refresh_sync_snapshot(cx));
        window.render_frame(cx);
        assert!(window.try_find("sync-folder-unavailable-alert").is_none());
        assert!(window.find("sync-conflicts-alert").visible());
        assert!(window.find("sync-conflicts-list").visible());
    })
    .unwrap();

    // Reset to Default shows confirmation choice and restores default local folder.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| v.request_reset_to_default(cx));
        window.render_frame(cx);
        assert!(window.find("sync-reset-default-confirm").visible());
        view.update(cx, |v, cx| v.confirm_reset_to_default(Some(false), cx));
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!view.read(cx).sync_snapshot.is_custom_vault);
        assert!(window.try_find("btn-sync-reset-default").is_none());
    })
    .unwrap();

    // Phase 2 HostedSyncUiController code slot renders only when populated.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.set_hosted_sync_controller(Some(Arc::new(StubHostedSyncController)), cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("sync-hosted-account-card").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn popup_conflict_banner_footer_sync_badge_and_conflict_resolution(cx: &mut TestAppContext) {
    let app_dir = TempDir::new().unwrap();
    let custom_dir = TempDir::new().unwrap();
    let (shared, _ctrl, open_settings_rx) = make_vault_shared_state(app_dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 460.0, 520.0, false, None).await;

    // 1. In LocalOnly idle mode, footer-sync-badge MUST be hidden.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("footer-sync-badge").is_none());
        assert!(window.try_find("conflict-copy-banner").is_none());
    })
    .unwrap();

    // 2. Switch vault to a custom folder -> footer shows subtle "Synced" badge when idle.
    {
        let mut guard = shared.storage.lock();
        let vault = guard.as_vault_mut().unwrap();
        vault.commit_tab("tab-1", "original line").unwrap();
        vault
            .switch_vault(
                Some(custom_dir.path().to_path_buf()),
                VaultSwitchMode::MoveExisting,
            )
            .unwrap();
    }
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.apply_sync_event(SyncEvent::StatusChanged(SyncStatus::Idle), false, cx);
        });
        window.render_frame(cx);
        assert!(window.find("footer-sync-badge").visible());
        assert_eq!(
            view.read(cx).footer_sync_badge().map(|(l, _, _)| l),
            Some("Synced".to_owned())
        );
    })
    .unwrap();

    // 3. FolderUnavailable shows "Sync paused" while keeping editor typing 100% responsive.
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.apply_sync_event(
                SyncEvent::StatusChanged(SyncStatus::FolderUnavailable {
                    reason: "offline mount".to_owned(),
                }),
                false,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).footer_sync_badge().map(|(l, _, _)| l),
            Some("Sync paused".to_owned())
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.workspace.active_mut().insert_text(" still typing");
            cx.notify();
        });
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .workspace
                .active()
                .to_markdown()
                .contains("still typing")
        );
    })
    .unwrap();

    // 4. Create conflict copy -> footer shows "1 conflict" and conflict tab shows contextual banner.
    let (conflict_id, tabs_snapshot) = {
        let mut guard = shared.storage.lock();
        let vault = guard.as_vault_mut().unwrap();
        let entry = vault
            .create_conflict_copy_tab(
                "tab-1",
                "tab-1.conflict-other-20270101-130000.md".to_owned(),
                "remote offline edit",
            )
            .unwrap();
        (entry.id, vault.load_tabs())
    };
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.apply_sync_event(
                SyncEvent::TabsReconciled {
                    tabs: tabs_snapshot,
                    active_tab_id: "tab-1".to_owned(),
                    vault_switched: false,
                },
                false,
                cx,
            );
            v.apply_sync_event(
                SyncEvent::ConflictCreated {
                    original_tab_id: "tab-1".to_owned(),
                    conflict_tab_id: conflict_id.clone(),
                    conflict_file: "tab-1.conflict-other-20270101-130000.md".to_owned(),
                },
                false,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).footer_sync_badge().map(|(l, _, _)| l),
            Some("1 conflict".to_owned())
        );
        // On original tab, conflict banner MUST NOT appear.
        assert!(window.try_find("conflict-copy-banner").is_none());

        // Switching to conflict tab surfaces the banner with Open Original / Delete / Dismiss.
        view.update(cx, |v, cx| v.focus_tab_by_id(&conflict_id, window, cx));
        window.render_frame(cx);
        assert!(window.find("conflict-copy-banner").visible());
        assert!(window.find("conflict-banner-open-original-btn").visible());
        assert!(window.find("conflict-banner-delete-btn").visible());
        assert!(window.find("conflict-banner-dismiss-btn").visible());

        // Open Original switches back to tab-1.
        view.update(cx, |v, cx| v.open_conflict_original(window, cx));
        window.render_frame(cx);
        assert_eq!(view.read(cx).workspace.active_tab_id().as_str(), "tab-1");
        assert!(window.try_find("conflict-copy-banner").is_none());

        // Return to conflict tab and Dismiss hides the banner on that tab.
        view.update(cx, |v, cx| v.focus_tab_by_id(&conflict_id, window, cx));
        window.render_frame(cx);
        assert!(window.find("conflict-copy-banner").visible());
        view.update(cx, |v, cx| v.dismiss_active_conflict_banner(cx));
        window.render_frame(cx);
        assert!(window.try_find("conflict-copy-banner").is_none());

        // Clear dismissal and Delete Conflict Copy removes tab, restores "Synced", and backs up file.
        view.update(cx, |v, cx| {
            v.dismissed_conflict_tabs.clear();
            v.delete_active_conflict_copy(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).workspace.active_tab_id().as_str(), "tab-1");
        assert_eq!(view.read(cx).workspace.tab_count(), 1);
        assert_eq!(
            view.read(cx).footer_sync_badge().map(|(l, _, _)| l),
            Some("Synced".to_owned())
        );
    })
    .unwrap();

    assert!(
        !custom_dir
            .path()
            .join("tab-1.conflict-other-20270101-130000.md")
            .exists()
    );
    let deleted_dir = app_dir.path().join("backups").join("deleted");
    let has_backup = std::fs::read_dir(&deleted_dir)
        .ok()
        .is_some_and(|mut it| it.next().is_some());
    assert!(has_backup, "expected backup under backups/deleted/");
    let _ = open_settings_rx;
}

#[gpui_kit::test]
async fn machine_b_open_existing_reloads_remote_tabs_and_preserves_local_bounds(
    cx: &mut TestAppContext,
) {
    let shared_folder = TempDir::new().unwrap();
    let machine_a_dir = TempDir::new().unwrap();
    let machine_b_dir = TempDir::new().unwrap();

    // Machine A populates shared_folder with 2 notes + portable theme "paper".
    {
        let mut vault_a = VaultStorage::open(machine_a_dir.path()).unwrap();
        vault_a.commit_tab("tab-1", "Machine A note one").unwrap();
        let tab2 = vault_a
            .create_tab(Some("Ideas".to_owned()), "Machine A note two", false)
            .unwrap();
        assert_eq!(tab2.id, "tab-2");
        let mut meta_a = vault_a.load_metadata();
        meta_a.settings.theme_id = ThemeId::paper();
        meta_a.settings.font_size = 18.0;
        vault_a.save_metadata(&meta_a).unwrap();
        vault_a
            .switch_vault(
                Some(shared_folder.path().to_path_buf()),
                VaultSwitchMode::MoveExisting,
            )
            .unwrap();
    }

    // Machine B has custom local window bounds & corner that MUST survive attaching to shared_folder.
    let (shared_b, _ctrl_b, _open_rx) = make_vault_shared_state(machine_b_dir.path());
    {
        let mut guard = shared_b.storage.lock();
        let mut meta_b = guard.load_metadata();
        meta_b.window_width = 512.0;
        meta_b.window_height = 612.0;
        meta_b.manual_window_pos = Some(SavedWindowPos { x: 120, y: 80 });
        meta_b.settings.window_corner = WindowCorner::TopLeft;
        guard.save_metadata(&meta_b).unwrap();
        *shared_b.window_size.lock() = LogicalSize {
            width: 512.0,
            height: 612.0,
        };
        *shared_b.manual_window_pos.lock() = Some(SavedWindowPos { x: 120, y: 80 });
        shared_b.settings.lock().window_corner = WindowCorner::TopLeft;
    }

    let dirty_b = shared_b.active_dirty_note.clone();
    let sync_svc = SyncService::start_with_runtime_state(
        shared_b.storage.clone(),
        Arc::new(move || dirty_b.lock().clone()),
        shared_b.sync_runtime_state.clone(),
    )
    .expect("start sync service");
    *shared_b.sync_handle.lock() = Some(sync_svc.handle());
    let sync_rx = sync_svc.event_receiver();

    let (popup_h, popup_v) =
        open_scratchpad_window(cx, shared_b.clone(), 512.0, 612.0, false, None).await;
    let live_ctrl = Arc::new(LiveSyncUiController::new(
        shared_b.storage.clone(),
        Some(sync_svc.handle()),
        shared_b.sync_runtime_state.clone(),
    ));
    let initial_b_settings = shared_b.settings.lock().clone();
    let (set_h, set_v, _upd_rx) = open_settings_window_with_sync(
        cx,
        initial_b_settings,
        SettingsSection::Sync,
        false,
        UpdateState::Idle,
        Arc::new(MockUpdateController::default()),
        live_ctrl.clone(),
        Arc::new(|_, _| {}),
        Arc::new(|_, _| {}),
    )
    .await;

    // Machine B attaches via OpenExisting.
    let snap = live_ctrl
        .switch_vault(
            shared_folder.path().to_path_buf(),
            VaultSwitchMode::OpenExisting,
        )
        .expect("machine B open existing");
    assert!(snap.is_custom_vault);
    assert_eq!(snap.vault_dir, shared_folder.path());

    // Drain SyncEvents emitted by SwitchVault into popup & open Settings window.
    let mut drained = Vec::new();
    while let Ok(ev) = sync_rx.try_recv() {
        drained.push(ev);
    }
    cx.update_window(popup_h, |_, window, cx| {
        for ev in drained {
            popup_v.update(cx, |v, cx| v.apply_sync_event(ev, false, cx));
        }
        window.render_frame(cx);
        assert_eq!(popup_v.read(cx).workspace.tab_count(), 2);
        assert_eq!(
            popup_v.read(cx).workspace.active().to_markdown(),
            "Machine A note one"
        );
        assert_eq!(popup_v.read(cx).theme().id.as_str(), "paper");
    })
    .unwrap();

    let latest_settings = shared_b.settings.lock().clone();
    cx.update_window(set_h, |_, window, cx| {
        set_v.update(cx, |v, cx| {
            v.sync_external_settings(latest_settings, cx);
            v.refresh_sync_snapshot(cx);
        });
        window.render_frame(cx);
        assert_eq!(set_v.read(cx).settings.theme_id.as_str(), "paper");
        assert_eq!(set_v.read(cx).settings.window_corner, WindowCorner::TopLeft);
        assert!(set_v.read(cx).sync_snapshot.is_custom_vault);
    })
    .unwrap();

    // Machine B's local window bounds and corner must remain completely untouched.
    let persisted = shared_b.storage.lock().load_metadata();
    assert_eq!(persisted.window_width, 512.0);
    assert_eq!(persisted.window_height, 612.0);
    assert_eq!(
        persisted.manual_window_pos,
        Some(SavedWindowPos { x: 120, y: 80 })
    );
    assert_eq!(persisted.settings.window_corner, WindowCorner::TopLeft);
}
