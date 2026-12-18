mod editor_element;
mod theme;
mod view;

use crate::theme::Theme;
use crate::view::{ScratchpadView, SharedAppState, bind_scratchpad_keys};
use gpui::{
    App, AppContext, Bounds, GraphicalEnvironment, QuitMode, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, px, size,
};
use gpui_platform::application;
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use scratchpad_platform::windows_adapter::{
    HotkeyService, SingleInstanceGuard, SingleInstanceOutcome, Win32WindowController,
    init_process_windows, process_cpu_ms, process_memory_snapshot, qpc_elapsed_ms, qpc_now,
    query_accessibility_settings,
};
use scratchpad_platform::{HotkeyEvent, HotkeySpec, LogicalSize, VisibilityState};
use scratchpad_storage::{StorageBackend, WorkspaceStorage, default_storage_dir};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_WIDTH: f32 = 580.0;
const DEFAULT_HEIGHT: f32 = 440.0;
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

async fn open_popup_window(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    theme: Theme,
    high_contrast: bool,
    hotkey_hint: String,
    show_initially: bool,
) -> anyhow::Result<WindowHandle<ScratchpadView>> {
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

    let raw_hwnd = handle.update(cx, |view, window, cx| {
        let wh = HasWindowHandle::window_handle(window).expect("win32 window handle");
        let hwnd = match wh.as_raw() {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => 0,
        };
        if hwnd != 0 {
            shared.raw_hwnd.store(hwnd, Ordering::Release);
            shared.controller.configure_popup_chrome(hwnd, false);
            shared.controller.position_on_cursor_monitor(
                hwnd,
                LogicalSize {
                    width: DEFAULT_WIDTH,
                    height: DEFAULT_HEIGHT,
                },
            );
            shared.controller.set_always_on_top(hwnd, view.pinned);
        }
        // Auto-hide when losing focus while unpinned
        let shared_blur = shared.clone();
        cx.observe_window_activation(window, move |view, window, cx| {
            if !window.is_window_active() && !view.pinned {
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
                    shared_blur.controller.hide_and_restore_focus(h, None);
                    shared_blur.controller.trim_working_set();
                    *shared_blur.last_dismiss_instant.lock() = Some(Instant::now());
                }
            }
        })
        .detach();
        hwnd
    })?;

    let _ = raw_hwnd;
    Ok(handle)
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

    // 3. Open crash-safe multi-slot storage.
    let storage_dir = cli.data_dir.unwrap_or_else(default_storage_dir);
    let storage: Box<dyn StorageBackend> = match WorkspaceStorage::open(&storage_dir) {
        Ok(ws) => Box::new(ws),
        Err(err) => {
            eprintln!("Failed to open storage at {}: {err}", storage_dir.display());
            return;
        }
    };

    // 4. Start dedicated Win32 HWND_MESSAGE hotkey thread (default Ctrl+Alt+Space).
    // Keep `_hotkey_service` in `main()` (not moved into `run`'s setup closure) so it lives until `run` exits.
    let hotkey_spec = HotkeySpec::default();
    let (_hotkey_service, hotkey_notice) = if cli.bench_latency {
        (None, hotkey_spec.display_label())
    } else {
        match HotkeyService::start(hotkey_spec) {
            Ok(svc) => (Some(svc), hotkey_spec.display_label()),
            Err(err) => {
                eprintln!("Global hotkey registration warning: {err}");
                (None, format!("Hotkey conflict: {err}"))
            }
        }
    };
    let hotkey_rx = _hotkey_service.as_ref().map(HotkeyService::receiver);

    let a11y = query_accessibility_settings();
    let theme = if a11y.high_contrast {
        Theme::high_contrast()
    } else {
        Theme::dark()
    };

    let shared = Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: Arc::new(Win32WindowController),
        raw_hwnd: AtomicIsize::new(0),
        prev_foreground: AtomicIsize::new(0),
        pinned: Mutex::new(false),
        last_dismiss_instant: Mutex::new(None),
        render_count: AtomicUsize::new(0),
        last_render_qpc: AtomicI64::new(0),
    });

    application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            bind_scratchpad_keys(cx);

            let active_window: Arc<Mutex<Option<WindowHandle<ScratchpadView>>>> =
                Arc::new(Mutex::new(None));

            // Wire WM_ENDSESSION / clean quit urgent flush
            let quit_window = active_window.clone();
            cx.on_app_quit(move |cx| {
                if let Some(handle) = quit_window.lock().as_ref() {
                    let _ = handle.update(cx, |view, _, _| {
                        view.flush_sync_all();
                    });
                }
                async {}
            })
            .detach();

            if cli.bench_latency {
                let shared_b = shared.clone();
                let hint = hotkey_notice.clone();
                cx.spawn(async move |cx| {
                    run_latency_benchmark(cx, shared_b, theme, a11y.high_contrast, hint, launch_qpc)
                        .await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
                return;
            }

            let shared_main = shared.clone();
            let win_slot = active_window.clone();
            let hint_main = hotkey_notice.clone();
            let start_hidden = cli.start_hidden;

            cx.spawn(async move |cx| {
                let handle = match open_popup_window(
                    cx,
                    shared_main.clone(),
                    theme,
                    a11y.high_contrast,
                    hint_main.clone(),
                    !start_hidden,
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
                    }
                }

                // Tier-2 Deep Idle monitor: transitions warm-hidden window to GPUI Headless (0% CPU, 0 D3D11 VRAM).
                let shared_idle = shared_main.clone();
                let win_idle = win_slot.clone();
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_secs(15))
                            .await;
                        let dismissed_at = *shared_idle.last_dismiss_instant.lock();
                        let Some(since) = dismissed_at else {
                            continue;
                        };
                        let threshold = if shared_idle.controller.is_on_battery() {
                            IDLE_HEADLESS_BATTERY
                        } else {
                            IDLE_HEADLESS_AC
                        };
                        if since.elapsed() < threshold {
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
                            let _ = cx
                                .update(|cx| cx.request_windowing(WindowingRequest::Headless))
                                .await;
                            shared_idle.controller.trim_working_set();
                            *shared_idle.last_dismiss_instant.lock() = None;
                        }
                    }
                })
                .detach();

                // Hotkey event consumer loop (blocking async wait — 0 CPU wakeups while idle).
                if let Some(rx) = hotkey_rx {
                    while let Ok(evt) = rx.recv().await {
                        let (is_toggle, prev_fg) = match evt {
                            HotkeyEvent::Toggle {
                                prev_foreground, ..
                            } => (true, prev_foreground),
                            HotkeyEvent::SummonFromSecondInstance {
                                prev_foreground, ..
                            } => (false, prev_foreground),
                        };

                        let has_window = win_slot.lock().is_some();
                        if !has_window {
                            // Wake from Tier-2 Headless back to Windowed
                            if cx.update(|cx| cx.graphical_environment()).is_none() {
                                let _ = cx
                                    .update(|cx| {
                                        cx.request_windowing(WindowingRequest::Windowed(
                                            GraphicalEnvironment::detect(),
                                        ))
                                    })
                                    .await;
                            }
                            if let Ok(new_h) = open_popup_window(
                                cx,
                                shared_main.clone(),
                                theme,
                                a11y.high_contrast,
                                hint_main.clone(),
                                true,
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
                                shared_main.controller.position_on_cursor_monitor(
                                    hwnd,
                                    LogicalSize {
                                        width: DEFAULT_WIDTH,
                                        height: DEFAULT_HEIGHT,
                                    },
                                );
                                shared_main.controller.show_and_focus(hwnd);
                                if let Some(h) = win_slot.lock().as_ref() {
                                    let _ = h.update(cx, |view, window, cx| {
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

use gpui::WindowingRequest;

/// Automated end-to-end verification harness on the real Scratchpad binary:
/// measures cold start, 20 warm hotkey-to-rendered-frame toggles, hidden working set, and headless idle CPU.
async fn run_latency_benchmark(
    cx: &mut gpui::AsyncApp,
    shared: Arc<SharedAppState>,
    theme: Theme,
    high_contrast: bool,
    hint: String,
    launch_qpc: i64,
) {
    let handle = open_popup_window(cx, shared.clone(), theme, high_contrast, hint, true)
        .await
        .expect("bench open_popup_window");

    while shared.render_count.load(Ordering::SeqCst) == 0 {
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
    let cold_ms = qpc_elapsed_ms(launch_qpc, shared.last_render_qpc.load(Ordering::SeqCst));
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
