#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use scratchpad_app::settings_view::{
    OpenTabFn, SettingsSection, SettingsView, SystemIntegrationController, bind_settings_keys,
};
use scratchpad_app::sync_service::{
    LiveSyncUiController, SyncRuntimeState, SyncService, SyncUiController,
};
use scratchpad_app::theme::Theme;
use scratchpad_app::update_service::{
    DEFAULT_RELEASES_PAGE_URL, LiveUpdateController, PostUpdateHandoff, ReconcileOutcome,
    UpdateController, UpdateErrorKind, UpdateState, UpdateUiMessage, VerifiedUpdateOffer,
    new_update_channel, reconcile_post_update,
};
use scratchpad_app::view::{PositionCommand, ScratchpadView, SharedAppState, bind_scratchpad_keys};
use scratchpad_platform::current::{
    HotkeyService, PlatformWindowController, SingleInstanceGuard, SingleInstanceOutcome,
    init_process, install_popup_resize_hook, open_system_settings, process_cpu_ms,
    process_memory_snapshot, qpc_elapsed_ms, qpc_now, query_accessibility_settings,
    query_system_integration, request_accessibility_permission, request_running_instance_quit,
    write_cli_stdout,
};
use scratchpad_platform::{
    HotkeyEvent, HotkeySpec, LogicalSize, MIN_POPUP_HEIGHT_LOGICAL, MIN_POPUP_WIDTH_LOGICAL,
    ResizeCommitEvent, StartupRegistrar, SystemIntegrationReport, SystemSettingsPane,
    VisibilityState, WindowAnchor, WindowController, platform_startup_registrar,
};
use scratchpad_storage::{
    SavedWindowPos, StorageBackend, UpdateHandoffReceipt, VaultStorage, WindowCorner,
    default_storage_dir,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Entity, QuitMode, WindowBounds,
    WindowKind, WindowOptions, WindowingRequest, px, size,
};

const SETTINGS_WIDTH: f32 = 740.0;
const SETTINGS_HEIGHT: f32 = 520.0;
const SETTINGS_MIN_WIDTH: f32 = 620.0;
const SETTINGS_MIN_HEIGHT: f32 = 420.0;
const IDLE_HEADLESS_AC: Duration = Duration::from_secs(300);
const IDLE_HEADLESS_BATTERY: Duration = Duration::from_secs(45);

type PopupWindowSlot = (AnyWindowHandle, Entity<ScratchpadView>);
type SettingsWindowSlot = (AnyWindowHandle, Entity<SettingsView>);

fn corner_to_anchor(corner: WindowCorner) -> WindowAnchor {
    match corner.normalized() {
        WindowCorner::BottomLeft | WindowCorner::Free | WindowCorner::Unknown => {
            WindowAnchor::BottomLeft
        }
        WindowCorner::BottomRight => WindowAnchor::BottomRight,
        WindowCorner::TopLeft => WindowAnchor::TopLeft,
        WindowCorner::TopRight => WindowAnchor::TopRight,
        WindowCorner::Center => WindowAnchor::Center,
    }
}

fn position_popup(
    controller: &dyn WindowController,
    hwnd: isize,
    logical_size: LogicalSize,
    corner: WindowCorner,
    manual_pos: Option<SavedWindowPos>,
) {
    if corner == WindowCorner::Free
        && let Some(pos) = manual_pos
        && controller
            .position_at_manual_origin(hwnd, logical_size, pos.x, pos.y)
            .is_some()
    {
        return;
    }
    controller.position_on_cursor_monitor(hwnd, logical_size, corner_to_anchor(corner));
}

struct CliOptions {
    data_dir: Option<PathBuf>,
    bench_latency: bool,
    start_hidden: bool,
    post_update: bool,
    version: bool,
    quit: bool,
}

fn is_driver_mode() -> bool {
    cfg!(all(feature = "driver", debug_assertions))
        && std::env::var("GPUI_KIT_DRIVER").ok().is_some_and(|v| {
            let v = v.trim();
            v == "stdin" || v.starts_with("socket:")
        })
}

fn parse_cli() -> CliOptions {
    let mut opts = CliOptions {
        data_dir: None,
        bench_latency: false,
        start_hidden: false,
        post_update: false,
        version: false,
        quit: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bench-latency" => opts.bench_latency = true,
            "--start-hidden" => opts.start_hidden = true,
            "--post-update" => opts.post_update = true,
            "--version" | "-V" => opts.version = true,
            "--quit" => opts.quit = true,
            "--data-dir" => match args.next() {
                Some(p) if !p.is_empty() => opts.data_dir = Some(PathBuf::from(p)),
                _ => {
                    eprintln!("Error: --data-dir requires a non-empty directory path");
                    std::process::exit(2);
                }
            },
            _ => {}
        }
    }
    opts
}

fn version_banner() -> String {
    format!(
        "scratchpad {} (commit {}, {}, {}, dirty={})\n",
        env!("SCRATCHPAD_DISPLAY_VERSION"),
        env!("SCRATCHPAD_GIT_SHA"),
        env!("SCRATCHPAD_BUILD_TARGET"),
        env!("SCRATCHPAD_BUILD_PROFILE"),
        env!("SCRATCHPAD_GIT_DIRTY"),
    )
}

fn install_privacy_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        // Never log document content, keystrokes, or clipboard strings on panic.
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_owned());
        eprintln!("Scratchpad panic at {loc}");
    }));
}

struct LiveIntegrationController {
    hotkey_service: Arc<Mutex<Option<Arc<HotkeyService>>>>,
    hotkey_label: String,
    hotkey_error: Arc<Mutex<Option<String>>>,
}

impl SystemIntegrationController for LiveIntegrationController {
    fn query_report(&self, launch_at_login: bool) -> SystemIntegrationReport {
        let guard = self.hotkey_service.lock();
        #[cfg(target_os = "macos")]
        let (status_active, status_visible, hk_ok) = guard
            .as_ref()
            .map(|svc| {
                let (a, v) = svc.status_bar_state();
                (a, v, svc.is_hotkey_registered())
            })
            .unwrap_or((false, false, false));
        #[cfg(not(target_os = "macos"))]
        let (status_active, status_visible, hk_ok) = (
            guard.is_some(),
            true,
            guard.is_some() && self.hotkey_error.lock().is_none(),
        );
        query_system_integration(
            status_active,
            status_visible,
            hk_ok,
            &self.hotkey_label,
            launch_at_login,
        )
    }

