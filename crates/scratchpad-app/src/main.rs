#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod editor_element;
mod settings_view;
mod sync_coordinator;
mod syntax;
mod theme;
mod theme_catalog;
mod theme_color;
mod view;

use crate::settings_view::{
    SettingsSection, SettingsView, SystemIntegrationController, bind_settings_keys,
};
use crate::sync_coordinator::{SyncCoordinator, SyncUiController};
use crate::theme::Theme;
use crate::view::{PositionCommand, ScratchpadView, SharedAppState, bind_scratchpad_keys};
use gpui::{
    App, AppContext, Bounds, QuitMode, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    WindowingRequest, px, size,
};
use gpui_platform::application;
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use scratchpad_platform::current::{
    HotkeyService, PlatformStartupRegistrar, PlatformWindowController, SingleInstanceGuard,
    SingleInstanceOutcome, init_process, install_popup_resize_hook, open_system_settings,
    process_cpu_ms, process_memory_snapshot, qpc_elapsed_ms, qpc_now, query_accessibility_settings,
    query_system_integration, request_accessibility_permission, request_running_instance_quit,
    write_cli_stdout,
};
use scratchpad_platform::{
    HotkeyEvent, HotkeySpec, LogicalSize, MIN_POPUP_HEIGHT_LOGICAL, MIN_POPUP_WIDTH_LOGICAL,
    ResizeCommitEvent, StartupRegistrar, SystemIntegrationReport, SystemSettingsPane,
    VisibilityState, WindowAnchor, WindowController,
};
use scratchpad_storage::{
    SavedWindowPos, StorageBackend, WindowCorner, WorkspaceStorage, default_storage_dir,
    set_thread_no_dataless_materialization,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SETTINGS_WIDTH: f32 = 740.0;
const SETTINGS_HEIGHT: f32 = 520.0;
const SETTINGS_MIN_WIDTH: f32 = 620.0;
const SETTINGS_MIN_HEIGHT: f32 = 420.0;
const IDLE_HEADLESS_AC: Duration = Duration::from_secs(300);
const IDLE_HEADLESS_BATTERY: Duration = Duration::from_secs(45);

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
    version: bool,
    quit: bool,
}

