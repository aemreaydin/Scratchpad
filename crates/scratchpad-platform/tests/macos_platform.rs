#![cfg(target_os = "macos")]

use scratchpad_platform::macos::{
    MacStartupRegistrar, SingleInstanceGuard, SingleInstanceOutcome, appkit_rect_to_top_left,
    build_status_bar_template_icon, double_click_metrics_for_dpi, init_process_macos,
    process_cpu_ms, process_memory_snapshot, qpc_elapsed_ms, qpc_now, query_accessibility_settings,
    query_system_integration, render_launch_agent_plist, request_instance_quit_at,
    system_settings_url, top_left_rect_to_appkit, vk_to_macos_keycode,
};
use scratchpad_platform::{
    HotkeyModifiers, HotkeySpec, IntegrationCheckState, LogicalSize, PhysicalRect,
    StartupRegistrar, SystemSettingsPane, WindowAnchor, compute_clamped_monitor_rect,
};
use std::path::Path;
use std::time::Duration;

#[test]
fn macos_hotkey_defaults_and_reserved_guard() {
    let default = HotkeySpec::default();
    assert_eq!(default.display_label(), "⌃⌥Space");
    assert!(!default.is_reserved_macos_hotkey());
    assert_eq!(vk_to_macos_keycode(default.vk), Some(49));

    // Cmd+Space (Spotlight) must be blocked
    let spotlight = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: false,
            alt: false,
            shift: false,
            win: true,
        },
        vk: 0x20,
    };
    assert!(spotlight.is_reserved_macos_hotkey());
    assert_eq!(spotlight.display_label(), "⌘Space");

    // Cmd+Q must be blocked
    let cmd_q = HotkeySpec {
        modifiers: HotkeyModifiers {
            ctrl: false,
            alt: false,
            shift: false,
            win: true,
        },
        vk: 0x51,
    };
    assert!(cmd_q.is_reserved_macos_hotkey());
}

#[test]
fn appkit_top_left_coordinate_roundtrip_multi_monitor() {
    let primary_h = 900.0;
    // Primary monitor visibleFrame: menu bar 25pt at top, Dock 60pt at bottom -> y=60, h=815
    let work = appkit_rect_to_top_left(0.0, 60.0, 1440.0, 815.0, primary_h);
    assert_eq!(
        work,
        PhysicalRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 815,
        }
    );

    let bl = compute_clamped_monitor_rect(
        work.x,
        work.y,
        work.x + work.width,
        work.y + work.height,
        1.0,
        LogicalSize {
            width: 580.0,
            height: 440.0,
        },
        WindowAnchor::BottomLeft,
    );
    let (ax, ay, aw, ah) = top_left_rect_to_appkit(bl, primary_h);
    assert_eq!(ax, 16.0);
    assert_eq!(ay, 76.0); // 60 (dock) + 16 (margin)
    assert_eq!(aw, 580.0);
    assert_eq!(ah, 440.0);

    // Secondary monitor stacked ABOVE primary: AppKit y=900, h=1080
    let upper = appkit_rect_to_top_left(0.0, 900.0, 1920.0, 1080.0, primary_h);
    assert_eq!(upper.y, -1080);
    let (ux, uy, uw, uh) = top_left_rect_to_appkit(upper, primary_h);
    assert_eq!((ux, uy, uw, uh), (0.0, 900.0, 1920.0, 1080.0));
}