    fn trigger_action(&self, item_id: &str) -> Result<Option<String>, String> {
        match item_id {
            "accessibility" => {
                if request_accessibility_permission() {
                    Ok(Some("Accessibility permission is granted.".to_owned()))
                } else {
                    let _ = open_system_settings(SystemSettingsPane::Accessibility);
                    Ok(Some(
                        "Opened Privacy & Security → Accessibility. Toggle Scratchpad on (if it's already listed from an older build, remove it with − and re-add it)."
                            .to_owned(),
                    ))
                }
            }
            "global_hotkey" => {
                #[cfg(target_os = "macos")]
                {
                    let svc = self.hotkey_service.lock().clone();
                    if let Some(svc) = svc {
                        match svc.retry_register_hotkey() {
                            Ok(()) => {
                                *self.hotkey_error.lock() = None;
                                return Ok(Some(format!(
                                    "Registered {} successfully.",
                                    self.hotkey_label
                                )));
                            }
                            Err(err) => {
                                let msg = format!("Couldn't register {}: {err}", self.hotkey_label);
                                *self.hotkey_error.lock() = Some(msg.clone());
                                return Err(msg);
                            }
                        }
                    }
                    Err("Hotkey service is not initialized.".to_owned())
                }
                #[cfg(not(target_os = "macos"))]
                {
                    Ok(None)
                }
            }
            "status_bar" => {
                #[cfg(target_os = "macos")]
                {
                    if let Some(svc) = self.hotkey_service.lock().clone() {
                        svc.ensure_status_bar_item();
                        return Ok(Some("Menu bar icon restored.".to_owned()));
                    }
                    Err("Status bar service is not initialized.".to_owned())
                }
                #[cfg(not(target_os = "macos"))]
                {
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }

    fn open_settings_pane(&self, pane: SystemSettingsPane) {
        let _ = open_system_settings(pane);
    }
}

async fn ensure_windowed(cx: &mut AsyncApp) {
    #[cfg(not(target_os = "macos"))]
    {
        if cx.update(|cx| cx.graphical_environment()).is_none() {
            let _ = cx
                .update(|cx| {
                    cx.request_windowing(WindowingRequest::Windowed(
                        gpui_kit::GraphicalEnvironment::detect(),
                    ))
                })
                .await;
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Keep macOS ActivationPolicy::Accessory (menu bar only, no Dock icon).
        let _ = cx;
    }
}

fn extract_raw_window_handle(window: &gpui_kit::Window) -> isize {
    let Ok(wh) = HasWindowHandle::window_handle(window) else {
        return 0;
    };
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(h) => {
            scratchpad_platform::current::ns_window_from_ns_view(h.ns_view.as_ptr())
        }
        _ => 0,
    }
}

fn spawn_save_metadata(shared: &Arc<SharedAppState>, executor: &gpui_kit::BackgroundExecutor) {
    let meta = shared.snapshot_metadata();
    let save_gen = shared.next_meta_save_gen();
    let shared_bg = shared.clone();
    executor
        .spawn(async move {
            shared_bg.save_metadata_ordered(&meta, save_gen);
        })
        .detach();
}

fn push_update_error(
    cx: &mut AsyncApp,
    state_slot: &Arc<Mutex<UpdateState>>,
    settings_slot: &Arc<Mutex<Option<SettingsWindowSlot>>>,
    message: String,
) {
    let fail = UpdateState::Error {
        kind: UpdateErrorKind::Io,
        message,
        retryable: true,
        fallback_url: DEFAULT_RELEASES_PAGE_URL.to_owned(),
    };
    *state_slot.lock() = fail.clone();
    if let Some((sh, view)) = settings_slot.lock().clone() {
        let _ = cx.update_window(sh, |_, _, cx| {
            view.update(cx, |v, cx| v.set_update_state(fail, cx));
        });
    }
}

async fn open_popup_window(
    cx: &mut AsyncApp,
    shared: Arc<SharedAppState>,
    resize_tx: async_channel::Sender<ResizeCommitEvent>,
    hotkey_error: Option<String>,
    show_initially: bool,
    high_contrast_override: Option<bool>,
) -> anyhow::Result<PopupWindowSlot> {
    let high_contrast =
        high_contrast_override.unwrap_or_else(|| query_accessibility_settings().high_contrast);
    let theme = Theme::effective(&shared.settings.lock().theme_id, high_contrast);
    let initial_size = *shared.window_size.lock();
    let bounds = cx.update(|cx| {
        Bounds::centered(
            None,
            size(px(initial_size.width), px(initial_size.height)),
            cx,
        )
    });
    let shared_for_view = shared.clone();
    // On macOS, create the window hidden first so `configure_popup_chrome` (which adjusts
    // `styleMask` and hides traffic lights) and `position_popup` run before the window appears,
    // avoiding center-flash and spurious `windowDidResignKey:` auto-hide on initial open.
    let open_visible = if is_driver_mode() {
        true
    } else if cfg!(target_os = "macos") {
        false
    } else {
        show_initially
    };
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(
                        px(MIN_POPUP_WIDTH_LOGICAL),
                        px(MIN_POPUP_HEIGHT_LOGICAL),
                    )),
                    titlebar: None,
                    kind: if cfg!(target_os = "macos") {
                        // Use a real NSWindow on macOS (not NonactivatingPanel NSPanel) so clicking a
                        // pinned/unfocused window reliably activates the app and becomes the key window.
                        WindowKind::Normal
                    } else {
                        WindowKind::PopUp
                    },
                    is_resizable: true,
                    is_minimizable: false,
                    focus: open_visible,
                    show: open_visible,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let view = cx.new(|cx| {
                        ScratchpadView::new(
                            shared_for_view,
                            theme,
                            high_contrast,
                            hotkey_error,
                            window,
                            cx,
                        )
                    });
                    let focus_handle = view.read(cx).focus_handle.clone();
                    if open_visible {
                        window.focus(&focus_handle, cx);
                    }
                    view
                },
            )
        })
        .await?;

    let (hwnd, pinned) = cx.update_window(handle, |_, window, cx| {
        let hwnd = extract_raw_window_handle(window);
        if hwnd != 0 {
            shared.raw_hwnd.store(hwnd, Ordering::Release);
        }
        (hwnd, view.read(cx).pinned)
    })?;

    // Run platform chrome, resize hooks, positioning, and initial show BEFORE arming the
    // blur-to-hide observer and outside update_window so synchronous callbacks don't re-enter.
    if hwnd != 0 {
        let win_in_size_move = Arc::new(AtomicBool::new(false));
        *shared.in_size_move.lock() = win_in_size_move.clone();
        install_popup_resize_hook(hwnd, resize_tx, win_in_size_move);
        if !is_driver_mode() {
            shared.controller.configure_popup_chrome(hwnd, false);
            let corner = shared.settings.lock().window_corner.normalized();
            let manual_pos = *shared.manual_window_pos.lock();
            let live_size = *shared.window_size.lock();
            position_popup(
                shared.controller.as_ref(),
                hwnd,
                live_size,
                corner,
                manual_pos,
            );
            shared.controller.set_always_on_top(hwnd, pinned);
            if show_initially {
                *shared.suppress_blur_until.lock() =
                    Some(Instant::now() + Duration::from_millis(600));
                shared.controller.show_and_focus(hwnd);
            }
        }
    }

    let _ = cx.update_window(handle, |_, window, cx| {
        let shared_blur = shared.clone();
        view.update(cx, |view, cx| {
            if show_initially {
                window.focus(&view.focus_handle, cx);
            }
            if !is_driver_mode() {
                cx.observe_window_activation(window, move |view, window, cx| {
                    let in_grace = shared_blur
                        .suppress_blur_until
                        .lock()
                        .is_some_and(|until| Instant::now() < until);
                    if !window.is_window_active() {
                        view.cancel_pointer_gesture(scratchpad_core::CancelReason::Blur);
                        cx.notify();
                    }
                    if !window.is_window_active()
                        && !in_grace
                        && !view.pinned
                        && !shared_blur.settings_open.load(Ordering::Acquire)
                        && !shared_blur.is_dragging.load(Ordering::Acquire)
                        && !shared_blur.in_size_move.lock().load(Ordering::Acquire)
                    {
                        let h = shared_blur.raw_hwnd.load(Ordering::Acquire);
                        if h != 0 {
                            let tab_id = view.workspace.active_tab_id().as_str().to_owned();
                            let md = view.workspace.active().to_markdown();
                            let shared_bg = shared_blur.clone();
                            let tab_gen = shared_blur.next_tab_save_gen(&tab_id);
                            cx.background_executor()
                                .spawn(async move {
                                    let _ = shared_bg.commit_tab_ordered(&tab_id, &md, tab_gen);
                                })
                                .detach();
                            shared_blur.prev_foreground.store(0, Ordering::Release);
                            shared_blur.controller.hide_and_restore_focus(h, None);
                            shared_blur.controller.trim_working_set();
                            *shared_blur.last_dismiss_instant.lock() = Some(Instant::now());
                            let _ = shared_blur.idle_wake_tx.try_send(());
                        }
                    }
                })
                .detach();
            }
            cx.notify();
        });
        window.refresh();
    });

    Ok((handle, view))
}

