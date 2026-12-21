#![cfg(windows)]

use scratchpad_platform::windows::{
    HotkeyService, SingleInstanceGuard, SingleInstanceOutcome, Win32WindowController,
    init_process_windows,
};
use scratchpad_platform::{
    DEFAULT_WORK_AREA_MARGIN_LOGICAL, DRAG_BAR_HEIGHT_LOGICAL, HotkeyModifiers, HotkeySpec,
    LogicalSize, PlatformError, VisibilityState, WindowAnchor, WindowController,
    clamp_drag_monitor_rect, clamp_manual_monitor_rect, compute_clamped_monitor_rect,
    is_allowed_external_url,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

#[test]
fn reserved_hotkeys_are_rejected_and_url_allowlist_enforced() {
    let f12 = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
        },
        vk: 0x7B,
    };
    assert!(f12.is_reserved_windows_hotkey());
    assert!(matches!(
        HotkeyService::start_with_class(f12, w!("Scratchpad.Test.Reserved")),
        Err(PlatformError::ReservedHotkey { .. })
    ));

    let win_l = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: false,
            alt: false,
            shift: false,
            win: true,
        },
        vk: 0x4C,
    };
    assert!(win_l.is_reserved_windows_hotkey());

    assert!(is_allowed_external_url("https://gpui.rs"));
    assert!(is_allowed_external_url("http://localhost:3000"));
    assert!(is_allowed_external_url("mailto:test@example.com"));
    assert!(!is_allowed_external_url(
        "file:///C:/Windows/System32/cmd.exe"
    ));
    assert!(!is_allowed_external_url("javascript:alert(1)"));
    assert!(!is_allowed_external_url("powershell://evil"));
}

#[test]
fn real_win32_register_hotkey_and_conflict_detection() {
    init_process_windows();
    // Pick an obscure test chord (Ctrl+Alt+Shift+F9) to avoid colliding with real desktop apps.
    let spec = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: false,
        },
        vk: 0x78, // VK_F9
    };

    let first = HotkeyService::start_with_class(spec, w!("Scratchpad.Test.HotkeyA"))
        .expect("first registration should succeed");
    let second = HotkeyService::start_with_class(spec, w!("Scratchpad.Test.HotkeyB"));
    assert!(
        matches!(second, Err(PlatformError::HotkeyAlreadyRegistered { .. })),
        "second registration of same chord must report HotkeyAlreadyRegistered"
    );
    drop(first);

    // After dropping first service, UnregisterHotKey ran cleanly so re-registering succeeds.
    let third = HotkeyService::start_with_class(spec, w!("Scratchpad.Test.HotkeyC"))
        .expect("re-registration after drop must succeed");
    drop(third);
}

#[test]
fn default_ctrl_alt_space_registers_and_delivers_toggle_event() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, PostMessageW, WM_HOTKEY};

    init_process_windows();
    let cls = w!("Scratchpad.Test.DefaultToggle");
    let svc = HotkeyService::start_with_class(HotkeySpec::default(), cls)
        .expect("Ctrl+Alt+Space should register cleanly on Windows");
    let rx = svc.receiver();

    let msg_hwnd = unsafe { FindWindowExW(None, None, cls, None) }
        .expect("hotkey hidden host HWND must exist while service is alive");
    unsafe {
        PostMessageW(Some(msg_hwnd), WM_HOTKEY, WPARAM(0x4A1B), LPARAM(0)).unwrap();
    }
    let evt = rx
        .recv_blocking()
        .expect("HotkeyEvent::Toggle must be delivered");
    assert!(matches!(
        evt,
        scratchpad_platform::HotkeyEvent::Toggle { .. }
    ));

    unsafe {
        PostMessageW(
            Some(msg_hwnd),
            scratchpad_platform::windows::WM_APP_QUIT,
            WPARAM(0),
            LPARAM(0),
        )
        .unwrap();
    }
    let quit_evt = rx
        .recv_blocking()
        .expect("HotkeyEvent::QuitApp must be delivered");
    assert!(matches!(
        quit_evt,
        scratchpad_platform::HotkeyEvent::QuitApp
    ));
    drop(svc);
}