fn parse_cli() -> CliOptions {
    let mut opts = CliOptions {
        data_dir: None,
        bench_latency: false,
        start_hidden: false,
        version: false,
        quit: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bench-latency" => opts.bench_latency = true,
            "--start-hidden" => opts.start_hidden = true,
            "--version" | "-V" => opts.version = true,
            "--quit" => opts.quit = true,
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

async fn ensure_windowed(cx: &mut gpui::AsyncApp) {
    #[cfg(not(target_os = "macos"))]
    {
        if cx.update(|cx| cx.graphical_environment()).is_none() {
            let _ = cx
                .update(|cx| {
                    cx.request_windowing(WindowingRequest::Windowed(
                        gpui::GraphicalEnvironment::detect(),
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

fn extract_raw_window_handle(window: &gpui::Window) -> isize {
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

async fn open_popup_window(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    resize_tx: async_channel::Sender<ResizeCommitEvent>,
    hotkey_error: Option<String>,
    show_initially: bool,
    high_contrast_override: Option<bool>,
) -> anyhow::Result<WindowHandle<ScratchpadView>> {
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
    // On macOS, create the NSPanel hidden first so `configure_popup_chrome` (which adjusts
    // `styleMask` and hides traffic lights) and `position_popup` run before the window appears,
    // avoiding center-flash and spurious `windowDidResignKey:` auto-hide on initial open.
    let open_visible = if cfg!(target_os = "macos") {
        false
    } else {
        show_initially
    };
    let handle = cx
        .open_window(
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
            move |window, cx| {
                let view = cx.new(|cx| {
                    ScratchpadView::new(shared_for_view, theme, high_contrast, hotkey_error, cx)
                });
                let focus_handle = view.read(cx).focus_handle.clone();
                if open_visible {
                    window.focus(&focus_handle, cx);
                }
                view
            },
        )
        .await?;

    let (hwnd, pinned) = handle.update(cx, |view, window, _cx| {
        let hwnd = extract_raw_window_handle(window);
        if hwnd != 0 {
            shared.raw_hwnd.store(hwnd, Ordering::Release);
        }
        (hwnd, view.pinned)
    })?;

    // Run platform chrome, resize hooks, positioning, and initial show BEFORE arming the
    // blur-to-hide observer so synchronous styleMask/position/activation transitions never
    // immediately dismiss the freshly opened window.
    if hwnd != 0 {
        let win_in_size_move = Arc::new(AtomicBool::new(false));
        *shared.in_size_move.lock() = win_in_size_move.clone();
        install_popup_resize_hook(hwnd, resize_tx, win_in_size_move);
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
            *shared.suppress_blur_until.lock() = Some(Instant::now() + Duration::from_millis(600));
            shared.controller.show_and_focus(hwnd);
        }
    }

    let _ = handle.update(cx, |view, window, cx| {
        if show_initially {
            window.focus(&view.focus_handle, cx);
        }
        // Auto-hide when losing focus while unpinned (skip while Settings is open, dragging,
        // resizing, or during the brief launch/summon activation handoff window).
        let shared_blur = shared.clone();
        cx.observe_window_activation(window, move |view, window, cx| {
            let in_grace = shared_blur
                .suppress_blur_until
                .lock()
                .is_some_and(|until| Instant::now() < until);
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
                    let storage = shared_blur.storage.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let mut g = storage.lock();
                            let _ = g.commit_tab(&tab_id, &md);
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
        window.refresh();
        cx.notify();
    });

    Ok(handle)
}

#[allow(clippy::too_many_arguments)]
async fn open_or_focus_settings_window(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    popup_slot: Arc<Mutex<Option<WindowHandle<ScratchpadView>>>>,
    settings_slot: Arc<Mutex<Option<WindowHandle<SettingsView>>>>,
    startup_registrar: Arc<dyn StartupRegistrar>,
    integration_controller: Arc<dyn SystemIntegrationController>,
    hotkey_label: String,
    hotkey_error_slot: Arc<Mutex<Option<String>>>,
    target_section: Option<SettingsSection>,
) {
    let a11y = query_accessibility_settings();

    let existing = *settings_slot.lock();
    if let Some(handle) = existing {
        let alive = handle
            .update(cx, |view, window, cx| {
                view.os_high_contrast = a11y.high_contrast;
                view.hotkey_error = hotkey_error_slot.lock().clone();
                if let Some(sec) = target_section {
                    view.select_section(sec, window, cx);
                } else {
                    view.refresh_integration_status(cx);
                }
                cx.activate(true);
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

    shared.settings_open.store(true, Ordering::Release);
    *shared.last_dismiss_instant.lock() = None;
    ensure_windowed(cx).await;

    let initial_settings = shared.settings.lock().clone().sanitized();
    let initial_section = target_section.unwrap_or(SettingsSection::Typography);
    let initial_hk_err = hotkey_error_slot.lock().clone();
    let shared_apply = shared.clone();
    let popup_apply = popup_slot.clone();
    let on_apply = Arc::new(
        move |new_settings: scratchpad_storage::AppSettings, cx: &mut App| {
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

            if let Some(popup_handle) = *popup_apply.lock() {
                let s_clone = clean.clone();
                let _ = popup_handle.update(cx, |view, window, cx| {
                    view.apply_settings(s_clone, hc, cx);
                    window.refresh();
                });
            }

            if should_snap_corner {
                *shared_apply.pending_pos_cmd.lock() =
                    Some(PositionCommand::ApplyCorner(clean.window_corner));
                let _ = shared_apply.pos_wake_tx.try_send(());
            }

            let storage = shared_apply.storage.clone();
            let meta = shared_apply.snapshot_metadata();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = storage.lock();
                    let _ = guard.save_metadata(&meta);
                })
                .detach();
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

    let sync_ctrl_for_view: Option<Arc<dyn SyncUiController>> = shared
        .sync_coordinator
        .clone()
        .map(|c| Arc::new(c) as Arc<dyn SyncUiController>);
    let Ok(handle) = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(SETTINGS_MIN_WIDTH), px(SETTINGS_MIN_HEIGHT))),
                titlebar: Some(gpui::TitlebarOptions {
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
                        sync_ctrl_for_view,
                        on_apply,
                        on_close_for_view,
                        cx,
                    )
                });
                let focus_handle = view.read(cx).focus_handle.clone();
                cx.activate(true);
                window.focus(&focus_handle, cx);
                view
            },
        )
        .await
    else {
        shared.settings_open.store(false, Ordering::Release);
        return;
    };

    let popup_sync = popup_slot.clone();
    let hk_err_sync = hotkey_error_slot.clone();
    let _ = handle.update(cx, |_, window, cx| {
        let close_cb = on_close.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            close_cb();
            true
        });
        // Auto-refresh macOS permission status when returning from System Settings.
        let popup_ref = popup_sync.clone();
        let hk_ref = hk_err_sync.clone();
        cx.observe_window_activation(window, move |view, window, cx| {
            if window.is_window_active() {
                view.refresh_integration_status(cx);
                if view.integration_report.hotkey_registered {
                    *hk_ref.lock() = None;
                    if let Some(ph) = popup_ref.lock().as_ref() {
                        let _ = ph.update(cx, |pv, _, cx| {
                            pv.hotkey_error = None;
                            cx.notify();
                        });
                    }
                }
            }
        })
        .detach();
    });

    // While Settings is open on macOS and waiting for Accessibility or shortcut resolution,
    // gently refresh live status every 1.5s so side-by-side System Settings toggles reflect immediately.
    #[cfg(target_os = "macos")]
    {
        let poll_handle = handle;
        let poll_popup = popup_slot.clone();
        let poll_hk = hotkey_error_slot.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let keep_polling = poll_handle.update(cx, |view, _, cx| {
                    if view.section == SettingsSection::Permissions {
                        view.refresh_integration_status(cx);
                        if view.integration_report.hotkey_registered {
                            *poll_hk.lock() = None;
                            if let Some(ph) = poll_popup.lock().as_ref() {
                                let _ = ph.update(cx, |pv, _, cx| {
                                    if pv.hotkey_error.is_some() {
                                        pv.hotkey_error = None;
                                        cx.notify();
                                    }
                                });
                            }
                        }
                    }
                });
                if keep_polling.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    *settings_slot.lock() = Some(handle);
}

fn main() {
    // 1. OS process init (Per-Monitor V2 DPI on Windows; SIGPIPE ignore on macOS).
    init_process();
    install_privacy_panic_hook();
    set_thread_no_dataless_materialization();
    let launch_qpc = qpc_now();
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

    // 2. Single-instance lock (skipped in --bench-latency so verification runs alongside any instance).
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

    // 3. Open crash-safe dynamic-tab storage in parallel with GPUI graphics startup.
    let storage_dir = cli.data_dir.unwrap_or_else(default_storage_dir);
    let storage_dir_bg = storage_dir.clone();
    let storage_thread = std::thread::Builder::new()
        .name("ScratchpadStorageInit".to_owned())
        .spawn(move || WorkspaceStorage::open(&storage_dir_bg))
        .expect("spawn storage init thread");

    let hotkey_spec = HotkeySpec::default();
    let hotkey_label = hotkey_spec.display_label();
    let hotkey_service_slot: Arc<Mutex<Option<Arc<HotkeyService>>>> = Arc::new(Mutex::new(None));
    let hotkey_error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // On Windows, start the dedicated Win32 hidden host thread early; on macOS, AppKit NSStatusBar
    // and Carbon RegisterEventHotKey initialize on the main thread inside `app.run`.
    #[cfg(not(target_os = "macos"))]
    if !cli.bench_latency {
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

    let startup_registrar: Arc<dyn StartupRegistrar> =
        Arc::new(PlatformStartupRegistrar::default());
    let integration_controller: Arc<dyn SystemIntegrationController> =
        Arc::new(LiveIntegrationController {
            hotkey_service: hotkey_service_slot.clone(),
            hotkey_label: hotkey_label.clone(),
            hotkey_error: hotkey_error_slot.clone(),
        });
    let (open_settings_tx, open_settings_rx) = async_channel::bounded::<Option<SettingsSection>>(4);
    let (idle_wake_tx, idle_wake_rx) = async_channel::bounded::<()>(4);
    let (pos_wake_tx, pos_wake_rx) = async_channel::bounded::<()>(1);
    let (resize_tx, resize_rx) = async_channel::bounded::<ResizeCommitEvent>(8);

    let startup_a11y = query_accessibility_settings();
    let startup_hc = startup_a11y.high_contrast;
    #[cfg(target_os = "macos")]
    let app = application()
        .with_quit_mode(QuitMode::Explicit)
        .with_windowing(WindowingRequest::Headless);
    #[cfg(not(target_os = "macos"))]
    let app = application().with_quit_mode(QuitMode::Explicit);

    // Join storage AFTER application() finishes graphics init so disk I/O overlaps startup.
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
    let initial_active_id = storage.active_tab_id().to_owned();
    let storage_arc: Arc<Mutex<Box<dyn StorageBackend>>> = Arc::new(Mutex::new(storage));
    let (inbound_sync_tx, inbound_sync_rx) =
        async_channel::bounded::<Vec<(String, Option<String>, String)>>(8);
    let sync_coordinator = if cli.bench_latency {
        None
    } else {
        match SyncCoordinator::open(&storage_dir, storage_arc.clone(), inbound_sync_tx) {
            Ok(coord) => Some(coord),
            Err(err) => {
                eprintln!("Sync coordinator init warning: {err}");
                None
            }
        }
    };

    let shared = Arc::new(SharedAppState {
        storage: storage_arc,
        sync_coordinator,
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
    });
    let shared_for_quit = shared.clone();
    let hk_svc_for_run = hotkey_service_slot.clone();
    let hk_err_for_run = hotkey_error_slot.clone();

    app.run(move |cx: &mut App| {
        bind_scratchpad_keys(cx);
        bind_settings_keys(cx);

        // On macOS, initialize the NSStatusBar icon & Carbon global hotkey on the main thread
        // now that NSApplication is running.
        #[cfg(target_os = "macos")]
        if !cli.bench_latency {
            let (svc, err) = HotkeyService::start_with_partial_fallback(hotkey_spec);
            if let Some(e) = err {
                eprintln!("Global hotkey registration warning: {e}");
                *hk_err_for_run.lock() = Some(format!("Couldn't register {hotkey_label}: {e}"));
            }
            *hk_svc_for_run.lock() = Some(Arc::new(svc));
        }

        let hotkey_rx = hk_svc_for_run.lock().as_ref().map(|s| s.receiver());
        let hotkey_for_quit = hk_svc_for_run.clone();

        let active_window: Arc<Mutex<Option<WindowHandle<ScratchpadView>>>> =
            Arc::new(Mutex::new(None));
        let settings_window: Arc<Mutex<Option<WindowHandle<SettingsView>>>> =
            Arc::new(Mutex::new(None));

        // Persist final resize size/origin from WM_EXITSIZEMOVE outside the Win32 wndproc.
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
                if let Some(h) = rsz_popup.lock().as_ref() {
                    let s_clone = s_now.clone();
                    let sz = evt.logical_size;
                    let _ = h.update(cx, |view, _, cx| {
                        view.sync_window_geometry(sz, Some(saved_pos));
                        view.apply_settings(s_clone, hc, cx);
                    });
                }
                if let Some(sh) = rsz_settings.lock().as_ref() {
                    let _ = sh.update(cx, |view, _, cx| {
                        view.settings.window_corner = WindowCorner::Free;
                        cx.notify();
                    });
                }
                let meta = rsz_shared.snapshot_metadata();
                let storage = rsz_shared.storage.clone();
                cx.background_executor()
                    .spawn(async move {
                        let mut guard = storage.lock();
                        let _ = guard.save_metadata(&meta);
                    })
                    .detach();
            }
        })
        .detach();

        // Execute Win32 drag & corner-snap SetWindowPos calls outside handle.update()
        // so synchronous WM_SIZE/WM_MOVE/WM_DPICHANGED callbacks never re-entrantly borrow GPUI.
        let pos_shared = shared_for_quit.clone();
        let pos_window = active_window.clone();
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
                            if let Some(h) = pos_window.lock().as_ref() {
                                let s_clone = s_now.clone();
                                let _ = h.update(cx, |view, _, cx| {
                                    view.sync_window_geometry(live_size, saved_pos);
                                    view.apply_settings(s_clone, hc, cx);
                                });
                            }
                            let meta = pos_shared.snapshot_metadata();
                            let storage = pos_shared.storage.clone();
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
        cx.on_app_quit(move |cx| {
            if let Some(handle) = quit_window.lock().as_ref() {
                let _ = handle.update(cx, |view, _, _| {
                    view.flush_sync_all();
                });
            } else {
                let meta = quit_shared.snapshot_metadata();
                let mut store = quit_shared.storage.lock();
                let _ = store.save_metadata(&meta);
            }
            if let Some(ref sync) = quit_shared.sync_coordinator {
                sync.shutdown();
            }
            if let Some(svc) = quit_hotkey.lock().as_ref() {
                svc.remove_tray_icon();
            }
            async {}
        })
        .detach();

        // Drain inbound reconciled sync tabs from the background sync worker onto the UI thread.
        let sync_popup_slot = active_window.clone();
        let sync_settings_slot = settings_window.clone();
        cx.spawn(async move |cx| {
            while let Ok(tabs) = inbound_sync_rx.recv().await {
                if let Some(ph) = sync_popup_slot.lock().as_ref() {
                    let _ = ph.update(cx, |view, _, cx| {
                        view.apply_remote_tabs(tabs, cx);
                    });
                }
                if let Some(sh) = sync_settings_slot.lock().as_ref() {
                    let _ = sh.update(cx, |view, _, cx| {
                        view.refresh_sync_status(cx);
                    });
                }
            }
        })
        .detach();

        if cli.bench_latency {
            let shared_b = shared.clone();
            let resize_tx_b = resize_tx.clone();
            cx.spawn(async move |cx| {
                run_latency_benchmark(cx, shared_b, resize_tx_b, None, launch_qpc, startup_hc)
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
            return;
        }

        let shared_main = shared.clone();
        let win_slot = active_window.clone();
        let settings_slot = settings_window.clone();
        let hk_err_main = hk_err_for_run.clone();
        #[cfg(target_os = "macos")]
        let start_hidden = cli.start_hidden || scratchpad_platform::macos::launched_as_login_item();
        #[cfg(not(target_os = "macos"))]
        let start_hidden = cli.start_hidden;

        let shared_set = shared.clone();
        let win_set = active_window.clone();
        let slot_set = settings_window.clone();
        let reg_set = startup_registrar.clone();
        let int_set = integration_controller.clone();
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
                    hk_label_set.clone(),
                    hk_err_set.clone(),
                    target_sec,
                )
                .await;
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            let initial_hk_err = hk_err_main.lock().clone();
            let handle = match open_popup_window(
                cx,
                shared_main.clone(),
                resize_tx.clone(),
                initial_hk_err,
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

            // Event-driven Tier-2 Deep Idle monitor (0 timer wakeups while visible or headless).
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
                        if let Ok(new_h) = open_popup_window(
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
                    #[cfg(target_os = "macos")]
                    let is_fg = prev_fg == 0 && scratchpad_platform::macos::is_window_key(hwnd);
                    #[cfg(not(target_os = "macos"))]
                    let is_fg = prev_fg == hwnd;
                    match vis {
                        VisibilityState::VisibleOnCurrentDesktop if is_toggle && is_fg => {
                            if let Some(ref sync) = shared_main.sync_coordinator {
                                sync.notify_window_shown();
                            }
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
                            if let Some(ref sync) = shared_main.sync_coordinator {
                                sync.notify_window_shown();
                            }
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
    resize_tx: async_channel::Sender<ResizeCommitEvent>,
    hotkey_error: Option<String>,
    launch_qpc: i64,
    startup_hc: bool,
) {
    let handle = open_popup_window(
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
    let first_render_qpc = shared.last_render_qpc.load(Ordering::SeqCst);
    // Guard against accidentally compiling gpui_platform without a real OS text system (NoopTextSystem).
    let font_count = cx.update(|cx| cx.text_system().all_font_names().len());
    assert!(
        font_count > 0,
        "GPUI text system reported 0 fonts — ensure gpui_platform `font-kit` feature is enabled on macOS"
    );
    let cold_ms = qpc_elapsed_ms(launch_qpc, first_render_qpc);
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

    shared.controller.hide_and_restore_focus(hwnd, None);
    shared.controller.trim_working_set();
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let warm_mem = process_memory_snapshot();

    let _ = handle.update(cx, |view, window, _| {
        view.flush_sync_all();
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