#[allow(clippy::too_many_arguments)]
async fn open_or_focus_settings_window(
    cx: &mut AsyncApp,
    shared: Arc<SharedAppState>,
    popup_slot: Arc<Mutex<Option<PopupWindowSlot>>>,
    settings_slot: Arc<Mutex<Option<SettingsWindowSlot>>>,
    startup_registrar: Arc<dyn StartupRegistrar>,
    integration_controller: Arc<dyn SystemIntegrationController>,
    update_controller: Arc<dyn UpdateController>,
    update_tx: async_channel::Sender<UpdateUiMessage>,
    update_state_slot: Arc<Mutex<scratchpad_app::update_service::UpdateState>>,
    update_offer_slot: Arc<Mutex<Option<VerifiedUpdateOffer>>>,
    hotkey_label: String,
    hotkey_error_slot: Arc<Mutex<Option<String>>>,
    target_section: Option<SettingsSection>,
) {
    let a11y = query_accessibility_settings();

    let existing = settings_slot.lock().clone();
    if let Some((handle, view)) = existing {
        let alive = cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |v, cx| {
                    v.os_high_contrast = a11y.high_contrast;
                    v.hotkey_error = hotkey_error_slot.lock().clone();
                    v.refresh_sync_snapshot(cx);
                    if let Some(sec) = target_section {
                        v.select_section(sec, cx);
                    } else {
                        v.refresh_integration_status(cx);
                    }
                    cx.activate(true);
                    window.activate_window();
                    window.focus(&v.focus_handle, cx);
                    cx.notify();
                });
            })
            .is_ok();
        if alive {
            return;
        }
        *settings_slot.lock() = None;
        shared.settings_open.store(false, Ordering::Release);
    }

    shared.settings_open.store(true, Ordering::Release);
    *shared.last_dismiss_instant.lock() = None;
    ensure_windowed(cx).await;

    let initial_settings = shared.settings.lock().clone().sanitized();
    let initial_section = target_section.unwrap_or(SettingsSection::Typography);
    let initial_hk_err = hotkey_error_slot.lock().clone();
    let initial_update_state = update_state_slot.lock().clone();
    let initial_update_offer = update_offer_slot.lock().clone();
    let shared_for_prepare = shared.clone();
    let sync_controller: Arc<dyn SyncUiController> = Arc::new(
        LiveSyncUiController::new(
            shared.storage.clone(),
            shared.sync_handle.lock().clone(),
            shared.sync_runtime_state.clone(),
        )
        .with_prepare_switch(Arc::new(move |mode| {
            // Bump all pending save generations and flush or discard active unsaved edits
            // BEFORE switching vaults so an in-flight debounce timer never overwrites another vault.
            shared_for_prepare.bump_all_save_gens();
            let dirty = shared_for_prepare.active_dirty_note.lock().take();
            if let Some(d) = dirty
                && matches!(
                    mode,
                    scratchpad_storage::VaultSwitchMode::MoveExisting
                        | scratchpad_storage::VaultSwitchMode::MergeIntoExisting
                )
            {
                let mut guard = shared_for_prepare.storage.lock();
                let _ = guard.commit_tab(&d.tab_id, &d.markdown);
            }
        })),
    );
    let popup_for_open_tab = popup_slot.clone();
    let shared_for_open_tab = shared.clone();
    let on_open_tab: OpenTabFn = Arc::new(move |tab_id: String, cx: &mut App| {
        *shared_for_open_tab.active_tab_id.lock() = tab_id.clone();
        *shared_for_open_tab.last_dismiss_instant.lock() = None;
        if let Some((popup_handle, popup_view)) = popup_for_open_tab.lock().clone() {
            let _ = popup_handle.update(cx, |_, window, cx| {
                let focus_handle = popup_view.update(cx, |view, cx| {
                    view.focus_tab_by_id(&tab_id, window, cx);
                    view.focus_handle.clone()
                });
                let hwnd = shared_for_open_tab.raw_hwnd.load(Ordering::Acquire);
                if hwnd != 0 && !is_driver_mode() {
                    *shared_for_open_tab.suppress_blur_until.lock() =
                        Some(Instant::now() + Duration::from_millis(600));
                    shared_for_open_tab.controller.show_and_focus(hwnd);
                }
                window.activate_window();
                window.focus(&focus_handle, cx);
                window.refresh();
            });
        }
    });
    let shared_apply = shared.clone();
    let popup_apply = popup_slot.clone();
    let on_apply = Arc::new(
        move |new_settings: scratchpad_storage::AppSettings, cx: &mut App| {
            let mut clean = new_settings.sanitized();
            let hc = query_accessibility_settings().high_contrast;
            let prev_corner = {
                let mut cur = shared_apply.settings.lock();
                // Preserve authoritative update metadata written off-window by PersistCheckMeta.
                clean.last_update_check_unix = cur.last_update_check_unix;
                clean.last_update_etag = cur.last_update_etag.clone();
                clean.last_seen_manifest_seq = cur.last_seen_manifest_seq;
                clean.last_seen_manifest_timestamp = cur.last_seen_manifest_timestamp;
                let prev = cur.window_corner.normalized();
                *cur = clean.clone();
                prev
            };

            let should_snap_corner = clean.window_corner != WindowCorner::Free
                && (clean.window_corner != prev_corner
                    || shared_apply.manual_window_pos.lock().is_some());
            if should_snap_corner {
                *shared_apply.manual_window_pos.lock() = None;
            }

            if let Some((popup_handle, popup_view)) = popup_apply.lock().clone() {
                let s_clone = clean.clone();
                let _ = popup_handle.update(cx, |_, window, cx| {
                    popup_view.update(cx, |view, cx| {
                        view.apply_settings(s_clone, hc, cx);
                    });
                    window.refresh();
                });
            }

            if should_snap_corner {
                *shared_apply.pending_pos_cmd.lock() =
                    Some(PositionCommand::ApplyCorner(clean.window_corner));
                let _ = shared_apply.pos_wake_tx.try_send(());
            }

            spawn_save_metadata(&shared_apply, cx.background_executor());
        },
    );

    let settings_for_close = settings_slot.clone();
    let shared_for_close = shared.clone();
    let on_close: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        *settings_for_close.lock() = None;
        shared_for_close
            .settings_open
            .store(false, Ordering::Release);
        let main_hwnd = shared_for_close.raw_hwnd.load(Ordering::Acquire);
        if main_hwnd == 0
            || shared_for_close.controller.visibility_state(main_hwnd) == VisibilityState::Hidden
        {
            *shared_for_close.last_dismiss_instant.lock() = Some(Instant::now());
            let _ = shared_for_close.idle_wake_tx.try_send(());
        }
    });
    let on_close_for_view = on_close.clone();

    let bounds =
        cx.update(|cx| Bounds::centered(None, size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)), cx));

    let Ok((handle, view)) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(SETTINGS_MIN_WIDTH), px(SETTINGS_MIN_HEIGHT))),
                    titlebar: Some(gpui_kit::TitlebarOptions {
                        title: Some(initial_section.window_title().into()),
                        ..Default::default()
                    }),
                    kind: WindowKind::Normal,
                    is_resizable: true,
                    is_minimizable: true,
                    focus: true,
                    show: true,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let view = cx.new(|cx| {
                        SettingsView::new(
                            initial_settings,
                            initial_section,
                            a11y.high_contrast,
                            hotkey_label,
                            initial_hk_err,
                            startup_registrar,
                            integration_controller,
                            update_controller,
                            update_tx,
                            initial_update_state,
                            initial_update_offer,
                            sync_controller,
                            on_open_tab,
                            on_apply,
                            on_close_for_view,
                            window,
                            cx,
                        )
                    });
                    let focus_handle = view.read(cx).focus_handle.clone();
                    cx.activate(true);
                    window.focus(&focus_handle, cx);
                    view
                },
            )
        })
        .await
    else {
        shared.settings_open.store(false, Ordering::Release);
        return;
    };

    let popup_sync = popup_slot.clone();
    let hk_err_sync = hotkey_error_slot.clone();
    let _ = cx.update_window(handle, |_, window, cx| {
        let close_cb = on_close.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            close_cb();
            true
        });
        // Auto-refresh macOS permission status when returning from System Settings.
        let popup_ref = popup_sync.clone();
        let hk_ref = hk_err_sync.clone();
        view.update(cx, |_v, cx| {
            cx.observe_window_activation(window, move |view, window, cx| {
                if window.is_window_active() {
                    view.refresh_integration_status(cx);
                    if view.integration_report.hotkey_registered {
                        *hk_ref.lock() = None;
                        if let Some((ph, pv)) = popup_ref.lock().clone() {
                            let _ = ph.update(cx, |_, _, cx| {
                                pv.update(cx, |pv, cx| {
                                    pv.hotkey_error = None;
                                    cx.notify();
                                });
                            });
                        }
                    }
                }
            })
            .detach();
        });
    });

    // While Settings is open on macOS and waiting for Accessibility or shortcut resolution,
    // gently refresh live status every 1.5s so side-by-side System Settings toggles reflect immediately.
    #[cfg(target_os = "macos")]
    {
        let poll_handle = handle;
        let poll_view = view.clone();
        let poll_popup = popup_slot.clone();
        let poll_hk = hotkey_error_slot.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let keep_polling = cx.update_window(poll_handle, |_, _, cx| {
                    poll_view.update(cx, |view, cx| {
                        if view.section == SettingsSection::Permissions {
                            view.refresh_integration_status(cx);
                            if view.integration_report.hotkey_registered {
                                *poll_hk.lock() = None;
                                if let Some((ph, pv)) = poll_popup.lock().clone() {
                                    let _ = ph.update(cx, |_, _, cx| {
                                        pv.update(cx, |pv, cx| {
                                            if pv.hotkey_error.is_some() {
                                                pv.hotkey_error = None;
                                                cx.notify();
                                            }
                                        });
                                    });
                                }
                            }
                        }
                    });
                });
                if keep_polling.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    *settings_slot.lock() = Some((handle, view));
}