#[test]
fn request_named_instance_quit_succeeds_when_not_running() {
    use scratchpad_platform::windows::request_named_instance_quit;
    use std::time::Duration;

    assert!(request_named_instance_quit(
        w!("Local\\Scratchpad.Test.NonExistentMutex.9182"),
        w!("Scratchpad.Test.NonExistentWindow.9182"),
        Duration::from_millis(200),
    ));
}

#[test]
fn single_instance_local_mutex_prevents_duplicates() {
    let name = w!("Local\\Scratchpad.Test.SingleInstance.Unique9182");
    let first = SingleInstanceGuard::acquire_named(name, None).unwrap();
    assert!(matches!(first, SingleInstanceOutcome::Primary(_)));

    let second = SingleInstanceGuard::acquire_named(name, None).unwrap();
    assert!(matches!(
        second,
        SingleInstanceOutcome::AlreadyRunningNotified
    ));

    drop(first);
    let third = SingleInstanceGuard::acquire_named(name, None).unwrap();
    assert!(matches!(third, SingleInstanceOutcome::Primary(_)));
}

#[test]
fn mixed_dpi_monitor_work_area_clamping_math() {
    // 150% DPI secondary monitor offset at x = 1920
    let rect = compute_clamped_monitor_rect(
        1920,
        0,
        1920 + 2560,
        1400,
        1.5,
        LogicalSize {
            width: 580.0,
            height: 440.0,
        },
        WindowAnchor::BottomLeft,
    );
    assert_eq!(rect.width, 870);
    assert_eq!(rect.height, 660);
    let margin = (DEFAULT_WORK_AREA_MARGIN_LOGICAL * 1.5).round() as i32;
    assert_eq!(rect.x, 1920 + margin);
    assert_eq!(rect.y + rect.height, 1400 - margin);
    assert!(rect.x >= 1920 && rect.x + rect.width <= 1920 + 2560);
    assert!(rect.y >= 0 && rect.y + rect.height <= 1400);

    // Small display at 200% DPI clamps cleanly inside work area
    let small = compute_clamped_monitor_rect(
        0,
        0,
        800,
        600,
        2.0,
        LogicalSize {
            width: 580.0,
            height: 440.0,
        },
        WindowAnchor::BottomLeft,
    );
    assert_eq!(small.width, 800);
    assert_eq!(small.height, 600);
    assert_eq!(small.x, 0);
    assert_eq!(small.y, 0);
}

#[test]
fn corner_anchoring_matrix_across_dpi_taskbar_edges_and_tiny_monitors() {
    let size = LogicalSize {
        width: 580.0,
        height: 440.0,
    };
    let anchors = [
        WindowAnchor::BottomLeft,
        WindowAnchor::BottomRight,
        WindowAnchor::TopLeft,
        WindowAnchor::TopRight,
        WindowAnchor::Center,
    ];
    let scales = [1.0f32, 1.25, 1.5, 2.0, 2.5];
    let work_areas = [
        (0, 0, 1920, 1032),    // bottom taskbar
        (0, 48, 1920, 1080),   // top taskbar
        (60, 0, 1920, 1080),   // left taskbar
        (0, 0, 1860, 1080),    // right taskbar
        (-1920, 0, -48, 1040), // secondary monitor left of primary
        (0, 0, 420, 320),      // monitor smaller than window
    ];

    for &(wl, wt, wr, wb) in &work_areas {
        for &scale in &scales {
            let margin = (DEFAULT_WORK_AREA_MARGIN_LOGICAL * scale).round() as i32;
            for &anchor in &anchors {
                let r = compute_clamped_monitor_rect(wl, wt, wr, wb, scale, size, anchor);
                assert!(r.width > 0 && r.height > 0);
                assert!(r.x >= wl, "x={r:?} wl={wl} anchor={anchor:?} scale={scale}");
                assert!(r.y >= wt, "y={r:?} wt={wt} anchor={anchor:?} scale={scale}");
                assert!(
                    r.x + r.width <= wr,
                    "right={r:?} wr={wr} anchor={anchor:?} scale={scale}"
                );
                assert!(
                    r.y + r.height <= wb,
                    "bottom={r:?} wb={wb} anchor={anchor:?} scale={scale}"
                );

                let work_w = wr - wl;
                let work_h = wb - wt;
                if work_w > r.width + 2 * margin && work_h > r.height + 2 * margin {
                    match anchor {
                        WindowAnchor::BottomLeft => {
                            assert_eq!(r.x, wl + margin);
                            assert_eq!(r.y + r.height, wb - margin);
                        }
                        WindowAnchor::BottomRight => {
                            assert_eq!(r.x + r.width, wr - margin);
                            assert_eq!(r.y + r.height, wb - margin);
                        }
                        WindowAnchor::TopLeft => {
                            assert_eq!(r.x, wl + margin);
                            assert_eq!(r.y, wt + margin);
                        }
                        WindowAnchor::TopRight => {
                            assert_eq!(r.x + r.width, wr - margin);
                            assert_eq!(r.y, wt + margin);
                        }
                        WindowAnchor::Center => {
                            assert_eq!(r.x, wl + (work_w - r.width) / 2);
                            assert_eq!(r.y, wt + (work_h - r.height) / 2);
                        }
                    }
                }

                let manual =
                    clamp_manual_monitor_rect(wl, wt, wr, wb, scale, size, (wl - 9999, wb + 9999));
                assert!(manual.x >= wl && manual.x + manual.width <= wr);
                assert!(manual.y >= wt && manual.y + manual.height <= wb);

                let drag =
                    clamp_drag_monitor_rect(wl, wt, wr, wb, scale, size, (wr + 9999, wb + 9999));
                let bar_h = ((DRAG_BAR_HEIGHT_LOGICAL * scale).round() as i32).clamp(1, work_h);
                assert!(drag.y >= wt && drag.y + bar_h <= wb);
                assert!(drag.x < wr && drag.x + drag.width > wl);
            }
        }
    }
}

