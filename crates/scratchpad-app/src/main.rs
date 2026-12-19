mod editor_element;
mod settings_view;
mod theme;
mod view;

use crate::settings_view::{SettingsView, bind_settings_keys};
use crate::theme::Theme;
use crate::view::{PositionCommand, ScratchpadView, SharedAppState, bind_scratchpad_keys};
use gpui::{
    App, AppContext, Bounds, GraphicalEnvironment, QuitMode, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, WindowingRequest, px, size,
};
use gpui_platform::application;
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use scratchpad_platform::windows_adapter::{
    HotkeyService, SingleInstanceGuard, SingleInstanceOutcome, Win32WindowController,
    WindowsStartupRegistrar, init_process_windows, process_cpu_ms, process_memory_snapshot,
    qpc_elapsed_ms, qpc_now, query_accessibility_settings,
};
use scratchpad_platform::{
    HotkeyEvent, HotkeySpec, LogicalSize, StartupRegistrar, VisibilityState, WindowAnchor,
    WindowController,
};
use scratchpad_storage::{
    AppMetadata, SavedWindowPos, StorageBackend, WindowCorner, WorkspaceStorage,
    default_storage_dir,
};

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
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_WIDTH: f32 = 580.0;
const DEFAULT_HEIGHT: f32 = 440.0;
const SETTINGS_WIDTH: f32 = 740.0;
const SETTINGS_HEIGHT: f32 = 520.0;
const IDLE_HEADLESS_AC: Duration = Duration::from_secs(300);
const IDLE_HEADLESS_BATTERY: Duration = Duration::from_secs(45);

struct CliOptions {
    data_dir: Option<PathBuf>,
    bench_latency: bool,
    start_hidden: bool,
}

fn parse_cli() -> CliOptions {
    let mut opts = CliOptions {
        data_dir: None,
        bench_latency: false,
        start_hidden: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bench-latency" => opts.bench_latency = true,
            "--start-hidden" => opts.start_hidden = true,
            "--data-dir" => {
                if let Some(p) = args.next() {
                    opts.data_dir = Some(PathBuf::from(p));
                }
            }
            _ => {}
        }
    }
    opts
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

async fn ensure_windowed(cx: &mut gpui::AsyncApp) {
    if cx.update(|cx| cx.graphical_environment()).is_none() {
        let _ = cx
            .update(|cx| {
                cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect()))
            })
            .await;
    }
}

