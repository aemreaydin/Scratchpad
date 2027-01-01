use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext as _, Bounds, SharedString, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use parking_lot::Mutex;
use scratchpad_app::settings_view::{SettingsSection, SettingsView, SystemIntegrationController};
use scratchpad_app::theme::Theme;
use scratchpad_app::update_service::{
    InstallMode, UpdateController, UpdateState, UpdateUiMessage, VerifiedUpdateOffer,
    new_update_channel,
};
use scratchpad_app::view::{PopoverMode, ScratchpadView, SharedAppState, bind_scratchpad_keys};
use scratchpad_platform::{
    LogicalSize, PlatformError, StartupRegistrar, SystemIntegrationReport, SystemSettingsPane,
    platform_window_controller,
};
use scratchpad_storage::{AppSettings, StorageBackend, ThemeId, WindowCorner, WorkspaceStorage};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicUsize};

struct MockStartupRegistrar {
    enabled: AtomicBool,
    fail_with: Option<&'static str>,
}

struct MockIntegrationController;

impl SystemIntegrationController for MockIntegrationController {
    fn query_report(&self, launch_at_login: bool) -> SystemIntegrationReport {
        SystemIntegrationReport {
            platform_name: "Test",
            status_bar_active: true,
            status_bar_visible: true,
            accessibility_trusted: true,
            hotkey_registered: false,
            login_item_enabled: launch_at_login,
            items: Vec::new(),
        }
    }

    fn trigger_action(&self, _item_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn open_settings_pane(&self, _pane: SystemSettingsPane) {}
}

struct MockUpdateController;

impl UpdateController for MockUpdateController {
    fn install_mode(&self) -> InstallMode {
        InstallMode::Unsupported
    }
    fn current_version(&self) -> &str {
        "0.3.0"
    }
    fn start_check(
        &self,
        _settings: &AppSettings,
        _manual: bool,
        _tx: async_channel::Sender<UpdateUiMessage>,
    ) {
    }
    fn start_download(
        &self,
        _offer: VerifiedUpdateOffer,
        _tx: async_channel::Sender<UpdateUiMessage>,
    ) {
    }
    fn start_install(
        &self,
        _staged_path: std::path::PathBuf,
        _offer: VerifiedUpdateOffer,
        _tx: async_channel::Sender<UpdateUiMessage>,
    ) {
    }
    fn cancel(&self) {}
    fn open_external_url(&self, _url: &str) -> bool {
        true
    }
}

impl StartupRegistrar for MockStartupRegistrar {
    fn is_enabled(&self, _expected_exe: &Path) -> Result<bool, PlatformError> {
        Ok(self.enabled.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn set_enabled(&self, enabled: bool, _exe_path: &Path) -> Result<(), PlatformError> {
        if let Some(msg) = self.fail_with {
            return Err(PlatformError::Os {
                op: "mock_startup",
                detail: msg.to_owned(),
            });
        }
        self.enabled
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

fn make_shared(dir: &Path) -> Arc<SharedAppState> {
    let storage: Box<dyn StorageBackend> =
        Box::new(WorkspaceStorage::open(dir).expect("open temp storage"));
    let meta = storage.load_metadata().sanitized();
    let active = storage.active_tab_id().to_owned();
    let (pos_wake_tx, _) = async_channel::bounded(4);
    let (open_settings_tx, _) = async_channel::bounded(4);
    let (idle_wake_tx, _) = async_channel::bounded(4);
    Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: platform_window_controller(),
        raw_hwnd: AtomicIsize::new(0),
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
        meta_save_gen: std::sync::atomic::AtomicU64::new(0),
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
        sync_runtime_state: Arc::new(Mutex::new(
            scratchpad_app::sync_service::SyncRuntimeState::default(),
        )),
        active_dirty_note: Arc::new(Mutex::new(None)),
    })
}

fn test_window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            size(px(740.), px(520.)),
        ))),
        ..Default::default()
    }
}