#[test]
fn win32_window_controller_show_hide_and_topmost_lifecycle() {
    unsafe extern "system" fn test_wnd_proc(
        hwnd: windows::Win32::Foundation::HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    init_process_windows();
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let cls = w!("Scratchpad.Test.PopupCtrl");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            cls,
            w!("TestPopup"),
            WS_POPUP,
            100,
            100,
            400,
            300,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap();

        let ctrl = Win32WindowController;
        let raw = hwnd.0 as isize;
        assert_eq!(ctrl.visibility_state(raw), VisibilityState::Hidden);

        ctrl.configure_popup_chrome(raw, false);
        ctrl.position_on_cursor_monitor(
            raw,
            LogicalSize {
                width: 560.0,
                height: 420.0,
            },
            WindowAnchor::BottomLeft,
        );
        ctrl.show_and_focus(raw);
        assert_eq!(
            ctrl.visibility_state(raw),
            VisibilityState::VisibleOnCurrentDesktop
        );

        ctrl.set_always_on_top(raw, false);
        ctrl.set_always_on_top(raw, true);
        ctrl.hide_and_restore_focus(raw, None);
        assert_eq!(ctrl.visibility_state(raw), VisibilityState::Hidden);

        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn tray_lifecycle_taskbar_created_10x_dpi_and_end_session_cleanup() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        RegisterWindowMessageW, SendMessageW, WM_DPICHANGED, WM_ENDSESSION,
    };

    init_process_windows();
    let spec = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: false,
        },
        vk: 0x79, // VK_F10
    };
    let cls = w!("Scratchpad.Test.TrayLifecycle");
    let svc = HotkeyService::start_with_options(spec, cls, true)
        .expect("hotkey + tray service should start");
    let hwnd = windows::Win32::Foundation::HWND(svc.raw_hwnd() as *mut _);

    let initial = svc.tray_stats();
    assert!(initial.icon_registered);
    assert_eq!(initial.register_calls, 1);

    let tb_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    assert_ne!(tb_created, 0);

    // Simulate 10 consecutive Explorer restarts
    for _ in 0..10 {
        unsafe {
            let _ = SendMessageW(hwnd, tb_created, Some(WPARAM(0)), Some(LPARAM(0)));
        }
    }
    let after_tb = svc.tray_stats();
    assert_eq!(after_tb.register_calls, 11);
    assert!(after_tb.icon_registered);
    assert!(after_tb.active_owned_hicons <= 1);

    // Simulate WM_DPICHANGED icon reload
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_DPICHANGED,
            Some(WPARAM(0x0090_0090)),
            Some(LPARAM(0)),
        );
    }
    assert!(svc.tray_stats().active_owned_hicons <= 1);

    // WM_ENDSESSION(0) means session end was cancelled — must NOT remove tray icon.
    unsafe {
        let _ = SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(svc.tray_stats().icon_registered);

    // Simulate WM_ENDSESSION(1) shutdown cleanup
    unsafe {
        let _ = SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), Some(LPARAM(0)));
    }
    let after_end = svc.tray_stats();
    assert!(!after_end.icon_registered);
    assert_eq!(after_end.active_owned_hicons, 0);
    assert_eq!(after_end.remove_calls, 1);

    // Repeated remove_tray_icon() is idempotent
    svc.remove_tray_icon();
    assert_eq!(svc.tray_stats().remove_calls, 1);
    assert_eq!(svc.tray_stats().active_owned_hicons, 0);

    // Sending WM_CLOSE tears down the host window and clears msg_hwnd_slot cleanly.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        );
    }
    assert_eq!(svc.raw_hwnd(), 0);
    drop(svc);
}