async fn open_popup_window(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    hotkey_hint: String,
    show_initially: bool,
    high_contrast_override: Option<bool>,
) -> anyhow::Result<WindowHandle<ScratchpadView>> {
    let high_contrast =
        high_contrast_override.unwrap_or_else(|| query_accessibility_settings().high_contrast);
    let theme = Theme::effective(shared.settings.lock().theme_id, high_contrast);
    let bounds = cx.update(|cx| {
        Bounds::centered(None, size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)), cx)
    });
    let shared_for_view = shared.clone();
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                focus: show_initially,
                show: show_initially,
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| {
                    ScratchpadView::new(shared_for_view, theme, high_contrast, hotkey_hint, cx)
                });
                let focus_handle = view.read(cx).focus_handle.clone();
                if show_initially {
                    window.focus(&focus_handle, cx);
                }
                view
            },
        )
        .await?;

    let (hwnd, pinned) = handle.update(cx, |view, window, cx| {
        let wh = HasWindowHandle::window_handle(window).expect("win32 window handle");
        let hwnd = match wh.as_raw() {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => 0,
        };
        if hwnd != 0 {
            shared.raw_hwnd.store(hwnd, Ordering::Release);
        }
        // Auto-hide when losing focus while unpinned (skip while Settings is open/opening).
        let shared_blur = shared.clone();
        cx.observe_window_activation(window, move |view, window, cx| {
            if !window.is_window_active()
                && !view.pinned
                && !shared_blur.settings_open.load(Ordering::Acquire)
                && !shared_blur.is_dragging.load(Ordering::Acquire)
            {
                let h = shared_blur.raw_hwnd.load(Ordering::Acquire);
                if h != 0 {
                    let slot = view.workspace.active_slot_index();
                    let md = view.workspace.active().to_markdown();
                    let storage = shared_blur.storage.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let mut g = storage.lock();
                            let _ = g.commit_slot(slot, &md);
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
        (hwnd, view.pinned)
    })?;

    // Run Win32 positioning outside handle.update() so synchronous WM_SIZE/WM_DPICHANGED
    // callbacks don't hit a re-entrant App/Window borrow error and drop bounds_changed().
    if hwnd != 0 {
        shared.controller.configure_popup_chrome(hwnd, false);
        let corner = shared.settings.lock().window_corner.normalized();
        let manual_pos = *shared.manual_window_pos.lock();
        position_popup(
            shared.controller.as_ref(),
            hwnd,
            LogicalSize {
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
            },
            corner,
            manual_pos,
        );
        shared.controller.set_always_on_top(hwnd, pinned);
        let _ = handle.update(cx, |_, window, cx| {
            window.refresh();
            cx.notify();
        });
    }

    Ok(handle)
}

#[allow(clippy::too_many_arguments)]
async fn open_or_focus_settings_window(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    popup_slot: Arc<Mutex<Option<WindowHandle<ScratchpadView>>>>,
    settings_slot: Arc<Mutex<Option<WindowHandle<SettingsView>>>>,
    startup_registrar: Arc<dyn StartupRegistrar>,
    hotkey_service: Option<Arc<HotkeyService>>,
    hotkey_label: String,
) {
    // Re-query OS accessibility and live tray status on every open/focus.
    let a11y = query_accessibility_settings();
    let tray_active = hotkey_service
        .as_ref()
        .is_some_and(|s| s.tray_stats().icon_registered);

    // Singleton check: focus existing Settings window instead of opening a duplicate.
    let existing = *settings_slot.lock();
    if let Some(handle) = existing {
        let alive = handle
            .update(cx, |view, window, cx| {
                view.os_high_contrast = a11y.high_contrast;
                view.reduced_motion = a11y.reduced_motion;
                view.tray_active = tray_active;
                window.activate_window();
                window.focus(&view.focus_handle, cx);
                cx.notify();
            })
            .is_ok();
        if alive {
            return;
        }
        *settings_slot.lock() = None;
        shared.settings_open.store(false, Ordering::Release);
    }

    // Mark open BEFORE awaiting open_window so popup blur auto-hide never races startup.
    shared.settings_open.store(true, Ordering::Release);
    *shared.last_dismiss_instant.lock() = None;
    ensure_windowed(cx).await;

    let initial_settings = shared.settings.lock().clone().sanitized();
    let shared_apply = shared.clone();
    let popup_apply = popup_slot.clone();
    let on_apply = Arc::new(move |new_settings: scratchpad_storage::AppSettings, cx: &mut App| {
        let clean = new_settings.sanitized();
        let hc = query_accessibility_settings().high_contrast;
        let prev_corner = shared_apply.settings.lock().window_corner.normalized();
        *shared_apply.settings.lock() = clean.clone();

        let should_snap_corner = clean.window_corner != WindowCorner::Free
            && (clean.window_corner != prev_corner
                || shared_apply.manual_window_pos.lock().is_some());
        if should_snap_corner {
            *shared_apply.manual_window_pos.lock() = None;
        }

        // Live 1-frame update to active main ScratchpadView.
        if let Some(popup_handle) = *popup_apply.lock() {
            let s_clone = clean.clone();
            let _ = popup_handle.update(cx, |view, window, cx| {
                view.apply_settings(s_clone, hc, cx);
                window.refresh();
            });
        }

        // Dispatch Win32 SetWindowPos outside any handle.update() borrow.
        if should_snap_corner {
            *shared_apply.pending_pos_cmd.lock() =
                Some(PositionCommand::ApplyCorner(clean.window_corner));
            let _ = shared_apply.pos_wake_tx.try_send(());
        }

        // Persist authoritative shared metadata atomically on background thread.
        let storage = shared_apply.storage.clone();
        let meta = AppMetadata {
            active_slot: shared_apply.active_slot.load(Ordering::Acquire),
            pinned: *shared_apply.pinned.lock(),
            window_width: DEFAULT_WIDTH,
            window_height: DEFAULT_HEIGHT,
            manual_window_pos: *shared_apply.manual_window_pos.lock(),
            settings: clean,
        };
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.save_metadata(&meta);
            })
            .detach();
    });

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

    let bounds = cx.update(|cx| {
        Bounds::centered(None, size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)), cx)
    });

    let Ok(handle) = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Scratchpad Settings".into()),
                    ..Default::default()
                }),
                kind: WindowKind::Normal,
                is_resizable: false,
                is_minimizable: true,
                focus: true,
                show: true,
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| {
                    SettingsView::new(
                        initial_settings,
                        a11y.high_contrast,
                        a11y.reduced_motion,
                        tray_active,
                        hotkey_label,
                        startup_registrar,
                        on_apply,
                        on_close_for_view,
                        cx,
                    )
                });
                let focus_handle = view.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                view
            },
        )
        .await
    else {
        shared.settings_open.store(false, Ordering::Release);
        return;
    };

    let _ = handle.update(cx, |_, window, cx| {
        let close_cb = on_close.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            close_cb();
            true
        });
    });

    *settings_slot.lock() = Some(handle);
}