#[gpui_kit::test]
async fn empty_state_renders_and_tab_create_switch_close_keep_stable_ids(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_scratchpad_keys(cx);
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let shared = make_shared(dir.path());
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(test_window_options(), cx, move |window, cx| {
                let v = cx
                    .new(|cx| ScratchpadView::new(shared, Theme::dark(), false, None, window, cx));
                let fh = v.read(cx).editor_focus_handle().clone();
                window.focus(&fh, cx);
                v
            })
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("scratchpad-root").visible());
        assert!(window.find("new-tab-btn").visible());
        assert!(window.find("settings-btn").visible());
        assert_eq!(view.read(cx).workspace.tab_count(), 1);
        assert!(view.read(cx).workspace.active().is_empty());

        let first_id = view.read(cx).workspace.active_tab_id().as_str().to_owned();
        window.click("new-tab-btn", cx);
        assert_eq!(view.read(cx).workspace.tab_count(), 2);
        let second_id = view.read(cx).workspace.active_tab_id().as_str().to_owned();
        assert_ne!(first_id, second_id);

        let close_id = SharedString::from(format!("close-tab-{second_id}"));
        assert!(window.try_find(close_id.clone()).is_some());
        window.click(close_id.clone(), cx);
        assert_eq!(view.read(cx).workspace.tab_count(), 1);
        assert_eq!(view.read(cx).workspace.active_tab_id().as_str(), first_id);
        assert!(window.try_find(close_id).is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn find_pill_focuses_input_counts_matches_and_escape_restores_editor_focus(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_scratchpad_keys(cx);
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let shared = make_shared(dir.path());
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(test_window_options(), cx, move |window, cx| {
                let v = cx.new(|cx| {
                    let mut sv =
                        ScratchpadView::new(shared, Theme::dark(), false, None, window, cx);
                    sv.workspace
                        .active_mut()
                        .paste_plain_text("alpha beta alpha gamma");
                    sv
                });
                let fh = v.read(cx).editor_focus_handle().clone();
                window.focus(&fh, cx);
                v
            })
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-f", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Find);
        assert!(window.try_find("popover-find").is_some());
        assert_eq!(window.find("popover-input").focused(), Some(true));

        window.input("alpha", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(view.read(cx).find_matches.len(), 2);

        window.press("escape", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::None);
        assert!(window.try_find("popover-find").is_none());
        let editor_focused = view.read(cx).editor_focus_handle().is_focused(window);
        assert!(editor_focused, "Escape must restore focus to editor");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn link_pill_validates_url_and_rename_pill_updates_title(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_scratchpad_keys(cx);
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let shared = make_shared(dir.path());
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(test_window_options(), cx, move |window, cx| {
                let v = cx.new(|cx| {
                    let mut sv =
                        ScratchpadView::new(shared, Theme::dark(), false, None, window, cx);
                    sv.workspace.active_mut().paste_plain_text("example link");
                    sv.workspace.active_mut().select_all();
                    sv
                });
                let fh = v.read(cx).editor_focus_handle().clone();
                window.focus(&fh, cx);
                v
            })
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-k", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Link);
        window.input("javascript:alert(1)", cx);
        window.press("enter", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::None);
        assert_eq!(
            view.read(cx).status_text(),
            Some("Use an http://, https://, or mailto: link.")
        );

        window.press("f2", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::RenameTab);
        window.press("secondary-a", cx);
        window.input("Inbox", cx);
        window.press("enter", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::None);
        let active_ix = view.read(cx).workspace.active_tab_index();
        assert_eq!(view.read(cx).workspace.tab_title(active_ix), "Inbox");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn settings_edits_theme_switch_and_error_states(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        scratchpad_app::settings_view::bind_settings_keys(cx);
    });
    let applied = Arc::new(Mutex::new(Vec::<AppSettings>::new()));
    let applied_cb = applied.clone();
    let on_apply: scratchpad_app::settings_view::ApplySettingsFn =
        Arc::new(move |settings, _| applied_cb.lock().push(settings));
    let on_close: scratchpad_app::settings_view::CloseSettingsFn = Arc::new(|| {});
    let registrar: Arc<dyn StartupRegistrar> = Arc::new(MockStartupRegistrar {
        enabled: AtomicBool::new(false),
        fail_with: Some("permission denied"),
    });
    let integration: Arc<dyn SystemIntegrationController> = Arc::new(MockIntegrationController);
    let update_ctrl: Arc<dyn UpdateController> = Arc::new(MockUpdateController);
    let (update_tx, _update_rx) = new_update_channel();

    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(test_window_options(), cx, move |window, cx| {
                cx.new(|cx| {
                    SettingsView::new(
                        AppSettings::default(),
                        SettingsSection::Typography,
                        true,
                        "Ctrl+Alt+Space".to_owned(),
                        Some("Hotkey conflict".to_owned()),
                        registrar,
                        integration,
                        update_ctrl,
                        update_tx,
                        UpdateState::Idle,
                        None,
                        Arc::new(scratchpad_app::sync_service::NoopSyncUiController::new(
                            std::path::PathBuf::from("vault"),
                        )),
                        Arc::new(|_, _| {}),
                        on_apply,
                        on_close,
                        window,
                        cx,
                    )
                })
            })
        })
        .await
        .expect("open settings");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("scratchpad-settings-root").visible());

        // Switch to General: toggle launch at login fails cleanly with Alert banner.
        view.update(cx, |v, cx| v.select_section(SettingsSection::General, cx));
        window.render_frame(cx);
        window.click("toggle-launch-login", cx);
        assert!(view.read(cx).startup_error().is_some());
        assert!(window.try_find("startup-error-banner").is_some());

        // Opening position RadioGroup updates persisted corner setting.
        window.click("corner-option-top-right", cx);
        assert_eq!(view.read(cx).settings.window_corner, WindowCorner::TopRight);

        // Appearance shows High Contrast override status and domain-keyed theme cards.
        view.update(cx, |v, cx| {
            v.select_section(SettingsSection::Appearance, cx)
        });
        window.render_frame(cx);
        assert!(window.try_find("hc-override-status").is_some());
        assert!(window.try_find("theme-card-dracula").is_some());
        window.click("theme-card-dracula", cx);
        assert_eq!(
            view.read(cx).settings.theme_id,
            ThemeId::from_raw("dracula")
        );

        // Keybinds shows hotkey conflict Alert.
        view.update(cx, |v, cx| {
            v.select_section(SettingsSection::ShortcutsPrivacy, cx)
        });
        window.render_frame(cx);
        assert!(window.try_find("hotkey-error-banner").is_some());

        // Updates renders status card, toggles, and safe Releases link.
        view.update(cx, |v, cx| v.select_section(SettingsSection::Updates, cx));
        window.render_frame(cx);
        assert!(window.try_find("updates-status-card").is_some());
        assert!(window.try_find("toggle-auto-check-updates").is_some());
        assert!(window.try_find("toggle-prerelease-updates").is_some());
        assert!(window.try_find("updates-releases-link").is_some());
    })
    .unwrap();

    assert!(applied.lock().len() >= 2);
}