#[test]
fn startup_command_quoting_and_sandboxed_registry_roundtrip() {
    use scratchpad_platform::windows::WindowsStartupRegistrar;
    use scratchpad_platform::{
        StartupRegistrar, format_startup_command, startup_command_matches_exe,
    };
    use std::path::Path;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};

    let spaced = Path::new(r"C:\Program Files\Scratchpad App\scratchpad.exe");
    let moved = Path::new(r"D:\Apps\Scratchpad\scratchpad.exe");
    let cmd = format_startup_command(spaced).unwrap();
    assert_eq!(
        cmd,
        r#""C:\Program Files\Scratchpad App\scratchpad.exe" --start-hidden"#
    );
    assert!(startup_command_matches_exe(&cmd, spaced));
    assert!(startup_command_matches_exe(&cmd.to_uppercase(), spaced));
    assert!(!startup_command_matches_exe(&cmd, moved));
    assert!(!startup_command_matches_exe(
        r#""C:\Program Files\Scratchpad App\scratchpad.exe""#,
        spaced
    ));
    assert!(format_startup_command(Path::new("bad\"path.exe")).is_err());

    let subkey = format!(r"Software\ScratchpadTest_{}\Run", std::process::id());
    let reg = WindowsStartupRegistrar::new(&subkey, "ScratchpadUnit");
    assert!(!reg.is_enabled(spaced).unwrap());

    reg.set_enabled(true, spaced).unwrap();
    assert!(reg.is_enabled(spaced).unwrap());
    assert!(!reg.is_enabled(moved).unwrap());

    reg.set_enabled(false, spaced).unwrap();
    assert!(!reg.is_enabled(spaced).unwrap());
    // Disabling twice is idempotent
    reg.set_enabled(false, spaced).unwrap();

    // Clean up test registry tree
    let root_key = format!(r"Software\ScratchpadTest_{}", std::process::id());
    let root_u16: Vec<u16> = root_key.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, windows::core::PCWSTR(root_u16.as_ptr()));
    }
}

#[test]
fn popup_resize_hit_test_covers_all_8_directions_and_interior() {
    use scratchpad_platform::{PhysicalRect, ResizeHit, compute_resize_hit_test};

    // Negative virtual-screen origin (monitor left of primary) at 150% DPI.
    let rect = PhysicalRect {
        x: -1600,
        y: -200,
        width: 900,
        height: 600,
    };
    let s = 1.5;
    assert_eq!(
        compute_resize_hit_test(rect, (-1600, -200), s),
        ResizeHit::TopLeft
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-701, -200), s),
        ResizeHit::TopRight
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1600, 399), s),
        ResizeHit::BottomLeft
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-701, 399), s),
        ResizeHit::BottomRight
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1598, 100), s),
        ResizeHit::Left
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-703, 100), s),
        ResizeHit::Right
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1150, -198), s),
        ResizeHit::Top
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1150, 397), s),
        ResizeHit::Bottom
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1150, 100), s),
        ResizeHit::None
    );
    assert_eq!(
        compute_resize_hit_test(rect, (-1601, 100), s),
        ResizeHit::None
    );
}