fn main() {
    // 1. Per-Monitor V2 DPI + SEM_NOGPFAULTERRORBOX MUST run before GPUI/COM/DirectWrite init.
    init_process_windows();
    install_privacy_panic_hook();
    let launch_qpc = qpc_now();
    let cli = parse_cli();

    // 2. Single-instance Local\ mutex (skipped in --bench-latency so verification runs alongside any instance).
    let _single_instance = if cli.bench_latency {
        None
    } else {
        match SingleInstanceGuard::acquire_or_notify() {
            Ok(SingleInstanceOutcome::Primary(guard)) => Some(guard),
            Ok(SingleInstanceOutcome::AlreadyRunningNotified) => return,
            Err(err) => {
                eprintln!("Single-instance check failed: {err}");
                return;
            }
        }
    };

    // 3. Open crash-safe multi-slot storage in parallel with GPUI/D3D11/DirectWrite startup
    // so disk I/O overlaps the ~135 ms graphics init instead of adding to cold launch.
    let storage_dir = cli.data_dir.unwrap_or_else(default_storage_dir);
    let storage_dir_bg = storage_dir.clone();
    let storage_thread = std::thread::Builder::new()
        .name("ScratchpadStorageInit".to_owned())
        .spawn(move || WorkspaceStorage::open(&storage_dir_bg))
        .expect("spawn storage init thread");

    // 4. Start dedicated Win32 hidden host thread (hotkey + Shell_NotifyIconW v4 tray icon).
    let hotkey_spec = HotkeySpec::default();
    let (hotkey_service, hotkey_notice) = if cli.bench_latency {
        (None, hotkey_spec.display_label())
    } else {
        match HotkeyService::start(hotkey_spec) {
            Ok(svc) => (Some(Arc::new(svc)), hotkey_spec.display_label()),
            Err(err) => {
                eprintln!("Global hotkey registration warning: {err}");
                (None, format!("Hotkey conflict: {err}"))
            }
        }
    };
    let hotkey_rx = hotkey_service.as_ref().map(|s| s.receiver());

    let startup_registrar: Arc<dyn StartupRegistrar> = Arc::new(WindowsStartupRegistrar::default());
    let (open_settings_tx, open_settings_rx) = async_channel::bounded::<()>(4);
    let (idle_wake_tx, idle_wake_rx) = async_channel::bounded::<()>(4);
    let (pos_wake_tx, pos_wake_rx) = async_channel::bounded::<()>(1);

    let hotkey_for_quit = hotkey_service.clone();
    let hotkey_for_settings = hotkey_service.clone();
    let hotkey_for_tray = hotkey_service.clone();
    let startup_a11y = query_accessibility_settings();
    let startup_hc = startup_a11y.high_contrast;
    let app = application().with_quit_mode(QuitMode::Explicit);

    // Join storage AFTER application() finishes D3D11/DirectWrite init so disk I/O is completely hidden.
    let storage: Box<dyn StorageBackend> = match storage_thread.join() {
        Ok(Ok(ws)) => Box::new(ws),
        Ok(Err(err)) => {
            eprintln!("Failed to open storage at {}: {err}", storage_dir.display());
            return;
        }
        Err(_) => {
            eprintln!("Storage init thread panicked");
            return;
        }
    };
    let initial_meta = storage.load_metadata().sanitized();

    let shared = Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: Arc::new(Win32WindowController),
        raw_hwnd: AtomicIsize::new(0),
        prev_foreground: AtomicIsize::new(0),
        active_slot: AtomicUsize::new(initial_meta.active_slot),
        pinned: Mutex::new(initial_meta.pinned),
        manual_window_pos: Mutex::new(initial_meta.manual_window_pos),
        settings: Mutex::new(initial_meta.settings),
        settings_open: AtomicBool::new(false),
        is_dragging: AtomicBool::new(false),
        pending_pos_cmd: Mutex::new(None),
        pos_wake_tx,
        open_settings_tx,
        idle_wake_tx,
        last_dismiss_instant: Mutex::new(None),
        render_count: AtomicUsize::new(0),
        last_render_qpc: AtomicI64::new(0),
    });
    let shared_for_quit = shared.clone();

    app.run(move |cx: &mut App| {
            bind_scratchpad_keys(cx);
            // Defer settings keybindings until after startup frame when benching or running normally.
            bind_settings_keys(cx);

            let active_window: Arc<Mutex<Option<WindowHandle<ScratchpadView>>>> =
                Arc::new(Mutex::new(None));
            let settings_window: Arc<Mutex<Option<WindowHandle<SettingsView>>>> =
                Arc::new(Mutex::new(None));

            // Execute all Win32 drag & corner-snap SetWindowPos calls outside handle.update()
            // so synchronous WM_SIZE/WM_MOVE/WM_DPICHANGED callbacks never re-entrantly borrow GPUI.
            let pos_shared = shared_for_quit.clone();
            let pos_window = active_window.clone();
            cx.spawn(async move |cx| {
                let logical_size = LogicalSize {
                    width: DEFAULT_WIDTH,
                    height: DEFAULT_HEIGHT,
                };
                while pos_wake_rx.recv().await.is_ok() {
                    let Some(cmd) = pos_shared.pending_pos_cmd.lock().take() else {
                        continue;
                    };
                    let hwnd = pos_shared.raw_hwnd.load(Ordering::Acquire);
                    match cmd {
                        PositionCommand::DragMove {
                            grab_frac_x,
                            grab_offset_y,
                        } => {
                            if hwnd != 0 {
                                let _ = pos_shared.controller.drag_window_to_cursor(
                                    hwnd,
                                    logical_size,
                                    grab_frac_x,
                                    grab_offset_y,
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
                                    .position_at_manual_origin(hwnd, logical_size, cur.x, cur.y)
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
                                if let Some(h) = pos_window.lock().as_ref() {
                                    let s_clone = s_now.clone();
                                    let _ = h.update(cx, |view, _, cx| {
                                        view.apply_settings(s_clone, hc, cx);
                                    });
                                }
                                let storage = pos_shared.storage.clone();
                                let meta = AppMetadata {
                                    active_slot: pos_shared.active_slot.load(Ordering::Acquire),
                                    pinned: *pos_shared.pinned.lock(),
                                    window_width: DEFAULT_WIDTH,
                                    window_height: DEFAULT_HEIGHT,
                                    manual_window_pos: saved_pos,
                                    settings: s_now,
                                };
                                cx.background_executor()
                                    .spawn(async move {
                                        let mut guard = storage.lock();
                                        let _ = guard.save_metadata(&meta);
                                    })
                                    .detach();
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
                                    logical_size,
                                    corner_to_anchor(corner),
                                );
                            }
                        }
                    }
                }
            })
            .detach();

            // Wire WM_ENDSESSION / clean quit urgent flush + guaranteed tray NIM_DELETE/DestroyIcon
            // (GPUI's handle_end_session calls std::process::exit(0) after on_app_quit completes).
            let quit_window = active_window.clone();
            let quit_hotkey = hotkey_for_quit.clone();
            let quit_shared = shared_for_quit.clone();
            cx.on_app_quit(move |cx| {
                if let Some(handle) = quit_window.lock().as_ref() {
                    let _ = handle.update(cx, |view, _, _| {
                        view.flush_sync_all();
                    });
                } else {
                    let meta = AppMetadata {
                        active_slot: quit_shared.active_slot.load(Ordering::Acquire),
                        pinned: *quit_shared.pinned.lock(),
                        window_width: DEFAULT_WIDTH,
                        window_height: DEFAULT_HEIGHT,
                        manual_window_pos: *quit_shared.manual_window_pos.lock(),
                        settings: quit_shared.settings.lock().clone().sanitized(),
                    };
                    let mut store = quit_shared.storage.lock();
                    let _ = store.save_metadata(&meta);
                }
                if let Some(svc) = quit_hotkey.as_ref() {
                    svc.remove_tray_icon();
                }
                async {}
            })
            .detach();

            if cli.bench_latency {
                let shared_b = shared.clone();
                let hint = hotkey_notice.clone();
                cx.spawn(async move |cx| {
                    run_latency_benchmark(cx, shared_b, hint, launch_qpc, startup_hc).await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
                return;
            }

            let shared_main = shared.clone();
            let win_slot = active_window.clone();
            let settings_slot = settings_window.clone();
            let hint_main = hotkey_notice.clone();
            let start_hidden = cli.start_hidden;

            // Settings open consumer (Ctrl+, from ScratchpadView)
            let shared_set = shared.clone();
            let win_set = active_window.clone();
            let slot_set = settings_window.clone();
            let reg_set = startup_registrar.clone();
            let hk_set = hotkey_for_settings.clone();
            let hint_set = hotkey_notice.clone();
            cx.spawn(async move |cx| {
                while open_settings_rx.recv().await.is_ok() {
                    open_or_focus_settings_window(
                        cx,
                        shared_set.clone(),
                        win_set.clone(),
                        slot_set.clone(),
                        reg_set.clone(),
                        hk_set.clone(),
                        hint_set.clone(),
                    )
                    .await;
                }
            })
            .detach();

            cx.spawn(async move |cx| {
                let handle = match open_popup_window(
                    cx,
                    shared_main.clone(),
                    hint_main.clone(),
                    !start_hidden,
                    Some(startup_hc),
                )
                .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("Failed to open window: {e:#}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };
                *win_slot.lock() = Some(handle);

                if start_hidden {
                    let h = shared_main.raw_hwnd.load(Ordering::Acquire);
                    if h != 0 {
                        shared_main.controller.hide_and_restore_focus(h, None);
                        shared_main.controller.trim_working_set();
                        *shared_main.last_dismiss_instant.lock() = Some(Instant::now());
                        let _ = shared_main.idle_wake_tx.try_send(());
                    }
                }

                // Event-driven Tier-2 Deep Idle monitor: blocks on channel with ZERO timer wakeups
                // while visible or already in Headless mode.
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
                        let maybe_handle = win_idle.lock().take();
                        if let Some(h) = maybe_handle {
                            let _ = h.update(cx, |view, window, _| {
                                view.flush_sync_all();
                                window.remove_window();
                            });
                            shared_idle.raw_hwnd.store(0, Ordering::Release);
                            cx.background_executor()
                                .timer(Duration::from_millis(50))
                                .await;
                            // Guard against wake race during the 50 ms settle gap.
                            if win_idle.lock().is_none()
                                && set_idle.lock().is_none()
                                && !shared_idle.settings_open.load(Ordering::Acquire)
                            {
                                let _ = cx
                                    .update(|cx| cx.request_windowing(WindowingRequest::Headless))
                                    .await;
                                shared_idle.controller.trim_working_set();
                                *shared_idle.last_dismiss_instant.lock() = None;
                            }
                        }
                    }
                })
                .detach();

                // Hotkey + tray event consumer loop (blocking async wait — 0 CPU wakeups while idle).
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
                                    hotkey_for_tray.clone(),
                                    hint_main.clone(),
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
                            // Wake from Tier-2 Headless back to Windowed using latest settings/theme/a11y.
                            ensure_windowed(cx).await;
                            if let Ok(new_h) = open_popup_window(
                                cx,
                                shared_main.clone(),
                                hint_main.clone(),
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
                                *shared_main.last_dismiss_instant.lock() = None;
                                *win_slot.lock() = Some(new_h);
                            }
                            continue;
                        }

                        let hwnd = shared_main.raw_hwnd.load(Ordering::Acquire);
                        if hwnd == 0 {
                            continue;
                        }
                        let vis = shared_main.controller.visibility_state(hwnd);
                        let is_fg = prev_fg == hwnd;
                        match vis {
                            VisibilityState::VisibleOnCurrentDesktop if is_toggle && is_fg => {
                                if let Some(h) = win_slot.lock().as_ref() {
                                    let _ = h.update(cx, |view, _, cx| {
                                        view.flush_sync_all();
                                        cx.notify();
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
                                position_popup(
                                    shared_main.controller.as_ref(),
                                    hwnd,
                                    LogicalSize {
                                        width: DEFAULT_WIDTH,
                                        height: DEFAULT_HEIGHT,
                                    },
                                    corner,
                                    manual_pos,
                                );
                                let pinned = *shared_main.pinned.lock();
                                shared_main.controller.set_always_on_top(hwnd, pinned);
                                shared_main.controller.show_and_focus(hwnd);
                                if let Some(h) = win_slot.lock().as_ref() {
                                    let s_now = shared_main.settings.lock().clone();
                                    let _ = h.update(cx, |view, window, cx| {
                                        view.apply_settings(s_now, hc, cx);
                                        window.focus(&view.focus_handle, cx);
                                        window.refresh();
                                        cx.notify();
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

/// Automated end-to-end verification harness on the real Scratchpad binary:
/// measures cold start, 20 warm hotkey-to-rendered-frame toggles, hidden working set, and headless idle CPU.
async fn run_latency_benchmark(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    hint: String,
    launch_qpc: i64,
    startup_hc: bool,
) {
    let handle = open_popup_window(cx, shared.clone(), hint, true, Some(startup_hc))
        .await
        .expect("bench open_popup_window");

    while shared.render_count.load(Ordering::SeqCst) == 0 {
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
    let first_render_qpc = shared.last_render_qpc.load(Ordering::SeqCst);
    let cold_ms = qpc_elapsed_ms(launch_qpc, first_render_qpc);
    let hwnd = shared.raw_hwnd.load(Ordering::Acquire);

    let mut warm_samples = Vec::with_capacity(20);
    for _ in 0..20 {
        shared.controller.hide_and_restore_focus(hwnd, None);
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        let before = shared.render_count.load(Ordering::SeqCst);
        let t0 = qpc_now();
        shared.controller.position_on_cursor_monitor(
            hwnd,
            LogicalSize {
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
            },
            WindowAnchor::BottomLeft,
        );
        shared.controller.show_and_focus(hwnd);
        let _ = handle.update(cx, |view, window, cx| {
            window.focus(&view.focus_handle, cx);
            window.refresh();
            cx.notify();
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

    // Measure Tier-1 warm hidden memory after EmptyWorkingSet
    shared.controller.hide_and_restore_focus(hwnd, None);
    shared.controller.trim_working_set();
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let warm_mem = process_memory_snapshot();

    // Transition to Tier-2 Headless and measure 2s idle CPU + memory
    let _ = handle.update(cx, |view, window, _| {
        view.flush_sync_all();
        window.remove_window();
    });
    cx.background_executor()
        .timer(Duration::from_millis(50))
        .await;
    let _ = cx
        .update(|cx| cx.request_windowing(WindowingRequest::Headless))
        .await;
    shared.controller.trim_working_set();
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let headless_mem = process_memory_snapshot();
    let cpu0 = process_cpu_ms();
    cx.background_executor().timer(Duration::from_secs(2)).await;
    let cpu_headless_2s = process_cpu_ms() - cpu0;

    println!("APP=scratchpad_gpui_0.3.0");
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