#[test]
fn macos_launch_agent_registrar_roundtrip_and_xml_escaping() {
    let tmp = tempfile::tempdir().unwrap();
    let reg =
        MacStartupRegistrar::with_dir_for_test(tmp.path().to_path_buf(), "com.scratchpad.app.test");
    let exe = Path::new("/Applications/Scratchpad & Notes.app/Contents/MacOS/Scratchpad");

    assert!(!reg.is_enabled(exe).unwrap());
    reg.set_enabled(true, exe).unwrap();
    assert!(reg.is_enabled(exe).unwrap());

    let plist_str = render_launch_agent_plist("com.scratchpad.app.test", exe).unwrap();
    assert!(plist_str.contains("Scratchpad &amp; Notes.app"));
    assert!(plist_str.contains("<string>--start-hidden</string>"));
    assert!(plist_str.contains("<key>RunAtLoad</key>"));

    // Different exe path should not match
    let other_exe = Path::new("/Applications/Other/scratchpad");
    assert!(!reg.is_enabled(other_exe).unwrap());

    reg.set_enabled(false, exe).unwrap();
    assert!(!reg.is_enabled(exe).unwrap());
    // Idempotent disable
    reg.set_enabled(false, exe).unwrap();
}

#[test]
fn macos_single_instance_lock_and_ipc_quit() {
    init_process_macos();
    let tmp = tempfile::tempdir().unwrap();
    let lock_path = tmp.path().join("test.lock");
    let sock_path = tmp.path().join("test.sock");

    let primary = match SingleInstanceGuard::acquire_or_notify_at(&lock_path, &sock_path).unwrap() {
        SingleInstanceOutcome::Primary(g) => g,
        SingleInstanceOutcome::AlreadyRunningNotified => panic!("expected primary guard"),
    };

    // Second acquisition must detect existing lock and notify via socket
    let second = SingleInstanceGuard::acquire_or_notify_at(&lock_path, &sock_path).unwrap();
    assert!(matches!(
        second,
        SingleInstanceOutcome::AlreadyRunningNotified
    ));

    // Dropping primary releases the lock so quit check returns true immediately
    drop(primary);
    assert!(request_instance_quit_at(
        &lock_path,
        &sock_path,
        Duration::from_secs(1)
    ));
}

#[test]
fn macos_diagnostics_and_system_integration_report() {
    init_process_macos();
    let t0 = qpc_now();
    std::thread::sleep(Duration::from_millis(5));
    let t1 = qpc_now();
    assert!(qpc_elapsed_ms(t0, t1) >= 4.0);

    let mem = process_memory_snapshot();
    assert!(mem.working_set_bytes > 0);
    let _cpu = process_cpu_ms();
    let _a11y = query_accessibility_settings();

    // System Settings deep-link URLs are well-formed
    assert!(
        system_settings_url(SystemSettingsPane::Accessibility)
            .starts_with("x-apple.systempreferences:")
    );
    assert!(
        system_settings_url(SystemSettingsPane::LoginItems)
            .starts_with("x-apple.systempreferences:")
    );
    assert!(
        system_settings_url(SystemSettingsPane::KeyboardShortcuts)
            .starts_with("x-apple.systempreferences:")
    );

    // Conflict state surfaces NeedsAttention on global shortcut
    let report = query_system_integration(true, true, false, "⌃⌥Space", true);
    assert_eq!(report.platform_name, "macOS");
    assert!(report.has_attention_items());
    let hk_item = report
        .items
        .iter()
        .find(|i| i.id == "global_hotkey")
        .unwrap();
    assert_eq!(hk_item.state, IntegrationCheckState::NeedsAttention);
    assert_eq!(hk_item.primary_action_label, Some("Retry"));
}

#[test]
fn double_click_metrics_scale_with_dpi() {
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

#[test]
fn macos_status_bar_template_icon_loads_multiscale_reps() {
    let img = build_status_bar_template_icon()
        .expect("embedded Ceramic Tri-Fold macOS menu bar template icon must decode");
    let size = img.size();
    assert!((size.width - 18.0).abs() < f64::EPSILON);
    assert!((size.height - 18.0).abs() < f64::EPSILON);
    assert!(img.isTemplate(), "menu bar icon must be a template image");
    assert_eq!(
        img.representations().count(),
        3,
        "expected @1x, @2x, and @3x backing representations"
    );
}