#[test]
fn proptest_resize_drag_manual_and_anchor_clamping_invariants() {
    use proptest::prelude::*;
    use scratchpad_platform::{
        MIN_POPUP_HEIGHT_LOGICAL, MIN_POPUP_WIDTH_LOGICAL, PhysicalRect, ResizeEdge,
        clamp_resize_monitor_rect,
    };

    let edges = [
        ResizeEdge::Left,
        ResizeEdge::Right,
        ResizeEdge::Top,
        ResizeEdge::Bottom,
        ResizeEdge::TopLeft,
        ResizeEdge::TopRight,
        ResizeEdge::BottomLeft,
        ResizeEdge::BottomRight,
    ];
    let anchors = [
        WindowAnchor::BottomLeft,
        WindowAnchor::BottomRight,
        WindowAnchor::TopLeft,
        WindowAnchor::TopRight,
        WindowAnchor::Center,
    ];

    let mut runner = proptest::test_runner::TestRunner::new(proptest::test_runner::Config {
        cases: 512,
        ..Default::default()
    });
    let strat = (
        -7680i32..=7680i32,
        -4320i32..=4320i32,
        240i32..=5120i32,
        180i32..=2880i32,
        prop_oneof![
            Just(0.75f32),
            Just(1.0),
            Just(1.25),
            Just(1.5),
            Just(2.0),
            Just(2.5),
            Just(3.0)
        ],
        100.0f32..=6000.0f32,
        100.0f32..=4000.0f32,
        -9000i32..=9000i32,
        -6000i32..=6000i32,
        0usize..8usize,
        0usize..5usize,
    );

    runner
        .run(
            &strat,
            |(wl, wt, ww, wh, scale, lw, lh, ox, oy, edge_idx, anchor_idx)| {
                let wr = wl + ww;
                let wb = wt + wh;
                let sz = LogicalSize {
                    width: lw,
                    height: lh,
                };

                let anchored =
                    compute_clamped_monitor_rect(wl, wt, wr, wb, scale, sz, anchors[anchor_idx]);
                prop_assert!(anchored.width >= 1 && anchored.height >= 1);
                prop_assert!(anchored.x >= wl && anchored.x + anchored.width <= wr);
                prop_assert!(anchored.y >= wt && anchored.y + anchored.height <= wb);

                let manual = clamp_manual_monitor_rect(wl, wt, wr, wb, scale, sz, (ox, oy));
                prop_assert!(manual.width >= 1 && manual.height >= 1);
                prop_assert!(manual.x >= wl && manual.x + manual.width <= wr);
                prop_assert!(manual.y >= wt && manual.y + manual.height <= wb);

                let drag = clamp_drag_monitor_rect(wl, wt, wr, wb, scale, sz, (ox, oy));
                let bar_h = ((DRAG_BAR_HEIGHT_LOGICAL * scale).round() as i32).clamp(1, wh);
                prop_assert!(drag.y >= wt && drag.y + bar_h <= wb);
                prop_assert!(drag.x < wr && drag.x + drag.width > wl);

                let cand = PhysicalRect {
                    x: ox,
                    y: oy,
                    width: (lw * scale).round() as i32,
                    height: (lh * scale).round() as i32,
                };
                let resized =
                    clamp_resize_monitor_rect(wl, wt, wr, wb, scale, cand, edges[edge_idx]);
                let expected_min_w = ((MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32).min(ww);
                let expected_min_h = ((MIN_POPUP_HEIGHT_LOGICAL * scale).round() as i32).min(wh);
                prop_assert!(resized.width >= expected_min_w && resized.width <= ww);
                prop_assert!(resized.height >= expected_min_h && resized.height <= wh);
                prop_assert!(resized.x >= wl && resized.x + resized.width <= wr);
                prop_assert!(resized.y >= wt && resized.y + resized.height <= wb);
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn large_monitor_resize_is_not_artificially_capped_at_1600x1200() {
    use scratchpad_platform::{PhysicalRect, ResizeEdge, clamp_resize_monitor_rect};

    let work_w = 3840;
    let work_h = 2112;
    let r = clamp_resize_monitor_rect(
        0,
        0,
        work_w,
        work_h,
        1.0,
        PhysicalRect {
            x: 0,
            y: 0,
            width: 3840,
            height: 2112,
        },
        ResizeEdge::BottomRight,
    );
    assert_eq!(r.width, 3840);
    assert_eq!(r.height, 2112);

    let manual = clamp_manual_monitor_rect(
        0,
        0,
        work_w,
        work_h,
        1.0,
        LogicalSize {
            width: 3400.0,
            height: 1900.0,
        },
        (100, 100),
    );
    assert_eq!(manual.width, 3400);
    assert_eq!(manual.height, 1900);
}

#[test]
fn real_win32_popup_resize_subclass_handles_nccalc_nchittest_minmax_and_commit() {
    use scratchpad_platform::windows::install_popup_resize_subclass;
    use scratchpad_platform::{MIN_POPUP_HEIGHT_LOGICAL, MIN_POPUP_WIDTH_LOGICAL};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HTBOTTOM,
        HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, MINMAXINFO,
        NCCALCSIZE_PARAMS, SendMessageW, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
        WM_NCCALCSIZE, WM_NCHITTEST, WS_CAPTION, WS_EX_TOOLWINDOW, WS_THICKFRAME,
    };

    unsafe extern "system" fn test_wnd_proc(
        hwnd: windows::Win32::Foundation::HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    init_process_windows();
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let cls = w!("Scratchpad.Test.ResizePopup");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            cls,
            w!("TestResizePopup"),
            WS_POPUP,
            100,
            100,
            600,
            440,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap();

        let (tx, rx) = async_channel::bounded(4);
        let in_sm = Arc::new(AtomicBool::new(false));
        // Install subclass BEFORE configure_popup_chrome so SWP_FRAMECHANGED routes through WM_NCCALCSIZE.
        assert!(install_popup_resize_subclass(
            hwnd.0 as isize,
            tx,
            in_sm.clone()
        ));

        let ctrl = Win32WindowController;
        ctrl.configure_popup_chrome(hwnd.0 as isize, false);

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        assert_ne!(style & WS_THICKFRAME.0, 0, "WS_THICKFRAME must be set");
        assert_eq!(style & WS_CAPTION.0, 0, "WS_CAPTION must stay absent");
        assert_ne!(
            ex_style & WS_EX_TOOLWINDOW.0,
            0,
            "WS_EX_TOOLWINDOW must stay set (no taskbar button)"
        );

        // WM_NCCALCSIZE(TRUE) must preserve the entire window rect (zero chrome/inset).
        let mut wr = RECT::default();
        GetWindowRect(hwnd, &mut wr).unwrap();
        let mut ncc = NCCALCSIZE_PARAMS {
            rgrc: [wr, wr, wr],
            ..Default::default()
        };
        let nc_res = SendMessageW(
            hwnd,
            WM_NCCALCSIZE,
            Some(WPARAM(1)),
            Some(LPARAM((&mut ncc as *mut NCCALCSIZE_PARAMS) as isize)),
        );
        assert_eq!(nc_res.0, 0);
        assert_eq!(ncc.rgrc[0].left, wr.left);
        assert_eq!(ncc.rgrc[0].top, wr.top);
        assert_eq!(ncc.rgrc[0].right, wr.right);
        assert_eq!(ncc.rgrc[0].bottom, wr.bottom);

        let mut cr = RECT::default();
        GetClientRect(hwnd, &mut cr).unwrap();
        assert_eq!(cr.right - cr.left, wr.right - wr.left);
        assert_eq!(cr.bottom - cr.top, wr.bottom - wr.top);

        let pack =
            |x: i32, y: i32| LPARAM(((y as u16 as usize) << 16 | (x as u16 as usize)) as isize);
        let mid_x = (wr.left + wr.right) / 2;
        let mid_y = (wr.top + wr.bottom) / 2;
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.left, wr.top))
            )
            .0 as u32,
            HTTOPLEFT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.right - 1, wr.top))
            )
            .0 as u32,
            HTTOPRIGHT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.left, wr.bottom - 1))
            )
            .0 as u32,
            HTBOTTOMLEFT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.right - 1, wr.bottom - 1))
            )
            .0 as u32,
            HTBOTTOMRIGHT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.left + 1, mid_y))
            )
            .0 as u32,
            HTLEFT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(wr.right - 2, mid_y))
            )
            .0 as u32,
            HTRIGHT
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(mid_x, wr.top + 1))
            )
            .0 as u32,
            HTTOP
        );
        assert_eq!(
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack(mid_x, wr.bottom - 2))
            )
            .0 as u32,
            HTBOTTOM
        );

        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut mmi = MINMAXINFO::default();
        let _ = SendMessageW(
            hwnd,
            WM_GETMINMAXINFO,
            Some(WPARAM(0)),
            Some(LPARAM((&mut mmi as *mut MINMAXINFO) as isize)),
        );
        assert_eq!(
            mmi.ptMinTrackSize.x,
            (MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32
        );
        assert_eq!(
            mmi.ptMinTrackSize.y,
            (MIN_POPUP_HEIGHT_LOGICAL * scale).round() as i32
        );
        assert!(mmi.ptMaxTrackSize.x >= mmi.ptMinTrackSize.x);
        assert!(mmi.ptMaxTrackSize.y >= mmi.ptMinTrackSize.y);

        let _ = SendMessageW(hwnd, WM_ENTERSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
        assert!(in_sm.load(std::sync::atomic::Ordering::Acquire));
        // Unchanged rect (e.g. click-without-drag or Esc cancel) must NOT emit ResizeCommitEvent.
        let _ = SendMessageW(hwnd, WM_EXITSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
        assert!(!in_sm.load(std::sync::atomic::Ordering::Acquire));
        assert!(rx.try_recv().is_err());

        // Real size/pos change between enter and exit MUST emit ResizeCommitEvent.
        let _ = SendMessageW(hwnd, WM_ENTERSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
        let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
            hwnd,
            None,
            wr.left,
            wr.top,
            wr.right - wr.left + 40,
            wr.bottom - wr.top + 20,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
        );
        let _ = SendMessageW(hwnd, WM_EXITSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
        let evt = rx
            .try_recv()
            .expect("WM_EXITSIZEMOVE must emit ResizeCommitEvent");
        assert_eq!(evt.rect.width, wr.right - wr.left + 40);
        assert_eq!(evt.rect.height, wr.bottom - wr.top + 20);

        // WM_CAPTURECHANGED / WM_CANCELMODE / WM_KILLFOCUS mid size-move must cancel cleanly
        // without emitting a bogus ResizeCommitEvent.
        for cancel_msg in [
            windows::Win32::UI::WindowsAndMessaging::WM_CAPTURECHANGED,
            windows::Win32::UI::WindowsAndMessaging::WM_CANCELMODE,
            windows::Win32::UI::WindowsAndMessaging::WM_KILLFOCUS,
        ] {
            let _ = SendMessageW(hwnd, WM_ENTERSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
            assert!(in_sm.load(std::sync::atomic::Ordering::Acquire));
            let _ = SendMessageW(hwnd, cancel_msg, Some(WPARAM(0)), Some(LPARAM(0)));
            assert!(!in_sm.load(std::sync::atomic::Ordering::Acquire));
            let _ = SendMessageW(hwnd, WM_EXITSIZEMOVE, Some(WPARAM(0)), Some(LPARAM(0)));
            assert!(rx.try_recv().is_err());
        }

        // Negative virtual-screen coord sign extension in WM_NCHITTEST must not treat -10 as 65526.
        let neg = SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack(-10, -10))).0 as u32;
        assert_ne!(neg, HTLEFT);
        assert_ne!(neg, HTTOP);

        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn double_click_metrics_scale_with_dpi() {
    use scratchpad_platform::windows::double_click_metrics_for_dpi;

    let m96 = double_click_metrics_for_dpi(96);
    let m144 = double_click_metrics_for_dpi(144);
    let m192 = double_click_metrics_for_dpi(192);

    assert!(m96.interval_ms > 0);
    assert_eq!(m96.interval_ms, m144.interval_ms);
    assert_eq!(m96.interval_ms, m192.interval_ms);
    assert!(m96.width_px >= 2 && m96.height_px >= 2);
    assert!(m144.width_px >= m96.width_px);
    assert!(m192.width_px >= m144.width_px);
    assert!(m144.height_px >= m96.height_px);
    assert!(m192.height_px >= m144.height_px);
}