#[gpui_kit::test]
async fn link_pill_prefills_caret_url_paste_raw_respects_popover_and_footer_precedence(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_scratchpad_keys(cx);
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let shared = make_shared(dir.path());
    let (handle, view) = cx
        .update(|cx| {
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(332.), px(420.)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(opts, cx, move |window, cx| {
                let v = cx.new(|cx| {
                    let mut sv = ScratchpadView::new(
                        shared,
                        Theme::dark(),
                        false,
                        Some("Hotkey conflict".to_owned()),
                        window,
                        cx,
                    );
                    sv.workspace
                        .active_mut()
                        .paste_plain_text("[docs](https://example.com/docs)");
                    sv.workspace
                        .active_mut()
                        .set_cursor(scratchpad_core::Position::new(0, 2), false);
                    sv
                });
                let fh = v.read(cx).editor_focus_handle().clone();
                window.focus(&fh, cx);
                v
            })
        })
        .await
        .expect("open window");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Caret URL takes priority over sticky hotkey_error in footer even at 332px width.
        assert_eq!(
            view.read(cx).effective_footer_text(),
            "https://example.com/docs"
        );
        // Hovered URL takes priority over caret URL.
        view.update(cx, |v, cx| {
            v.hovered_link_url = Some("https://hover.example/path".to_owned());
            cx.notify();
        });
        assert_eq!(
            view.read(cx).effective_footer_text(),
            "https://hover.example/path"
        );
        // Clearing hover falls back to caret URL.
        view.update(cx, |v, cx| {
            v.cancel_pointer_gesture(scratchpad_core::CancelReason::Blur);
            cx.notify();
        });
        assert_eq!(
            view.read(cx).effective_footer_text(),
            "https://example.com/docs"
        );

        // OpenLinkPill pre-populates popover_input_state with link_at_caret().
        window.press("secondary-k", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Link);
        assert_eq!(
            view.read(cx).popover_input_entity().read(cx).value(),
            "https://example.com/docs"
        );

        // PasteRaw while popover is open must NOT mutate the document.
        let before = view.read(cx).workspace.active().to_markdown();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("INJECTED".to_owned()));
        window.press("secondary-shift-v", cx);
        assert_eq!(view.read(cx).workspace.active().to_markdown(), before);

        // Finding 5: Valid URL submitted inside CodeBlock reports context error, not invalid URL.
        window.press("escape", cx);
        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            v.workspace
                .active_mut()
                .paste_plain_text("```rust\nlet x = 1;\n```");
            v.workspace
                .active_mut()
                .set_cursor(scratchpad_core::Position::new(0, 0), false);
            cx.notify();
        });
        window.press("secondary-k", cx);
        window.input("https://example.com", cx);
        window.press("enter", cx);
        assert_eq!(
            view.read(cx).status_text(),
            Some("Links can't be added inside code or horizontal rules.")
        );
    })
    .unwrap();
}
