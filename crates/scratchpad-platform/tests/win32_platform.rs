#![cfg(windows)]

use scratchpad_platform::windows_adapter::{
    HotkeyService, SingleInstanceGuard, SingleInstanceOutcome, Win32WindowController,
    init_process_windows,
};
use scratchpad_platform::{
    HotkeyModifiers, HotkeySpec, LogicalSize, PlatformError, VisibilityState, WindowController,
    compute_clamped_monitor_rect, is_allowed_external_url,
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
    assert!(!is_allowed_external_url("file:///C:/Windows/System32/cmd.exe"));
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
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, HWND_MESSAGE, PostMessageW, WM_HOTKEY};

    init_process_windows();
    let cls = w!("Scratchpad.Test.DefaultToggle");
    let svc = HotkeyService::start_with_class(HotkeySpec::default(), cls)
        .expect("Ctrl+Alt+Space should register cleanly on Windows");
    let rx = svc.receiver();

    let msg_hwnd = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, cls, None) }
        .expect("hotkey HWND_MESSAGE must exist while service is alive");
    unsafe {
        PostMessageW(Some(msg_hwnd), WM_HOTKEY, WPARAM(0x4A1B), LPARAM(0)).unwrap();
    }
    let evt = rx
        .recv_blocking()
        .expect("HotkeyEvent::Toggle must be delivered");
    assert!(matches!(evt, scratchpad_platform::HotkeyEvent::Toggle { .. }));
    drop(svc);
}

#[test]
fn single_instance_local_mutex_prevents_duplicates() {
    let name = w!("Local\\Scratchpad.Test.SingleInstance.Unique9182");
    let first = SingleInstanceGuard::acquire_named(name, None).unwrap();
    assert!(matches!(first, SingleInstanceOutcome::Primary(_)));

    let second = SingleInstanceGuard::acquire_named(name, None).unwrap();
    assert!(matches!(second, SingleInstanceOutcome::AlreadyRunningNotified));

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
    );
    assert_eq!(rect.width, 870);
    assert_eq!(rect.height, 660);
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
    );
    assert_eq!(small.width, 800);
    assert_eq!(small.height, 600);
    assert_eq!(small.x, 0);
    assert_eq!(small.y, 0);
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