fn main() {
    // 1. OS process init (Per-Monitor V2 DPI on Windows; SIGPIPE ignore on macOS).
    init_process();
    install_privacy_panic_hook();
    let launch_t0 = qpc_now();
    let cli = parse_cli();

    if cli.version {
        write_cli_stdout(&version_banner());
        return;
    }

    if cli.quit {
        if !request_running_instance_quit(Duration::from_secs(5)) {
            std::process::exit(1);
        }
        return;
    }

    let driver_mode = is_driver_mode();
    let skip_desktop_integration = cli.bench_latency || driver_mode;

    // 2. Single-instance lock (skipped in --bench-latency / driver mode so tests run alongside any instance).
    // On --post-update relaunch, wait briefly for the exiting previous version to release its mutex.
    let _single_instance = if skip_desktop_integration {
        None
    } else {
        let deadline = cli
            .post_update
            .then(|| Instant::now() + Duration::from_secs(3));
        loop {
            match SingleInstanceGuard::acquire_or_notify() {
                Ok(SingleInstanceOutcome::Primary(guard)) => break Some(guard),
                Ok(SingleInstanceOutcome::AlreadyRunningNotified) => {
                    if let Some(dl) = deadline
                        && Instant::now() < dl
                    {
                        std::thread::sleep(Duration::from_millis(75));
                        continue;
                    }
                    return;
                }
                Err(err) => {
                    eprintln!("Single-instance check failed: {err}");
                    return;
                }
            }
        }
    };

    // 3. Open crash-safe dynamic-tab storage in parallel with GPUI graphics startup.
    let storage_dir = cli.data_dir.unwrap_or_else(default_storage_dir);
    let storage_dir_bg = storage_dir.clone();
    let storage_post_update = cli.post_update;
    let storage_thread = std::thread::Builder::new()
        .name("ScratchpadStorageInit".to_owned())
        .spawn(move || {
            let deadline = storage_post_update.then(|| Instant::now() + Duration::from_secs(3));
            loop {
                match VaultStorage::open(&storage_dir_bg) {
                    Ok(ws) => return Ok(ws),
                    Err(scratchpad_storage::StorageError::AlreadyLocked { .. })
                        if deadline.is_some_and(|dl| Instant::now() < dl) =>
                    {
                        std::thread::sleep(Duration::from_millis(75));
                    }
                    Err(err) => return Err(err),
                }
            }
        })
        .expect("spawn storage init thread");

    let hotkey_spec = HotkeySpec::default();
    let hotkey_label = hotkey_spec.display_label();
    let hotkey_service_slot: Arc<Mutex<Option<Arc<HotkeyService>>>> = Arc::new(Mutex::new(None));
    let hotkey_error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // On Windows, start the dedicated Win32 hidden host thread early; on macOS, AppKit NSStatusBar
    // and Carbon RegisterEventHotKey initialize on the main thread inside `app.run`.
    #[cfg(not(target_os = "macos"))]
    if !skip_desktop_integration {
        match HotkeyService::start(hotkey_spec) {
            Ok(svc) => {
                *hotkey_service_slot.lock() = Some(Arc::new(svc));
            }
            Err(err) => {
                eprintln!("Global hotkey registration warning: {err}");
                *hotkey_error_slot.lock() =
                    Some(format!("Couldn't register {hotkey_label}: {err}"));
            }
        }
    }

    let startup_registrar = platform_startup_registrar();
    let integration_controller: Arc<dyn SystemIntegrationController> =
        Arc::new(LiveIntegrationController {
            hotkey_service: hotkey_service_slot.clone(),
            hotkey_label: hotkey_label.clone(),
            hotkey_error: hotkey_error_slot.clone(),
        });
    let (open_settings_tx, open_settings_rx) = async_channel::bounded::<Option<SettingsSection>>(4);
    let (update_tx, update_rx) = new_update_channel();
    let update_controller: Arc<dyn UpdateController> = Arc::new(LiveUpdateController::from_env());
    let update_state_slot = Arc::new(Mutex::new(
        scratchpad_app::update_service::UpdateState::Idle,
    ));
    let update_offer_slot: Arc<Mutex<Option<VerifiedUpdateOffer>>> = Arc::new(Mutex::new(None));
    let (idle_wake_tx, idle_wake_rx) = async_channel::bounded::<()>(4);
    let (pos_wake_tx, pos_wake_rx) = async_channel::bounded::<()>(1);
    let (resize_tx, resize_rx) = async_channel::bounded::<ResizeCommitEvent>(8);

    let startup_a11y = query_accessibility_settings();
    let startup_hc = startup_a11y.high_contrast;
    let startup_reduced_motion = startup_a11y.reduced_motion;
    #[cfg(target_os = "macos")]
    let app = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .with_windowing(WindowingRequest::Headless);
    #[cfg(not(target_os = "macos"))]
    let app = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit);

    // Join storage AFTER application() finishes graphics init so disk I/O overlaps startup.
    let mut storage: Box<dyn StorageBackend> = match storage_thread.join() {
        Ok(Ok(vault)) => {
            scratchpad_app::theme_catalog::reload_custom_themes(&vault.themes_dir());
            Box::new(vault)
        }
        Ok(Err(err)) => {
            eprintln!("Failed to open storage at {}: {err}", storage_dir.display());
            return;
        }
        Err(_) => {
            eprintln!("Storage init thread panicked");
            return;
        }
    };
    let mut initial_meta = storage.load_metadata().sanitized();
    let consumed_handoff = initial_meta.pending_update_handoff.take();
    let current_ver_str = env!("SCRATCHPAD_VERSION").to_owned();
    let mut initial_update_state = UpdateState::Idle;
    let mut restore_settings_section: Option<SettingsSection> = None;
    let mut restore_popup_visible = false;
    let mut restore_handoff = false;
    let mut post_update_balloon: Option<String> = None;

    if !skip_desktop_integration {
        let handoff_cmp = consumed_handoff.as_ref().map(|h| PostUpdateHandoff {
            from_version: h.from_version.clone(),
            target_version: h.target_version.clone(),
            staged_filename: h.staged_filename.clone(),
        });
        let outcome = {
            let cur_sv = scratchpad_app::update_service::SemVer::parse(&current_ver_str).unwrap_or(
                scratchpad_app::update_service::SemVer {
                    major: 0,
                    minor: 0,
                    patch: 0,
                    pre: Vec::new(),
                },
            );
            reconcile_post_update(
                &cur_sv,
                initial_meta.last_run_version.as_deref(),
                handoff_cmp.as_ref(),
            )
        };

        let mut meta_dirty = consumed_handoff.is_some();
        if initial_meta.last_run_version.as_deref() != Some(current_ver_str.as_str()) {
            initial_meta.last_run_version = Some(current_ver_str.clone());
            meta_dirty = true;
        }
        match outcome {
            ReconcileOutcome::Updated {
                from_version,
                to_version,
                clear_skipped,
            } => {
                if clear_skipped {
                    let _ = initial_meta.settings.skipped_update_version.take();
                }
                initial_meta.pending_update_notice_version = Some(to_version.clone());
                meta_dirty = true;
                initial_update_state = UpdateState::JustUpdated {
                    from_version: Some(from_version),
                    version: to_version.clone(),
                };
                post_update_balloon = Some(to_version);
                if let Some(ref h) = consumed_handoff {
                    restore_handoff = true;
                    restore_popup_visible = h.popup_visible;
                    if h.settings_open {
                        restore_settings_section = h
                            .settings_section
                            .as_deref()
                            .and_then(SettingsSection::from_slug)
                            .or(Some(SettingsSection::Updates));
                    }
                }
            }
            ReconcileOutcome::InstallFailed {
                from_version,
                target_version,
            } => {
                initial_update_state = UpdateState::Error {
                    kind: UpdateErrorKind::Io,
                    message: format!(
                        "Update from {from_version} to {target_version} did not complete. Still running {from_version}."
                    ),
                    retryable: true,
                    fallback_url: DEFAULT_RELEASES_PAGE_URL.to_owned(),
                };
                if let Some(ref h) = consumed_handoff {
                    restore_handoff = true;
                    restore_popup_visible = h.popup_visible;
                    if h.settings_open {
                        restore_settings_section = Some(SettingsSection::Updates);
                    }
                }
            }
            ReconcileOutcome::FirstRun
            | ReconcileOutcome::NoChange
            | ReconcileOutcome::Downgraded { .. } => {}
        }
        if meta_dirty {
            let _ = storage.save_metadata(&initial_meta);
        }

        // Clean stale/verified installer artifacts off the UI thread with reparse/containment guards.
        #[cfg(any(windows, target_os = "macos"))]
        {
            let cleanup_ctrl = LiveUpdateController::from_env();
            let data_dir_guard = storage_dir.clone();
            let _ = std::thread::Builder::new()
                .name("ScratchpadUpdateCleanup".to_owned())
                .spawn(move || {
                    let exe_dir = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
                    let mut protected: Vec<&std::path::Path> = vec![data_dir_guard.as_path()];
                    if let Some(ref d) = exe_dir {
                        protected.push(d.as_path());
                    }
                    let _ = cleanup_ctrl.cleanup_staging(&protected);
                });
        }
    }

    #[cfg(windows)]
    if let Some(ref ver) = post_update_balloon
        && let Some(svc) = hotkey_service_slot.lock().as_ref()
    {
        svc.show_tray_notification(
            "Scratchpad updated",
            &format!("Updated to version {ver}. Your notes and settings were preserved."),
        );
    }
    #[cfg(not(windows))]
    let _ = post_update_balloon;

    *update_state_slot.lock() = initial_update_state;

    let initial_active_id = storage.active_tab_id().to_owned();
    let initial_theme = Theme::effective(&initial_meta.settings.theme_id, startup_hc);

    let shared = Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: Arc::new(PlatformWindowController),
        raw_hwnd: AtomicIsize::new(0),
        prev_foreground: AtomicIsize::new(0),
        active_tab_id: Mutex::new(initial_active_id),
        pinned: Mutex::new(initial_meta.pinned),
        window_size: Mutex::new(LogicalSize {
            width: initial_meta.window_width,
            height: initial_meta.window_height,
        }),
        manual_window_pos: Mutex::new(initial_meta.manual_window_pos),
        settings: Mutex::new(initial_meta.settings),
        last_run_version: Mutex::new(initial_meta.last_run_version),
        pending_update_notice: Mutex::new(initial_meta.pending_update_notice_version),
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
    let dirty_for_sync = shared.active_dirty_note.clone();
    let sync_service = SyncService::start_with_runtime_state(
        shared.storage.clone(),
        Arc::new(move || dirty_for_sync.lock().clone()),
        shared.sync_runtime_state.clone(),
    );
    if let Some(ref svc) = sync_service {
        *shared.sync_handle.lock() = Some(svc.handle());
    }
    let shared_for_quit = shared.clone();
    let hk_svc_for_run = hotkey_service_slot.clone();
    let hk_err_for_run = hotkey_error_slot.clone();

    app.run(move |cx: &mut App| {
        // Must be called once before creating any component-backed views or windows.
        gpui_kit::init(cx);
        initial_theme.sync_component_theme(
            startup_hc || initial_theme.id.is_high_contrast(),
            startup_reduced_motion,
            cx,
        );
        bind_scratchpad_keys(cx);
        bind_settings_keys(cx);

        // On macOS, initialize the NSStatusBar icon & Carbon global hotkey on the main thread
        // now that NSApplication is running.
        #[cfg(target_os = "macos")]
        if !skip_desktop_integration {
            let (svc, err) = HotkeyService::start_with_partial_fallback(hotkey_spec);
            if let Some(e) = err {
                eprintln!("Global hotkey registration warning: {e}");
                *hk_err_for_run.lock() = Some(format!("Couldn't register {hotkey_label}: {e}"));
            }
            *hk_svc_for_run.lock() = Some(Arc::new(svc));
        }

        let hotkey_rx = hk_svc_for_run.lock().as_ref().map(|s| s.receiver());
        let hotkey_for_quit = hk_svc_for_run.clone();

        let active_window: Arc<Mutex<Option<PopupWindowSlot>>> = Arc::new(Mutex::new(None));
        let settings_window: Arc<Mutex<Option<SettingsWindowSlot>>> = Arc::new(Mutex::new(None));

        let rsz_shared = shared_for_quit.clone();
        let rsz_popup = active_window.clone();
        let rsz_settings = settings_window.clone();
        cx.spawn(async move |cx| {
            while let Ok(evt) = resize_rx.recv().await {
                let saved_pos = SavedWindowPos {
                    x: evt.rect.x,
                    y: evt.rect.y,
                };
                *rsz_shared.window_size.lock() = evt.logical_size;
                *rsz_shared.manual_window_pos.lock() = Some(saved_pos);
                rsz_shared.settings.lock().window_corner = WindowCorner::Free;
                let s_now = rsz_shared.settings.lock().clone().sanitized();
                let hc = query_accessibility_settings().high_contrast;
                if let Some((h, view)) = rsz_popup.lock().clone() {
                    let s_clone = s_now.clone();
                    let sz = evt.logical_size;
                    let _ = cx.update_window(h, |_, _, cx| {
                        view.update(cx, |v, cx| {
                            v.sync_window_geometry(sz, Some(saved_pos));
                            v.apply_settings(s_clone, hc, cx);
                        });
                    });
                }
                if let Some((sh, view)) = rsz_settings.lock().clone() {
                    let _ = cx.update_window(sh, |_, _, cx| {
                        view.update(cx, |v, cx| {
                            v.settings.window_corner = WindowCorner::Free;
                            cx.notify();
                        });
                    });
                }
                spawn_save_metadata(&rsz_shared, cx.background_executor());
            }
        })
        .detach();

        let pos_shared = shared_for_quit.clone();
        let pos_window = active_window.clone();
        let pos_settings = settings_window.clone();
        cx.spawn(async move |cx| {
            while pos_wake_rx.recv().await.is_ok() {
                let Some(cmd) = pos_shared.pending_pos_cmd.lock().take() else {
                    continue;
                };
                let hwnd = pos_shared.raw_hwnd.load(Ordering::Acquire);
                let live_size = *pos_shared.window_size.lock();
                match cmd {
                    PositionCommand::DragMove {
                        grab_frac_x,
                        grab_offset_y_logical,
                    } => {
                        if hwnd != 0 {
                            let _ = pos_shared.controller.drag_window_to_cursor(
                                hwnd,
                                live_size,
                                grab_frac_x,
                                grab_offset_y_logical,
                            );
                        }
                    }
                    PositionCommand::DragEnd => {
                        let mut saved_pos = None;
                        if hwnd != 0
                            && let Some(cur) = pos_shared.controller.window_rect(hwnd)
                        {
                            let clamped = pos_shared
                                .controller
                                .position_at_manual_origin(hwnd, live_size, cur.x, cur.y)
                                .unwrap_or(cur);
                            let pos = SavedWindowPos {
                                x: clamped.x,
                                y: clamped.y,
                            };
                            saved_pos = Some(pos);
                            *pos_shared.manual_window_pos.lock() = Some(pos);
                            pos_shared.settings.lock().window_corner = WindowCorner::Free;
                        }
                        pos_shared.is_dragging.store(false, Ordering::Release);
                        if saved_pos.is_some() {
                            let s_now = pos_shared.settings.lock().clone().sanitized();
                            let hc = query_accessibility_settings().high_contrast;
                            if let Some((h, view)) = pos_window.lock().clone() {
                                let s_clone = s_now.clone();
                                let _ = cx.update_window(h, |_, _, cx| {
                                    view.update(cx, |v, cx| {
                                        v.sync_window_geometry(live_size, saved_pos);
                                        v.apply_settings(s_clone, hc, cx);
                                    });
                                });
                            }
                            if let Some((sh, sv)) = pos_settings.lock().clone() {
                                let s_sync = s_now.clone();
                                let _ = cx.update_window(sh, |_, _, cx| {
                                    sv.update(cx, |v, cx| {
                                        v.sync_external_settings(s_sync, cx);
                                    });
                                });
                            }
                            spawn_save_metadata(&pos_shared, cx.background_executor());
                        }
                    }
                    PositionCommand::ApplyCorner(corner) => {
                        if corner != WindowCorner::Free
                            && hwnd != 0
                            && pos_shared.controller.visibility_state(hwnd)
                                != VisibilityState::Hidden
                        {
                            pos_shared.controller.position_on_window_monitor(
                                hwnd,
                                live_size,
                                corner_to_anchor(corner),
                            );
                        }
                    }
                }
            }
        })
        .detach();

        let quit_window = active_window.clone();
        let quit_hotkey = hotkey_for_quit.clone();
        let quit_shared = shared_for_quit.clone();
        let quit_update_ctrl = update_controller.clone();
        cx.on_app_quit(move |cx| {
            quit_update_ctrl.cancel();
            if let Some((_, view)) = quit_window.lock().clone() {
                view.update(cx, |v, _| v.flush_sync_all());
            } else {
                let _ = quit_shared.next_meta_save_gen();
                let meta = quit_shared.snapshot_metadata();
                let mut store = quit_shared.storage.lock();
                let _ = store.save_metadata(&meta);
            }
            if let Some(svc) = quit_hotkey.lock().as_ref() {
                svc.remove_tray_icon();
            }
            if let Some(h) = quit_shared.sync_handle.lock().as_ref() {
                h.shutdown_and_wait(Duration::from_secs(2));
            }
            async {}
        })
        .detach();

        if cli.bench_latency {
            let shared_b = shared.clone();
            let resize_tx_b = resize_tx.clone();
            cx.spawn(async move |cx| {
                run_latency_benchmark(cx, shared_b, resize_tx_b, None, launch_t0, startup_hc).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
            return;
        }

        let shared_main = shared.clone();
        let win_slot = active_window.clone();
        let settings_slot = settings_window.clone();
        let hk_err_main = hk_err_for_run.clone();
        let start_hidden = if driver_mode {
            false
        } else {
            cli.start_hidden || scratchpad_platform::current::launched_as_login_item()
        };

        let shared_set = shared.clone();
        let win_set = active_window.clone();
        let slot_set = settings_window.clone();
        let reg_set = startup_registrar.clone();
        let int_set = integration_controller.clone();
        let upd_ctrl_set = update_controller.clone();
        let upd_tx_set = update_tx.clone();
        let upd_state_set = update_state_slot.clone();
        let upd_offer_set = update_offer_slot.clone();
        let hk_label_set = hotkey_label.clone();
        let hk_err_set = hk_err_for_run.clone();
        cx.spawn(async move |cx| {
            while let Ok(target_sec) = open_settings_rx.recv().await {
                open_or_focus_settings_window(
                    cx,
                    shared_set.clone(),
                    win_set.clone(),
                    slot_set.clone(),
                    reg_set.clone(),
                    int_set.clone(),
                    upd_ctrl_set.clone(),
                    upd_tx_set.clone(),
                    upd_state_set.clone(),
                    upd_offer_set.clone(),
                    hk_label_set.clone(),
                    hk_err_set.clone(),
                    target_sec,
                )
                .await;
            }
        })
        .detach();

        // Update state-machine event pump (off the UI thread for all network/verify work).
        let upd_shared_rx = shared_for_quit.clone();
        let upd_popup_slot = active_window.clone();
        let upd_settings_slot = settings_window.clone();
        let upd_state_rx = update_state_slot.clone();
        let upd_offer_rx = update_offer_slot.clone();
        let upd_ctrl_rx = update_controller.clone();
        let upd_tx_rx = update_tx.clone();
        cx.spawn(async move |cx| {
            while let Ok(msg) = update_rx.recv().await {
                match msg {
                    UpdateUiMessage::Event(evt) => {
                        let next = {
                            let mut st = upd_state_rx.lock();
                            let n = scratchpad_app::update_service::transition_state(&st, evt);
                            *st = n.clone();
                            n
                        };
                        match &next {
                            UpdateState::UpdateAvailable { offer } => {
                                *upd_offer_rx.lock() = Some((**offer).clone());
                            }
                            UpdateState::Idle | UpdateState::UpToDate { .. } => {
                                *upd_offer_rx.lock() = None;
                                *upd_shared_rx.pending_update_handoff.lock() = None;
                            }
                            UpdateState::Error { .. } => {
                                *upd_shared_rx.pending_update_handoff.lock() = None;
                            }
                            _ => {}
                        }
                        if let Some((sh, view)) = upd_settings_slot.lock().clone() {
                            let _ = cx.update_window(sh, |_, _, cx| {
                                view.update(cx, |v, cx| {
                                    v.set_update_state(next, cx);
                                });
                            });
                        }
                    }
                    UpdateUiMessage::PersistCheckMeta(meta_upd) => {
                        let synced_settings = {
                            let mut s = upd_shared_rx.settings.lock();
                            s.last_update_check_unix = Some(meta_upd.checked_at_unix);
                            // Replace ETag unconditionally so a 200 offer response clears stale ETags.
                            s.last_update_etag = meta_upd.etag;
                            if let Some(seq) = meta_upd.manifest_seq {
                                s.last_seen_manifest_seq = Some(
                                    s.last_seen_manifest_seq.map_or(seq, |prev| prev.max(seq)),
                                );
                            }
                            if let Some(ts) = meta_upd.manifest_timestamp {
                                s.last_seen_manifest_timestamp = Some(
                                    s.last_seen_manifest_timestamp
                                        .map_or(ts, |prev| prev.max(ts)),
                                );
                            }
                            s.clone()
                        };
                        if let Some((sh, view)) = upd_settings_slot.lock().clone() {
                            let _ = cx.update_window(sh, |_, _, cx| {
                                view.update(cx, |v, cx| {
                                    v.sync_external_settings(synced_settings, cx);
                                });
                            });
                        }
                        spawn_save_metadata(&upd_shared_rx, cx.background_executor());
                    }
                    UpdateUiMessage::PrepareAndInstall { staged_path, offer } => {
                        let popup_hwnd = upd_shared_rx.raw_hwnd.load(Ordering::Acquire);
                        let popup_visible = popup_hwnd != 0
                            && upd_shared_rx.controller.visibility_state(popup_hwnd)
                                != VisibilityState::Hidden;
                        let settings_section = upd_settings_slot
                            .lock()
                            .as_ref()
                            .and_then(|(sh, sv)| {
                                cx.update_window(*sh, |_, _, cx| {
                                    sv.read(cx).section.slug().to_owned()
                                })
                                .ok()
                            });
                        let mut editor_restore: Option<(String, usize, usize, f32)> = None;
                        let mut flush_err: Option<String> = None;
                        if let Some((ph, pv)) = upd_popup_slot.lock().clone() {
                            let res = cx.update_window(ph, |_, _, cx| {
                                pv.update(cx, |v, _| {
                                    let captured = v.capture_editor_restore();
                                    v.flush_sync_all_checked().map(|()| captured)
                                })
                            });
                            match res {
                                Ok(Ok(captured)) => editor_restore = Some(captured),
                                Ok(Err(e)) => flush_err = Some(e),
                                Err(_) => {}
                            }
                        }
                        if let Some(err) = flush_err {
                            push_update_error(
                                cx,
                                &upd_state_rx,
                                &upd_settings_slot,
                                format!(
                                    "Could not save your notes before updating ({err}). Update cancelled."
                                ),
                            );
                            continue;
                        }
                        let mut meta = upd_shared_rx.snapshot_metadata();
                        let staged_filename = staged_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned);
                        let receipt = UpdateHandoffReceipt {
                            from_version: upd_ctrl_rx.current_version().to_owned(),
                            target_version: offer.version.to_string(),
                            staged_filename,
                            popup_visible,
                            settings_open: settings_section.is_some(),
                            settings_section,
                            active_tab_id: editor_restore.as_ref().map(|r| r.0.clone()),
                            cursor_offset: editor_restore.as_ref().map(|r| r.1),
                            selection_anchor: editor_restore.as_ref().map(|r| r.2),
                            scroll_y: editor_restore.as_ref().map(|r| r.3),
                        };
                        *upd_shared_rx.pending_update_handoff.lock() = Some(receipt.clone());
                        meta.pending_update_handoff = Some(receipt);
                        let persist_res = {
                            let _ = upd_shared_rx.next_meta_save_gen();
                            let mut store = upd_shared_rx.storage.lock();
                            store.save_metadata(&meta)
                        };
                        if let Err(err) = persist_res {
                            *upd_shared_rx.pending_update_handoff.lock() = None;
                            push_update_error(
                                cx,
                                &upd_state_rx,
                                &upd_settings_slot,
                                format!(
                                    "Could not write update handoff receipt ({err}). Update cancelled."
                                ),
                            );
                            continue;
                        }
                        upd_ctrl_rx.start_install(staged_path, *offer, upd_tx_rx.clone());
                    }
                    UpdateUiMessage::RequestQuit => {
                        upd_ctrl_rx.cancel();
                        if let Some((ph, pv)) = upd_popup_slot.lock().clone() {
                            let _ = cx.update_window(ph, |_, _, cx| {
                                pv.update(cx, |v, _| v.flush_sync_all());
                            });
                        }
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();

        // Zero startup/background network traffic unless explicitly opted in.
        if !skip_desktop_integration {
            let auto_armed = LiveUpdateController::should_auto_check(
                &shared_for_quit.settings.lock(),
                scratchpad_app::update_service::now_unix_secs(),
            );
            if auto_armed {
                let upd_shared_auto = shared_for_quit.clone();
                let upd_ctrl_auto = update_controller.clone();
                let upd_tx_auto = update_tx.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(15))
                        .await;
                    let s_now = upd_shared_auto.settings.lock().clone();
                    if LiveUpdateController::should_auto_check(
                        &s_now,
                        scratchpad_app::update_service::now_unix_secs(),
                    ) {
                        upd_ctrl_auto.start_check(&s_now, false, upd_tx_auto);
                    }
                })
                .detach();
            }
        }

        let startup_handoff = restore_handoff.then_some(consumed_handoff).flatten();
        let startup_settings_sec = restore_settings_section;
        let startup_show_popup = !start_hidden || restore_popup_visible;
        cx.spawn(async move |cx| {
            let initial_hk_err = hk_err_main.lock().clone();
            let slot = match open_popup_window(
                cx,
                shared_main.clone(),
                resize_tx.clone(),
                initial_hk_err,
                startup_show_popup,
                Some(startup_hc),
            )
            .await
            {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Failed to open window: {e:#}");
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            if let Some(ref h) = startup_handoff {
                let (ph, pv) = &slot;
                let tab_id = h.active_tab_id.clone();
                let cursor = h.cursor_offset;
                let anchor = h.selection_anchor;
                let scroll = h.scroll_y;
                let _ = cx.update_window(*ph, |_, window, cx| {
                    pv.update(cx, |v, cx| {
                        v.restore_editor_state(
                            tab_id.as_deref(),
                            cursor,
                            anchor,
                            scroll,
                            window,
                            cx,
                        );
                    });
                });
            }
            if startup_show_popup {
                let (ph, pv) = &slot;
                let _ = cx.update_window(*ph, |_, _, cx| {
                    pv.update(cx, |v, cx| v.show_pending_update_notice_if_any(cx));
                });
            }
            let init_hwnd = shared_main.raw_hwnd.load(Ordering::Acquire);
            if init_hwnd != 0 && !driver_mode {
                let pinned = *shared_main.pinned.lock();
                shared_main.controller.set_always_on_top(init_hwnd, pinned);
            }
            *win_slot.lock() = Some(slot);

            if !driver_mode && !startup_show_popup {
                let h = shared_main.raw_hwnd.load(Ordering::Acquire);
                if h != 0 {
                    shared_main.controller.hide_and_restore_focus(h, None);
                    shared_main.controller.trim_working_set();
                    *shared_main.last_dismiss_instant.lock() = Some(Instant::now());
                    let _ = shared_main.idle_wake_tx.try_send(());
                }
            }
            if let Some(sec) = startup_settings_sec {
                open_or_focus_settings_window(
                    cx,
                    shared_main.clone(),
                    win_slot.clone(),
                    settings_slot.clone(),
                    startup_registrar.clone(),
                    integration_controller.clone(),
                    update_controller.clone(),
                    update_tx.clone(),
                    update_state_slot.clone(),
                    update_offer_slot.clone(),
                    hotkey_label.clone(),
                    hk_err_main.clone(),
                    Some(sec),
                )
                .await;
            }

            if let Some(sync_service) = sync_service {
                let sync_rx = sync_service.event_receiver();
                let win_sync = win_slot.clone();
                let set_sync = settings_slot.clone();
                let shared_sync = shared_main.clone();
                cx.spawn(async move |cx| {
                    // Keep SyncService owned by this long-lived task so Drop doesn't shut it down after app.run init.
                    let _sync_service = sync_service;
                    while let Ok(ev) = sync_rx.recv().await {
                        let hc = query_accessibility_settings().high_contrast;
                        let is_themes_reloaded =
                            matches!(ev, scratchpad_storage::sync::SyncEvent::ThemesReloaded);
                        let should_refresh_settings = matches!(
                            ev,
                            scratchpad_storage::sync::SyncEvent::SettingsReloaded(_)
                                | scratchpad_storage::sync::SyncEvent::ThemesReloaded
                                | scratchpad_storage::sync::SyncEvent::TabsReconciled { .. }
                                | scratchpad_storage::sync::SyncEvent::ConflictCreated { .. }
                                | scratchpad_storage::sync::SyncEvent::StatusChanged(_)
                        );
                        let mut applied_to_popup = false;
                        if let Some((h, view)) = win_sync.lock().clone() {
                            let ev_for_win = ev.clone();
                            applied_to_popup = cx
                                .update_window(h, |_, window, cx| {
                                    view.update(cx, |v, cx| {
                                        v.apply_sync_event_in_window(ev_for_win, hc, window, cx);
                                    });
                                    window.refresh();
                                })
                                .is_ok();
                        }
                        if !applied_to_popup {
                            // Keep shared state warm even while running headless or during deep-idle teardown.
                            match ev {
                                scratchpad_storage::sync::SyncEvent::SettingsReloaded(portable) => {
                                    let mut s = shared_sync.settings.lock();
                                    s.font_family = scratchpad_storage::resolve_portable_font(
                                        &portable.font_family,
                                    );
                                    s.font_size = portable.font_size;
                                    s.font_weight = portable.font_weight;
                                    s.content_max_width = portable.content_max_width;
                                    s.theme_id = portable.theme_id;
                                    *s = s.clone().sanitized();
                                }
                                scratchpad_storage::sync::SyncEvent::TabsReconciled {
                                    active_tab_id,
                                    ..
                                } => {
                                    *shared_sync.active_tab_id.lock() = active_tab_id;
                                }
                                _ => {}
                            }
                        }
                        if should_refresh_settings
                            && let Some((sh, sview)) = set_sync.lock().clone()
                        {
                            let latest_settings = shared_sync.settings.lock().clone().sanitized();
                            let _ = cx.update_window(sh, |_, window, cx| {
                                sview.update(cx, |v, cx| {
                                    v.sync_external_settings_in_window(latest_settings, window, cx);
                                    if is_themes_reloaded {
                                        v.apply_themes_reloaded(cx);
                                    }
                                    v.refresh_sync_snapshot(cx);
                                });
                                window.refresh();
                            });
                        }
                    }
                })
                .detach();
            }

            // Event-driven Tier-2 Deep Idle monitor (0 timer wakeups while visible or headless).
            if driver_mode {
                return;
            }
            let shared_idle = shared_main.clone();
            let win_idle = win_slot.clone();
            let set_idle = settings_slot.clone();
            cx.spawn(async move |cx| {
                loop {
                    let dismissed_at = *shared_idle.last_dismiss_instant.lock();
                    let should_arm = dismissed_at.is_some()
                        && win_idle.lock().is_some()
                        && set_idle.lock().is_none()
                        && !shared_idle.settings_open.load(Ordering::Acquire);
                    if !should_arm {
                        if idle_wake_rx.recv().await.is_err() {
                            break;
                        }
                        continue;
                    }
                    let since = dismissed_at.unwrap();
                    let threshold = if shared_idle.controller.is_on_battery() {
                        IDLE_HEADLESS_BATTERY
                    } else {
                        IDLE_HEADLESS_AC
                    };
                    let remaining = threshold.saturating_sub(since.elapsed());
                    if !remaining.is_zero() {
                        cx.background_executor().timer(remaining).await;
                        continue;
                    }
                    if shared_idle.settings_open.load(Ordering::Acquire)
                        || set_idle.lock().is_some()
                    {
                        continue;
                    }
                    // Flush before removing the handle so concurrent on_app_quit cannot skip flush_sync_all().
                    let existing_slot = win_idle.lock().clone();
                    if let Some((h, view)) = existing_slot {
                        let _ = cx.update_window(h, |_, window, cx| {
                            view.update(cx, |v, _| v.flush_sync_all());
                            window.remove_window();
                        });
                        *win_idle.lock() = None;
                        shared_idle.raw_hwnd.store(0, Ordering::Release);
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                        if win_idle.lock().is_none()
                            && set_idle.lock().is_none()
                            && !shared_idle.settings_open.load(Ordering::Acquire)
                        {
                            #[cfg(not(target_os = "macos"))]
                            {
                                let _ = cx
                                    .update(|cx| cx.request_windowing(WindowingRequest::Headless))
                                    .await;
                            }
                            shared_idle.controller.trim_working_set();
                            *shared_idle.last_dismiss_instant.lock() = None;
                        }
                    }
                }
            })
            .detach();

            if let Some(rx) = hotkey_rx {
                while let Ok(evt) = rx.recv().await {
                    let (is_toggle, prev_fg) = match evt {
                        HotkeyEvent::Toggle {
                            prev_foreground, ..
                        } => (true, prev_foreground),
                        HotkeyEvent::SummonFromSecondInstance {
                            prev_foreground, ..
                        } => (false, prev_foreground),
                        HotkeyEvent::OpenSettings => {
                            open_or_focus_settings_window(
                                cx,
                                shared_main.clone(),
                                win_slot.clone(),
                                settings_slot.clone(),
                                startup_registrar.clone(),
                                integration_controller.clone(),
                                update_controller.clone(),
                                update_tx.clone(),
                                update_state_slot.clone(),
                                update_offer_slot.clone(),
                                hotkey_label.clone(),
                                hk_err_main.clone(),
                                None,
                            )
                            .await;
                            continue;
                        }
                        HotkeyEvent::OpenPermissions => {
                            #[cfg(target_os = "macos")]
                            let sec = Some(SettingsSection::Permissions);
                            #[cfg(not(target_os = "macos"))]
                            let sec = Some(SettingsSection::ShortcutsPrivacy);
                            open_or_focus_settings_window(
                                cx,
                                shared_main.clone(),
                                win_slot.clone(),
                                settings_slot.clone(),
                                startup_registrar.clone(),
                                integration_controller.clone(),
                                update_controller.clone(),
                                update_tx.clone(),
                                update_state_slot.clone(),
                                update_offer_slot.clone(),
                                hotkey_label.clone(),
                                hk_err_main.clone(),
                                sec,
                            )
                            .await;
                            continue;
                        }
                        HotkeyEvent::QuitApp => {
                            cx.update(|cx| cx.quit());
                            break;
                        }
                    };

                    let has_window = win_slot.lock().is_some();
                    if !has_window {
                        ensure_windowed(cx).await;
                        let current_hk_err = hk_err_main.lock().clone();
                        if let Ok(new_slot) = open_popup_window(
                            cx,
                            shared_main.clone(),
                            resize_tx.clone(),
                            current_hk_err,
                            true,
                            None,
                        )
                        .await
                        {
                            let hwnd = shared_main.raw_hwnd.load(Ordering::Acquire);
                            if prev_fg != 0 && prev_fg != hwnd {
                                shared_main
                                    .prev_foreground
                                    .store(prev_fg, Ordering::Release);
                            }
                            if hwnd != 0 {
                                shared_main.controller.show_and_focus(hwnd);
                            }
                            if let Some((h, view)) = Some(&new_slot) {
                                let _ = cx.update_window(*h, |_, _, cx| {
                                    view.update(cx, |v, cx| v.show_pending_update_notice_if_any(cx));
                                });
                            }
                            *shared_main.last_dismiss_instant.lock() = None;
                            *win_slot.lock() = Some(new_slot);
                        }
                        continue;
                    }

                    let hwnd = shared_main.raw_hwnd.load(Ordering::Acquire);
                    if hwnd == 0 {
                        continue;
                    }
                    let vis = shared_main.controller.visibility_state(hwnd);
                    let is_fg = scratchpad_platform::current::is_window_foreground(hwnd, prev_fg);
                    match vis {
                        VisibilityState::VisibleOnCurrentDesktop if is_toggle && is_fg => {
                            if let Some((h, view)) = win_slot.lock().clone() {
                                let _ = cx.update_window(h, |_, _, cx| {
                                    view.update(cx, |v, cx| {
                                        v.flush_sync_all();
                                        cx.notify();
                                    });
                                });
                            }
                            let saved = shared_main.prev_foreground.swap(0, Ordering::AcqRel);
                            shared_main
                                .controller
                                .hide_and_restore_focus(hwnd, (saved != 0).then_some(saved));
                            shared_main.controller.trim_working_set();
                            *shared_main.last_dismiss_instant.lock() = Some(Instant::now());
                            let _ = shared_main.idle_wake_tx.try_send(());
                        }
                        VisibilityState::Hidden
                        | VisibilityState::VisibleOnOtherDesktop
                        | VisibilityState::VisibleOnCurrentDesktop => {
                            if prev_fg != 0 && prev_fg != hwnd {
                                shared_main
                                    .prev_foreground
                                    .store(prev_fg, Ordering::Release);
                            }
                            *shared_main.last_dismiss_instant.lock() = None;
                            let hc = query_accessibility_settings().high_contrast;
                            let corner = shared_main.settings.lock().window_corner.normalized();
                            let manual_pos = *shared_main.manual_window_pos.lock();
                            let live_size = *shared_main.window_size.lock();
                            position_popup(
                                shared_main.controller.as_ref(),
                                hwnd,
                                live_size,
                                corner,
                                manual_pos,
                            );
                            let pinned = *shared_main.pinned.lock();
                            shared_main.controller.set_always_on_top(hwnd, pinned);
                            *shared_main.suppress_blur_until.lock() =
                                Some(Instant::now() + Duration::from_millis(350));
                            shared_main.controller.show_and_focus(hwnd);
                            if let Some(handle) = shared_main.sync_handle.lock().as_ref() {
                                handle.reconcile_on_focus();
                            }
                            if let Some((h, view)) = win_slot.lock().clone() {
                                let s_now = shared_main.settings.lock().clone();
                                let _ = cx.update_window(h, |_, window, cx| {
                                    view.update(cx, |v, cx| {
                                        v.apply_settings(s_now, hc, cx);
                                        v.show_pending_update_notice_if_any(cx);
                                        window.focus(&v.focus_handle, cx);
                                        cx.notify();
                                    });
                                    window.refresh();
                                });
                            }
                        }
                    }
                }
            }
        })
        .detach();
    });
}

async fn run_latency_benchmark(
    cx: &mut AsyncApp,
    shared: Arc<SharedAppState>,
    resize_tx: async_channel::Sender<ResizeCommitEvent>,
    hotkey_error: Option<String>,
    launch_t0: i64,
    startup_hc: bool,
) {
    let (handle, view) = open_popup_window(
        cx,
        shared.clone(),
        resize_tx,
        hotkey_error,
        true,
        Some(startup_hc),
    )
    .await
    .expect("bench open_popup_window");

    while shared.render_count.load(Ordering::SeqCst) == 0 {
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
    let first_render_t = shared.last_render_qpc.load(Ordering::SeqCst);
    // Guard against accidentally compiling without a real OS text system (NoopTextSystem).
    let font_count = cx.update(|cx| cx.text_system().all_font_names().len());
    assert!(
        font_count > 0,
        "GPUI text system reported 0 fonts — ensure font-kit feature is enabled on macOS"
    );
    let cold_ms = qpc_elapsed_ms(launch_t0, first_render_t);
    let hwnd = shared.raw_hwnd.load(Ordering::Acquire);
    let live_size = *shared.window_size.lock();

    let mut warm_samples = Vec::with_capacity(20);
    for _ in 0..20 {
        shared.controller.hide_and_restore_focus(hwnd, None);
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        let before = shared.render_count.load(Ordering::SeqCst);
        let t0 = qpc_now();
        shared
            .controller
            .position_on_cursor_monitor(hwnd, live_size, WindowAnchor::BottomLeft);
        shared.controller.show_and_focus(hwnd);
        let _ = cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                window.focus(&v.focus_handle, cx);
                cx.notify();
            });
            window.refresh();
        });
        while shared.render_count.load(Ordering::SeqCst) == before {
            cx.background_executor()
                .timer(Duration::from_micros(500))
                .await;
        }
        let t1 = shared.last_render_qpc.load(Ordering::SeqCst);
        warm_samples.push(qpc_elapsed_ms(t0, t1));
    }
    warm_samples.sort_by(|a, b| a.total_cmp(b));
    let p50 = warm_samples[warm_samples.len() / 2];
    let p99 = warm_samples[(warm_samples.len() * 99) / 100];

    shared.controller.hide_and_restore_focus(hwnd, None);
    shared.controller.trim_working_set();
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let warm_mem = process_memory_snapshot();

    let _ = cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, _| v.flush_sync_all());
        window.remove_window();
    });
    cx.background_executor()
        .timer(Duration::from_millis(50))
        .await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = cx
            .update(|cx| cx.request_windowing(WindowingRequest::Headless))
            .await;
    }
    shared.controller.trim_working_set();
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let headless_mem = process_memory_snapshot();
    let cpu0 = process_cpu_ms();
    cx.background_executor().timer(Duration::from_secs(2)).await;
    let cpu_headless_2s = process_cpu_ms() - cpu0;

    println!("APP=scratchpad_gpui_kit_1.0.0");
    println!("COLD_LAUNCH_MS={cold_ms:.2}");
    println!("WARM_TOGGLE_P50_MS={p50:.2}");
    println!("WARM_TOGGLE_P99_MS={p99:.2}");
    println!(
        "WARM_HIDDEN_WORKING_SET_MB={:.2}",
        warm_mem.working_set_bytes as f64 / (1024.0 * 1024.0)
    );
    println!(
        "HEADLESS_WORKING_SET_MB={:.2}",
        headless_mem.working_set_bytes as f64 / (1024.0 * 1024.0)
    );
    println!("HEADLESS_IDLE_2S_CPU_MS={cpu_headless_2s:.2}");
}
