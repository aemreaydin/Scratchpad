#![cfg(target_os = "macos")]

use crate::{
    AccessibilitySettings, HotkeyEvent, HotkeySpec, IntegrationCheckState, LogicalSize,
    MIN_POPUP_HEIGHT_LOGICAL, MIN_POPUP_WIDTH_LOGICAL, PhysicalRect, PlatformError,
    ProcessMemorySnapshot, ResizeCommitEvent, StartupRegistrar, SystemIntegrationItem,
    SystemIntegrationReport, SystemSettingsPane, VisibilityState, WindowAnchor, WindowController,
    clamp_drag_monitor_rect, clamp_manual_monitor_rect, compute_clamped_monitor_rect,
    is_allowed_external_url,
};
use async_channel::{Receiver, Sender};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSBitmapFormat, NSBitmapImageRep,
    NSCalibratedRGBColorSpace, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
    NSFloatingWindowLevel, NSImage, NSMenu, NSMenuItem, NSNormalWindowLevel, NSPasteboard,
    NSPasteboardTypeString, NSRunningApplication, NSScreen, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior,
    NSWindowDidEndLiveResizeNotification, NSWindowOcclusionState, NSWindowSharingType,
    NSWindowStyleMask, NSWindowTitleVisibility, NSWindowWillCloseNotification,
    NSWindowWillStartLiveResizeNotification, NSWorkspace,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSData, NSNotification, NSNotificationCenter, NSString, NSURL, NSUserDefaults,
    ns_string,
};
use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const LAUNCH_AGENT_LABEL: &str = "com.scratchpad.app";
const STATUS_ITEM_AUTOSAVE_NAME: &str = "com.scratchpad.app.statusitem";
const IPC_CMD_SUMMON: &str = "SUMMON";
const IPC_CMD_QUIT: &str = "QUIT";
const IPC_CMD_OPEN_SETTINGS: &str = "OPEN_SETTINGS";
const IPC_CMD_OPEN_PERMISSIONS: &str = "OPEN_PERMISSIONS";

// Carbon HIToolbox constants
const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const CARBON_CMD_KEY: u32 = 1 << 8;
const CARBON_SHIFT_KEY: u32 = 1 << 9;
const CARBON_OPTION_KEY: u32 = 1 << 11;
const CARBON_CONTROL_KEY: u32 = 1 << 12;
const CARBON_NO_ERR: i32 = 0;
const CARBON_EVENT_HOT_KEY_EXISTS_ERR: i32 = -9878;
const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"SCPD");
const HOTKEY_ID_TOGGLE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

type EventHandlerUPP = unsafe extern "C" fn(
    next_handler: *mut c_void,
    event: *mut c_void,
    user_data: *mut c_void,
) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        in_target: *mut c_void,
        in_handler: EventHandlerUPP,
        in_num_types: u32,
        in_list: *const EventTypeSpec,
        in_user_data: *mut c_void,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(in_handler_ref: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        in_hot_key_code: u32,
        in_hot_key_modifiers: u32,
        in_hot_key_id: EventHotKeyID,
        in_target: *mut c_void,
        in_options: u32,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(in_hot_key: *mut c_void) -> i32;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut libc::c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFRelease(cf: *const c_void);
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *const c_void;
    fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> *const c_void;
}

// Mach VM info for accurate macOS process memory reporting (`--bench-latency`).
const TASK_VM_INFO: u32 = 22;

#[repr(C)]
#[derive(Default)]
struct TaskVmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    resident_size: u64,
    resident_size_peak: u64,
    device: u64,
    device_peak: u64,
    internal: u64,
    internal_peak: u64,
    external: u64,
    external_peak: u64,
    reusable: u64,
    reusable_peak: u64,
    purgeable_volatile_pmap: u64,
    purgeable_volatile_resident: u64,
    purgeable_volatile_virtual: u64,
    compressed: u64,
    compressed_peak: u64,
    compressed_lifetime: u64,
    phys_footprint: u64,
    min_address: u64,
    max_address: u64,
    ledger_phys_footprint_peak: i64,
    ledger_purgeable_nonvolatile: i64,
    ledger_purgeable_novolatile_compressed: i64,
    ledger_purgeable_volatile: i64,
    ledger_purgeable_volatile_compressed: i64,
    ledger_tag_network_nonvolatile: i64,
    ledger_tag_network_nonvolatile_compressed: i64,
    ledger_tag_network_volatile: i64,
    ledger_tag_network_volatile_compressed: i64,
    ledger_tag_media_footprint: i64,
    ledger_tag_media_footprint_compressed: i64,
    ledger_tag_media_nofootprint: i64,
    ledger_tag_media_nofootprint_compressed: i64,
    ledger_tag_graphics_footprint: i64,
    ledger_tag_graphics_footprint_compressed: i64,
    ledger_tag_graphics_nofootprint: i64,
    ledger_tag_graphics_nofootprint_compressed: i64,
    ledger_tag_neural_footprint: i64,
    ledger_tag_neural_footprint_compressed: i64,
    ledger_tag_neural_nofootprint: i64,
    ledger_tag_neural_nofootprint_compressed: i64,
    limit_bytes_remaining: u64,
    decompressions: i32,
    ledger_swapins: i64,
}

unsafe extern "C" {
    fn mach_task_self() -> u32;
    fn task_info(
        target_task: u32,
        flavor: u32,
        task_info_out: *mut c_void,
        task_info_out_cnt: *mut u32,
    ) -> i32;
}

static MONOTONIC_ORIGIN: OnceLock<Instant> = OnceLock::new();
static GLOBAL_IPC_TX: OnceLock<Mutex<Option<Sender<HotkeyEvent>>>> = OnceLock::new();
static PENDING_IPC_EVENTS: OnceLock<Mutex<Vec<HotkeyEvent>>> = OnceLock::new();

fn ipc_tx_slot() -> &'static Mutex<Option<Sender<HotkeyEvent>>> {
    GLOBAL_IPC_TX.get_or_init(|| Mutex::new(None))
}

fn pending_ipc_slot() -> &'static Mutex<Vec<HotkeyEvent>> {
    PENDING_IPC_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

fn emit_ipc_event(event: HotkeyEvent) {
    if let Ok(guard) = ipc_tx_slot().lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.try_send(event);
        return;
    }
    if let Ok(mut pending) = pending_ipc_slot().lock() {
        pending.push(event);
    }
}

fn attach_ipc_sender(tx: Sender<HotkeyEvent>) {
    if let Ok(mut guard) = ipc_tx_slot().lock() {
        *guard = Some(tx.clone());
    }
    if let Ok(mut pending) = pending_ipc_slot().lock() {
        for ev in pending.drain(..) {
            let _ = tx.try_send(ev);
        }
    }
}

pub fn init_process_macos() {
    // Prevent SIGPIPE from killing the process if an IPC peer disconnects mid-write.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let _ = MONOTONIC_ORIGIN.get_or_init(Instant::now);
}

pub fn write_cli_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

pub fn qpc_now() -> i64 {
    let origin = MONOTONIC_ORIGIN.get_or_init(Instant::now);
    origin.elapsed().as_nanos().min(i64::MAX as u128) as i64
}

pub fn qpc_elapsed_ms(start_qpc: i64, end_qpc: i64) -> f64 {
    end_qpc.saturating_sub(start_qpc) as f64 / 1_000_000.0
}

pub fn process_memory_snapshot() -> ProcessMemorySnapshot {
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / std::mem::size_of::<u32>()) as u32;
    let kr = unsafe {
        task_info(
            mach_task_self(),
            TASK_VM_INFO,
            (&mut info as *mut TaskVmInfo).cast(),
            &mut count,
        )
    };
    if kr == 0 {
        ProcessMemorySnapshot {
            working_set_bytes: info.resident_size as usize,
            private_bytes: info.phys_footprint as usize,
        }
    } else {
        ProcessMemorySnapshot {
            working_set_bytes: 0,
            private_bytes: 0,
        }
    }
}

pub fn process_cpu_ms() -> f64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
        let user_ms =
            (usage.ru_utime.tv_sec as f64) * 1000.0 + (usage.ru_utime.tv_usec as f64) / 1000.0;
        let sys_ms =
            (usage.ru_stime.tv_sec as f64) * 1000.0 + (usage.ru_stime.tv_usec as f64) / 1000.0;
        user_ms + sys_ms
    } else {
        0.0
    }
}

pub fn query_accessibility_settings() -> AccessibilitySettings {
    let mut settings = AccessibilitySettings {
        high_contrast: false,
        reduced_motion: false,
        caret_blink_ms: Some(560),
    };
    let workspace = NSWorkspace::sharedWorkspace();
    settings.high_contrast = workspace.accessibilityDisplayShouldIncreaseContrast();
    settings.reduced_motion = workspace.accessibilityDisplayShouldReduceMotion();

    let defaults = NSUserDefaults::standardUserDefaults();
    let blink_on = defaults.doubleForKey(ns_string!("NSTextInsertionPointBlinkPeriodOn"));
    if blink_on > 0.0 && blink_on.is_finite() {
        settings.caret_blink_ms = Some((blink_on.round() as u32).clamp(100, 5000));
    }
    settings
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Prompts macOS to add Scratchpad to Privacy & Security -> Accessibility and show the native
/// consent dialog. Returns `true` if already trusted.
pub fn request_accessibility_permission() -> bool {
    unsafe {
        if AXIsProcessTrusted() {
            return true;
        }
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return AXIsProcessTrusted();
        }
        let trusted = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict);
        trusted
    }
}

pub fn system_settings_url(pane: SystemSettingsPane) -> &'static str {
    match pane {
        SystemSettingsPane::Accessibility => {
            "x-apple.systempreferences:com.apple.PrivacySecurity.extension?Privacy_Accessibility"
        }
        SystemSettingsPane::LoginItems => {
            "x-apple.systempreferences:com.apple.LoginItems-Settings.extension"
        }
        SystemSettingsPane::KeyboardShortcuts => {
            "x-apple.systempreferences:com.apple.Keyboard-Settings.extension"
        }
    }
}

pub fn open_system_settings(pane: SystemSettingsPane) -> bool {
    if pane == SystemSettingsPane::LoginItems && sm_open_login_items() {
        return true;
    }
    let url_str = system_settings_url(pane);
    let ns_str = NSString::from_str(url_str);
    let Some(url) = NSURL::URLWithString(&ns_str) else {
        return false;
    };
    NSWorkspace::sharedWorkspace().openURL(&url)
}

pub fn query_system_integration(
    status_bar_active: bool,
    status_bar_visible: bool,
    hotkey_registered: bool,
    hotkey_label: &str,
    login_item_enabled: bool,
) -> SystemIntegrationReport {
    let accessibility_trusted = is_accessibility_trusted();

    let status_item = if !status_bar_active {
        SystemIntegrationItem {
            id: "status_bar",
            title: "Menu bar icon",
            state: IntegrationCheckState::NeedsAttention,
            badge: "Inactive".to_owned(),
            detail: "Scratchpad's menu bar icon is not active yet.".to_owned(),
            primary_action_label: Some("Restore Icon"),
            settings_pane: None,
        }
    } else if !status_bar_visible {
        SystemIntegrationItem {
            id: "status_bar",
            title: "Menu bar icon",
            state: IntegrationCheckState::Optional,
            badge: "Hidden / Notch".to_owned(),
            detail: "The menu bar icon is running but currently obscured (for example, behind the MacBook notch or a menu bar manager). Hold ⌘ and drag icons to reposition it.".to_owned(),
            primary_action_label: None,
            settings_pane: None,
        }
    } else {
        SystemIntegrationItem {
            id: "status_bar",
            title: "Menu bar icon",
            state: IntegrationCheckState::Ready,
            badge: "Active".to_owned(),
            detail: "Left-click to show or hide Scratchpad; right-click for Settings, Permissions, and Quit.".to_owned(),
            primary_action_label: None,
            settings_pane: None,
        }
    };

    let hotkey_item = if hotkey_registered {
        SystemIntegrationItem {
            id: "global_hotkey",
            title: "Global shortcut",
            state: IntegrationCheckState::Ready,
            badge: hotkey_label.to_owned(),
            detail: format!(
                "Press {hotkey_label} from any app or full-screen Space to summon or hide Scratchpad (no Input Monitoring permission required)."
            ),
            primary_action_label: None,
            settings_pane: None,
        }
    } else {
        SystemIntegrationItem {
            id: "global_hotkey",
            title: "Global shortcut",
            state: IntegrationCheckState::NeedsAttention,
            badge: "Conflict".to_owned(),
            detail: format!(
                "{hotkey_label} is already claimed by another app or macOS shortcut. Free it in System Settings → Keyboard Shortcuts, then click Retry."
            ),
            primary_action_label: Some("Retry"),
            settings_pane: Some(SystemSettingsPane::KeyboardShortcuts),
        }
    };

    let accessibility_item = if accessibility_trusted {
        SystemIntegrationItem {
            id: "accessibility",
            title: "Accessibility permission",
            state: IntegrationCheckState::Ready,
            badge: "Granted".to_owned(),
            detail: "macOS Accessibility access is enabled for seamless focus handoff and window integration.".to_owned(),
            primary_action_label: None,
            settings_pane: Some(SystemSettingsPane::Accessibility),
        }
    } else {
        SystemIntegrationItem {
            id: "accessibility",
            title: "Accessibility permission",
            state: IntegrationCheckState::Optional,
            badge: "Not Granted".to_owned(),
            detail: "Recommended for smooth cross-app integration. Click Request Access to add Scratchpad to Privacy & Security → Accessibility. If Scratchpad already appears enabled from an earlier build, remove it with − and re-add it.".to_owned(),
            primary_action_label: Some("Request Access"),
            settings_pane: Some(SystemSettingsPane::Accessibility),
        }
    };

    let sm_login_status = std::env::current_exe()
        .ok()
        .filter(|p| is_bundled_app_exe(p))
        .map(|_| sm_main_app_status())
        .unwrap_or(MacLoginItemStatus::Unavailable);

    let effective_login_enabled = match sm_login_status {
        MacLoginItemStatus::Enabled => true,
        MacLoginItemStatus::NotRegistered | MacLoginItemStatus::RequiresApproval => false,
        MacLoginItemStatus::Unavailable => login_item_enabled,
    };

    let login_item = if sm_login_status == MacLoginItemStatus::RequiresApproval {
        SystemIntegrationItem {
            id: "login_item",
            title: "Launch at login",
            state: IntegrationCheckState::NeedsAttention,
            badge: "Needs Approval".to_owned(),
            detail: "macOS needs your approval in Login Items before Scratchpad can start at login. Click Approve in Login Items to allow it.".to_owned(),
            primary_action_label: Some("Approve in Login Items"),
            settings_pane: None,
        }
    } else if effective_login_enabled {
        SystemIntegrationItem {
            id: "login_item",
            title: "Launch at login",
            state: IntegrationCheckState::Ready,
            badge: "Enabled".to_owned(),
            detail: "Scratchpad is registered as a macOS Login Item and starts automatically in the menu bar when you sign in.".to_owned(),
            primary_action_label: None,
            settings_pane: None,
        }
    } else {
        SystemIntegrationItem {
            id: "login_item",
            title: "Launch at login",
            state: IntegrationCheckState::Optional,
            badge: "Off".to_owned(),
            detail: "Click Enable to register Scratchpad as a native macOS Login Item so it starts automatically when you sign in.".to_owned(),
            primary_action_label: Some("Enable"),
            settings_pane: None,
        }
    };

    SystemIntegrationReport {
        platform_name: "macOS",
        status_bar_active,
        status_bar_visible,
        accessibility_trusted,
        hotkey_registered,
        login_item_enabled: effective_login_enabled,
        items: vec![status_item, hotkey_item, accessibility_item, login_item],
    }
}

// --- Single-instance Unix lock + socket IPC ---

fn user_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home));
    }
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_dir.is_null() {
            let cstr = CStr::from_ptr((*pw).pw_dir);
            if let Ok(s) = cstr.to_str()
                && !s.is_empty()
            {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

fn default_ipc_dir() -> PathBuf {
    let dir = user_home_dir()
        .map(|h| h.join("Library").join("Caches").join(LAUNCH_AGENT_LABEL))
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("scratchpad-{}", unsafe { libc::getuid() }))
        });
    let mut b = fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    let _ = b.create(&dir);
    dir
}

fn default_lock_path() -> PathBuf {
    default_ipc_dir().join("instance.lock")
}

fn default_socket_path() -> PathBuf {
    default_ipc_dir().join("instance.sock")
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    AlreadyRunningNotified,
}

pub struct SingleInstanceGuard {
    _lock_file: File,
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    listener_thread: Option<std::thread::JoinHandle<()>>,
}

impl SingleInstanceGuard {
    pub fn acquire_or_notify() -> Result<SingleInstanceOutcome, PlatformError> {
        Self::acquire_or_notify_at(&default_lock_path(), &default_socket_path())
    }

    pub fn acquire_or_notify_at(
        lock_path: &Path,
        socket_path: &Path,
    ) -> Result<SingleInstanceOutcome, PlatformError> {
        if let Some(parent) = lock_path.parent() {
            let mut b = fs::DirBuilder::new();
            b.recursive(true).mode(0o700);
            let _ = b.create(parent);
        }

        let mut lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)
            .map_err(|e| PlatformError::Os {
                op: "open_instance_lock",
                detail: e.to_string(),
            })?;

        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            // Another instance holds the lock: ask it to summon itself.
            let _ = send_ipc_command(socket_path, IPC_CMD_SUMMON);
            return Ok(SingleInstanceOutcome::AlreadyRunningNotified);
        }

        let _ = lock_file.set_len(0);
        let _ = writeln!(lock_file, "{}", std::process::id());
        let _ = lock_file.sync_all();

        let _ = fs::remove_file(socket_path);
        let listener = UnixListener::bind(socket_path).map_err(|e| PlatformError::Os {
            op: "bind_ipc_socket",
            detail: e.to_string(),
        })?;
        let _ = listener.set_nonblocking(true);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let thread = std::thread::Builder::new()
            .name("ScratchpadMacIpc".to_owned())
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let mut reader = BufReader::new(stream);
                            let mut line = String::new();
                            if reader.read_line(&mut line).is_ok() {
                                match line.trim() {
                                    IPC_CMD_SUMMON => {
                                        emit_ipc_event(HotkeyEvent::SummonFromSecondInstance {
                                            prev_foreground: 0,
                                            qpc_at_trigger: qpc_now(),
                                        });
                                    }
                                    IPC_CMD_OPEN_SETTINGS => {
                                        emit_ipc_event(HotkeyEvent::OpenSettings);
                                    }
                                    IPC_CMD_OPEN_PERMISSIONS => {
                                        emit_ipc_event(HotkeyEvent::OpenPermissions);
                                    }
                                    IPC_CMD_QUIT => {
                                        emit_ipc_event(HotkeyEvent::QuitApp);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(80));
                        }
                    }
                }
            })
            .ok();

        Ok(SingleInstanceOutcome::Primary(Self {
            _lock_file: lock_file,
            socket_path: socket_path.to_path_buf(),
            stop,
            listener_thread: thread,
        }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.socket_path);
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.socket_path);
    }
}

fn send_ipc_command(socket_path: &Path, command: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream
        .write_all(format!("{command}\n").as_bytes())
        .and_then(|()| stream.flush())
        .is_ok()
}

pub fn request_running_instance_quit(timeout: Duration) -> bool {
    request_instance_quit_at(&default_lock_path(), &default_socket_path(), timeout)
}

pub fn request_instance_quit_at(lock_path: &Path, socket_path: &Path, timeout: Duration) -> bool {
    if !lock_path.exists() {
        return true;
    }
    let probe = OpenOptions::new().read(true).write(true).open(lock_path);
    let Ok(f) = probe else {
        return true;
    };
    let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        // Lock is free -> no instance running.
        return true;
    }
    drop(f);

    if !send_ipc_command(socket_path, IPC_CMD_QUIT) {
        return false;
    }

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(check) = OpenOptions::new().read(true).write(true).open(lock_path) {
            let rc = unsafe { libc::flock(check.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc == 0 {
                return true;
            }
        } else {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    false
}

// --- Carbon Global Hotkey + AppKit NSStatusItem Service ---

pub fn vk_to_macos_keycode(vk: u32) -> Option<u32> {
    match vk {
        0x20 => Some(49), // Space
        0x41 => Some(0),  // A
        0x53 => Some(1),  // S
        0x44 => Some(2),  // D
        0x46 => Some(3),  // F
        0x48 => Some(4),  // H
        0x47 => Some(5),  // G
        0x5A => Some(6),  // Z
        0x58 => Some(7),  // X
        0x43 => Some(8),  // C
        0x56 => Some(9),  // V
        0x42 => Some(11), // B
        0x51 => Some(12), // Q
        0x57 => Some(13), // W
        0x45 => Some(14), // E
        0x52 => Some(15), // R
        0x59 => Some(16), // Y
        0x54 => Some(17), // T
        0x31 => Some(18), // 1
        0x32 => Some(19), // 2
        0x33 => Some(20), // 3
        0x34 => Some(21), // 4
        0x36 => Some(22), // 6
        0x35 => Some(23), // 5
        0x39 => Some(25), // 9
        0x37 => Some(26), // 7
        0x38 => Some(28), // 8
        0x30 => Some(29), // 0
        0x4F => Some(31), // O
        0x55 => Some(32), // U
        0x49 => Some(34), // I
        0x50 => Some(35), // P
        0x4C => Some(37), // L
        0x4A => Some(38), // J
        0x4B => Some(40), // K
        0x4E => Some(45), // N
        0x4D => Some(46), // M
        _ => None,
    }
}

fn carbon_modifiers(spec: HotkeySpec) -> u32 {
    let mut mods = 0u32;
    if spec.modifiers.ctrl {
        mods |= CARBON_CONTROL_KEY;
    }
    if spec.modifiers.alt {
        mods |= CARBON_OPTION_KEY;
    }
    if spec.modifiers.shift {
        mods |= CARBON_SHIFT_KEY;
    }
    if spec.modifiers.win {
        mods |= CARBON_CMD_KEY;
    }
    mods
}

pub fn current_frontmost_other_pid() -> isize {
    let my_pid = std::process::id() as i32;
    let ws = NSWorkspace::sharedWorkspace();
    if let Some(app) = ws.frontmostApplication() {
        let pid = app.processIdentifier();
        if pid > 0 && pid != my_pid {
            return pid as isize;
        }
    }
    0
}

struct CarbonCallbackContext {
    tx: Sender<HotkeyEvent>,
}

unsafe extern "C" fn carbon_hotkey_callback(
    _next_handler: *mut c_void,
    _event: *mut c_void,
    user_data: *mut c_void,
) -> i32 {
    if !user_data.is_null() {
        let ctx = unsafe { &*(user_data as *const CarbonCallbackContext) };
        let prev_foreground = current_frontmost_other_pid();
        let _ = ctx.tx.try_send(HotkeyEvent::Toggle {
            prev_foreground,
            qpc_at_trigger: qpc_now(),
        });
    }
    CARBON_NO_ERR
}

struct StatusBarIvars {
    tx: Sender<HotkeyEvent>,
    hotkey_label: String,
    hotkey_registered: Arc<AtomicBool>,
    status_item: RefCell<Option<Retained<NSStatusItem>>>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `StatusBarTarget` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = StatusBarIvars]
    struct StatusBarTarget;

    unsafe impl NSObjectProtocol for StatusBarTarget {}

    impl StatusBarTarget {
        #[unsafe(method(statusItemClicked:))]
        fn status_item_clicked(&self, _sender: Option<&AnyObject>) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let app = NSApplication::sharedApplication(mtm);
            let show_menu = app.currentEvent().is_some_and(|ev| {
                matches!(
                    ev.r#type(),
                    NSEventType::RightMouseUp | NSEventType::RightMouseDown
                ) || ev.modifierFlags().contains(NSEventModifierFlags::Control)
            });

            if show_menu {
                self.popup_context_menu(mtm);
            } else {
                let prev_foreground = current_frontmost_other_pid();
                let _ = self.ivars().tx.try_send(HotkeyEvent::Toggle {
                    prev_foreground,
                    qpc_at_trigger: qpc_now(),
                });
            }
        }

        #[unsafe(method(menuToggle:))]
        fn menu_toggle(&self, _sender: Option<&AnyObject>) {
            let prev_foreground = current_frontmost_other_pid();
            let _ = self.ivars().tx.try_send(HotkeyEvent::Toggle {
                prev_foreground,
                qpc_at_trigger: qpc_now(),
            });
        }

        #[unsafe(method(menuOpenSettings:))]
        fn menu_open_settings(&self, _sender: Option<&AnyObject>) {
            let _ = self.ivars().tx.try_send(HotkeyEvent::OpenSettings);
        }

        #[unsafe(method(menuOpenPermissions:))]
        fn menu_open_permissions(&self, _sender: Option<&AnyObject>) {
            let _ = self.ivars().tx.try_send(HotkeyEvent::OpenPermissions);
        }

        #[unsafe(method(menuQuit:))]
        fn menu_quit(&self, _sender: Option<&AnyObject>) {
            let _ = self.ivars().tx.try_send(HotkeyEvent::QuitApp);
        }
    }
);

impl StatusBarTarget {
    fn new(
        mtm: MainThreadMarker,
        tx: Sender<HotkeyEvent>,
        hotkey_label: String,
        hotkey_registered: Arc<AtomicBool>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(StatusBarIvars {
            tx,
            hotkey_label,
            hotkey_registered,
            status_item: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn popup_context_menu(&self, mtm: MainThreadMarker) {
        let menu = NSMenu::initWithTitle(mtm.alloc(), ns_string!("Scratchpad"));

        let toggle_title = NSString::from_str(&format!(
            "Show / Hide Scratchpad  ({})",
            self.ivars().hotkey_label
        ));
        let toggle_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &toggle_title,
                Some(sel!(menuToggle:)),
                ns_string!(""),
            )
        };
        unsafe { toggle_item.setTarget(Some(self)) };
        menu.addItem(&toggle_item);

        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let settings_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                ns_string!("Settings…"),
                Some(sel!(menuOpenSettings:)),
                ns_string!(","),
            )
        };
        unsafe { settings_item.setTarget(Some(self)) };
        menu.addItem(&settings_item);

        let needs_attention =
            !self.ivars().hotkey_registered.load(Ordering::Acquire) || !is_accessibility_trusted();
        let perms_label = if needs_attention {
            ns_string!("Permissions & macOS Setup…  •")
        } else {
            ns_string!("Permissions & macOS Setup…")
        };
        let perms_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                perms_label,
                Some(sel!(menuOpenPermissions:)),
                ns_string!(""),
            )
        };
        unsafe { perms_item.setTarget(Some(self)) };
        menu.addItem(&perms_item);

        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let quit_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                ns_string!("Quit Scratchpad"),
                Some(sel!(menuQuit:)),
                ns_string!("q"),
            )
        };
        unsafe { quit_item.setTarget(Some(self)) };
        menu.addItem(&quit_item);

        if let Some(item) = self.ivars().status_item.borrow().as_ref() {
            #[allow(deprecated)]
            item.popUpStatusItemMenu(&menu);
        }
    }
}

/// Renders a crisp 18x18pt (`36x36px` @2x) monochrome template icon matching the Scratchpad
/// folded-page silhouette so macOS automatically tints it for light/dark menu bars.
fn build_status_bar_template_icon() -> Option<Retained<NSImage>> {
    const W: usize = 36;
    const H: usize = 36;
    let mut rgba = vec![0u8; W * H * 4];

    let mut set_px = |x: usize, y: usize, alpha: u8| {
        if x < W && y < H {
            let idx = (y * W + x) * 4;
            rgba[idx] = 0;
            rgba[idx + 1] = 0;
            rgba[idx + 2] = 0;
            rgba[idx + 3] = alpha;
        }
    };

    // Draw rounded notepad page outline (x: 6..30, y: 4..32) with folded top-right corner.
    let left = 6usize;
    let right = 29usize;
    let top = 4usize;
    let bottom = 31usize;
    let fold = 8usize;

    for y in top..=bottom {
        for x in left..=right {
            // Cut out the top-right triangle above the fold diagonal.
            let in_cutout = x > right - fold && y < top + fold && (x - (right - fold)) > (y - top);
            if in_cutout {
                continue;
            }
            // Slight rounding on the 3 outer corners.
            let corner_cut =
                (x == left && (y == top || y == bottom)) || (x == right && y == bottom);
            if corner_cut {
                continue;
            }

            let on_left = x == left || x == left + 1;
            let on_right = (x == right || x == right - 1) && y >= top + fold;
            let on_top = (y == top || y == top + 1) && x <= right - fold;
            let on_bottom = y == bottom || y == bottom - 1;
            let on_fold_diag = x >= right - fold
                && y <= top + fold
                && ((x as isize - (right - fold) as isize) - (y as isize - top as isize)).abs()
                    <= 1;
            let on_fold_inner = (x == right - fold && y >= top && y <= top + fold)
                || (y == top + fold && x >= right - fold && x <= right);

            if on_left || on_right || on_top || on_bottom || on_fold_diag {
                set_px(x, y, 255);
            } else if on_fold_inner {
                set_px(x, y, 180);
            }
        }
    }

    // Three clean horizontal note lines inside the page.
    for &(ly, x_end) in &[(13usize, 18usize), (19usize, 24usize), (25usize, 21usize)] {
        for dy in 0..2 {
            for x in 11..=x_end {
                set_px(x, ly + dy, 235);
            }
        }
    }

    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            ptr::null_mut(),
            W as isize,
            H as isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            NSBitmapFormat::empty(),
            (W * 4) as isize,
            32,
        )
    }?;

    unsafe {
        let dst = rep.bitmapData();
        if dst.is_null() {
            return None;
        }
        ptr::copy_nonoverlapping(rgba.as_ptr(), dst, rgba.len());
    }

    let img = NSImage::initWithSize(NSImage::alloc(), CGSize::new(18.0, 18.0));
    img.addRepresentation(&rep);
    img.setTemplate(true);
    Some(img)
}

struct MainThreadUiHandles {
    status_item: Option<Retained<NSStatusItem>>,
    target: Option<Retained<StatusBarTarget>>,
    event_handler_ref: *mut c_void,
    hotkey_ref: *mut c_void,
    callback_ctx: *mut CarbonCallbackContext,
}

// SAFETY: `MainThreadUiHandles` is only accessed on the macOS main thread (enforced via `MainThreadMarker::new()`).
unsafe impl Send for MainThreadUiHandles {}

pub struct HotkeyService {
    spec: HotkeySpec,
    tx: Sender<HotkeyEvent>,
    rx: Receiver<HotkeyEvent>,
    hotkey_registered: Arc<AtomicBool>,
    status_bar_active: Arc<AtomicBool>,
    handles: Mutex<MainThreadUiHandles>,
}

impl HotkeyService {
    /// Starts the macOS menu bar item (`NSStatusItem`) and global Carbon hotkey (`RegisterEventHotKey`).
    /// Must be called on the macOS main thread after `NSApplication` is initialized (inside `app.run`).
    /// Even if hotkey registration conflicts with another app, the status bar icon and IPC channel
    /// remain live so the user can still open Scratchpad and fix the shortcut in Permissions & Setup.
    pub fn start_with_partial_fallback(spec: HotkeySpec) -> (Self, Option<PlatformError>) {
        let (tx, rx) = async_channel::bounded::<HotkeyEvent>(32);
        attach_ipc_sender(tx.clone());

        let hotkey_registered = Arc::new(AtomicBool::new(false));
        let status_bar_active = Arc::new(AtomicBool::new(false));

        let mut handles = MainThreadUiHandles {
            status_item: None,
            target: None,
            event_handler_ref: ptr::null_mut(),
            hotkey_ref: ptr::null_mut(),
            callback_ctx: ptr::null_mut(),
        };

        let mut hotkey_err = None;
        if let Some(mtm) = MainThreadMarker::new() {
            Self::install_status_item_inner(
                mtm,
                &mut handles,
                &tx,
                spec.display_label(),
                &hotkey_registered,
                &status_bar_active,
            );
            if let Err(err) =
                Self::register_carbon_hotkey_inner(spec, &mut handles, &tx, &hotkey_registered)
            {
                hotkey_err = Some(err);
            }
        } else {
            hotkey_err = Some(PlatformError::Os {
                op: "start_macos_hotkey_service",
                detail: "must be initialized on the macOS main thread".to_owned(),
            });
        }

        let service = Self {
            spec,
            tx,
            rx,
            hotkey_registered,
            status_bar_active,
            handles: Mutex::new(handles),
        };
        (service, hotkey_err)
    }

    pub fn start(spec: HotkeySpec) -> Result<Self, PlatformError> {
        let (svc, err) = Self::start_with_partial_fallback(spec);
        if let Some(e) = err {
            return Err(e);
        }
        Ok(svc)
    }

    fn install_status_item_inner(
        mtm: MainThreadMarker,
        handles: &mut MainThreadUiHandles,
        tx: &Sender<HotkeyEvent>,
        hotkey_label: String,
        hotkey_registered: &Arc<AtomicBool>,
        status_bar_active: &Arc<AtomicBool>,
    ) {
        if handles.status_item.is_some() {
            status_bar_active.store(true, Ordering::Release);
            return;
        }
        let status_bar = NSStatusBar::systemStatusBar();
        let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        item.setAutosaveName(Some(&NSString::from_str(STATUS_ITEM_AUTOSAVE_NAME)));

        let target = StatusBarTarget::new(
            mtm,
            tx.clone(),
            hotkey_label.clone(),
            hotkey_registered.clone(),
        );
        *target.ivars().status_item.borrow_mut() = Some(item.clone());

        if let Some(button) = item.button(mtm) {
            if let Some(img) = build_status_bar_template_icon() {
                button.setImage(Some(&img));
            } else {
                button.setTitle(ns_string!("S"));
            }
            let tip = NSString::from_str(&format!("Scratchpad ({hotkey_label})"));
            button.setToolTip(Some(&tip));
            unsafe {
                button.setTarget(Some(&target));
                button.setAction(Some(sel!(statusItemClicked:)));
                let _ = button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            }
        }

        handles.status_item = Some(item);
        handles.target = Some(target);
        status_bar_active.store(true, Ordering::Release);
    }

    fn register_carbon_hotkey_inner(
        spec: HotkeySpec,
        handles: &mut MainThreadUiHandles,
        tx: &Sender<HotkeyEvent>,
        hotkey_registered: &Arc<AtomicBool>,
    ) -> Result<(), PlatformError> {
        if spec.is_reserved_macos_hotkey() {
            hotkey_registered.store(false, Ordering::Release);
            return Err(PlatformError::ReservedHotkey {
                spec: spec.display_label(),
            });
        }
        let Some(keycode) = vk_to_macos_keycode(spec.vk) else {
            hotkey_registered.store(false, Ordering::Release);
            return Err(PlatformError::Os {
                op: "vk_to_macos_keycode",
                detail: format!("unsupported keycode 0x{:02X}", spec.vk),
            });
        };

        unsafe {
            if !handles.hotkey_ref.is_null() {
                let _ = UnregisterEventHotKey(handles.hotkey_ref);
                handles.hotkey_ref = ptr::null_mut();
            }

            if handles.event_handler_ref.is_null() {
                let ctx_box = Box::new(CarbonCallbackContext { tx: tx.clone() });
                let ctx_ptr = Box::into_raw(ctx_box);
                let event_spec = EventTypeSpec {
                    event_class: K_EVENT_CLASS_KEYBOARD,
                    event_kind: K_EVENT_HOT_KEY_PRESSED,
                };
                let mut handler_ref: *mut c_void = ptr::null_mut();
                let status = InstallEventHandler(
                    GetApplicationEventTarget(),
                    carbon_hotkey_callback,
                    1,
                    &event_spec,
                    ctx_ptr.cast(),
                    &mut handler_ref,
                );
                if status != CARBON_NO_ERR {
                    drop(Box::from_raw(ctx_ptr));
                    hotkey_registered.store(false, Ordering::Release);
                    return Err(PlatformError::Os {
                        op: "InstallEventHandler",
                        detail: format!("OSStatus {status}"),
                    });
                }
                handles.event_handler_ref = handler_ref;
                handles.callback_ctx = ctx_ptr;
            }

            let hotkey_id = EventHotKeyID {
                signature: HOTKEY_SIGNATURE,
                id: HOTKEY_ID_TOGGLE,
            };
            let mut hk_ref: *mut c_void = ptr::null_mut();
            let status = RegisterEventHotKey(
                keycode,
                carbon_modifiers(spec),
                hotkey_id,
                GetApplicationEventTarget(),
                0,
                &mut hk_ref,
            );
            if status == CARBON_EVENT_HOT_KEY_EXISTS_ERR {
                hotkey_registered.store(false, Ordering::Release);
                return Err(PlatformError::HotkeyAlreadyRegistered {
                    spec: spec.display_label(),
                });
            }
            if status != CARBON_NO_ERR {
                hotkey_registered.store(false, Ordering::Release);
                return Err(PlatformError::Os {
                    op: "RegisterEventHotKey",
                    detail: format!("OSStatus {status}"),
                });
            }
            handles.hotkey_ref = hk_ref;
            hotkey_registered.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub fn receiver(&self) -> Receiver<HotkeyEvent> {
        self.rx.clone()
    }

    pub fn is_hotkey_registered(&self) -> bool {
        self.hotkey_registered.load(Ordering::Acquire)
    }

    pub fn retry_register_hotkey(&self) -> Result<(), PlatformError> {
        let mut guard = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        Self::register_carbon_hotkey_inner(self.spec, &mut guard, &self.tx, &self.hotkey_registered)
    }

    pub fn ensure_status_bar_item(&self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let mut guard = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        Self::install_status_item_inner(
            mtm,
            &mut guard,
            &self.tx,
            self.spec.display_label(),
            &self.hotkey_registered,
            &self.status_bar_active,
        );
    }

    /// Returns `(status_bar_active, status_bar_visible)`.
    pub fn status_bar_state(&self) -> (bool, bool) {
        let active = self.status_bar_active.load(Ordering::Acquire);
        if !active {
            return (false, false);
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return (active, true);
        };
        let guard = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        let visible = guard
            .status_item
            .as_ref()
            .and_then(|item| item.button(mtm))
            .and_then(|btn| btn.window())
            .map(|win| {
                win.occlusionState()
                    .contains(NSWindowOcclusionState::Visible)
            })
            .unwrap_or(true);
        (active, visible)
    }

    pub fn remove_tray_icon(&self) {
        if MainThreadMarker::new().is_none() {
            return;
        }
        let mut guard = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(target) = guard.target.as_ref() {
            *target.ivars().status_item.borrow_mut() = None;
        }
        if let Some(item) = guard.status_item.take() {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
        }
        guard.target = None;
        self.status_bar_active.store(false, Ordering::Release);

        unsafe {
            if !guard.hotkey_ref.is_null() {
                let _ = UnregisterEventHotKey(guard.hotkey_ref);
                guard.hotkey_ref = ptr::null_mut();
            }
            if !guard.event_handler_ref.is_null() {
                let _ = RemoveEventHandler(guard.event_handler_ref);
                guard.event_handler_ref = ptr::null_mut();
            }
            if !guard.callback_ctx.is_null() {
                drop(Box::from_raw(guard.callback_ctx));
                guard.callback_ctx = ptr::null_mut();
            }
        }
        self.hotkey_registered.store(false, Ordering::Release);
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.remove_tray_icon();
    }
}

// --- AppKit Coordinate Conversion (Pure & Testable) ---

/// Converts an AppKit bottom-left rectangle into Scratchpad's top-left logical coordinate space.
pub fn appkit_rect_to_top_left(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    primary_height: f64,
) -> PhysicalRect {
    PhysicalRect {
        x: x.round() as i32,
        y: (primary_height - (y + height)).round() as i32,
        width: width.round().max(1.0) as i32,
        height: height.round().max(1.0) as i32,
    }
}

/// Converts a top-left logical rectangle back into AppKit's bottom-left coordinate space.
pub fn top_left_rect_to_appkit(rect: PhysicalRect, primary_height: f64) -> (f64, f64, f64, f64) {
    let x = rect.x as f64;
    let w = rect.width.max(1) as f64;
    let h = rect.height.max(1) as f64;
    let y = primary_height - (rect.y as f64 + h);
    (x, y, w, h)
}

/// Returns `true` when the given `NSWindow` is currently macOS's key window.
pub fn is_window_key(raw_handle: isize) -> bool {
    unsafe { ns_window_ref(raw_handle) }.is_some_and(|win| win.isKeyWindow())
}

/// Returns the native corner radius (in logical points) of the given `NSWindow`.
/// Queries AppKit's `_cornerRadius` when available (`16.0` on macOS 26+, `10.0` on macOS 12–15).
pub fn window_corner_radius(raw_handle: isize) -> f32 {
    if let Some(win) = unsafe { ns_window_ref(raw_handle) } {
        let responds: bool = unsafe { msg_send![win, respondsToSelector: sel!(_cornerRadius)] };
        if responds {
            let r: CGFloat = unsafe { msg_send![win, _cornerRadius] };
            if r.is_finite() && r > 0.0 {
                return r as f32;
            }
        }
    }
    16.0
}

/// Extracts the backing `NSWindow` pointer from a GPUI `RawWindowHandle::AppKit` `ns_view` pointer.
pub fn ns_window_from_ns_view(ns_view_ptr: *mut c_void) -> isize {
    if ns_view_ptr.is_null() {
        return 0;
    }
    unsafe {
        let view = &*(ns_view_ptr.cast::<NSView>());
        view.window()
            .map(|win| Retained::as_ptr(&win) as isize)
            .unwrap_or(0)
    }
}

unsafe fn ns_window_ref<'a>(raw_handle: isize) -> Option<&'a NSWindow> {
    if raw_handle == 0 {
        return None;
    }
    // SAFETY: Caller passes a live `NSWindow` pointer captured from GPUI's `AppKitWindowHandle` on the main thread.
    Some(unsafe { &*(raw_handle as *const NSWindow) })
}

fn primary_screen_height(mtm: MainThreadMarker) -> f64 {
    let screens = NSScreen::screens(mtm);
    if !screens.is_empty() {
        return screens.objectAtIndex(0).frame().size.height;
    }
    NSScreen::mainScreen(mtm)
        .map(|s| s.frame().size.height)
        .unwrap_or(900.0)
}

fn screen_work_area_top_left(screen: &NSScreen, primary_h: f64) -> (i32, i32, i32, i32) {
    let vf = screen.visibleFrame();
    let r = appkit_rect_to_top_left(
        vf.origin.x,
        vf.origin.y,
        vf.size.width,
        vf.size.height,
        primary_h,
    );
    (r.x, r.y, r.x + r.width, r.y + r.height)
}

fn screen_containing_appkit_point(
    mtm: MainThreadMarker,
    pt: CGPoint,
) -> Option<Retained<NSScreen>> {
    let screens = NSScreen::screens(mtm);
    for i in 0..screens.len() {
        let s = screens.objectAtIndex(i);
        let f = s.frame();
        if pt.x >= f.origin.x
            && pt.x < f.origin.x + f.size.width
            && pt.y >= f.origin.y
            && pt.y < f.origin.y + f.size.height
        {
            return Some(s);
        }
    }
    NSScreen::mainScreen(mtm).or_else(|| (!screens.is_empty()).then(|| screens.objectAtIndex(0)))
}

fn screen_nearest_top_left_point(
    mtm: MainThreadMarker,
    x: i32,
    y: i32,
    primary_h: f64,
) -> Option<Retained<NSScreen>> {
    let screens = NSScreen::screens(mtm);
    let mut best: Option<(f64, Retained<NSScreen>)> = None;
    for i in 0..screens.len() {
        let s = screens.objectAtIndex(i);
        let (l, t, r, b) = screen_work_area_top_left(&s, primary_h);
        if x >= l && x < r && y >= t && y < b {
            return Some(s);
        }
        let cx = x.clamp(l, r) as f64;
        let cy = y.clamp(t, b) as f64;
        let dx = x as f64 - cx;
        let dy = y as f64 - cy;
        let dist2 = dx * dx + dy * dy;
        if best.as_ref().is_none_or(|(d, _)| dist2 < *d) {
            best = Some((dist2, s));
        }
    }
    best.map(|(_, s)| s).or_else(|| NSScreen::mainScreen(mtm))
}

fn apply_top_left_rect(win: &NSWindow, rect: PhysicalRect, primary_h: f64) {
    let (ax, ay, aw, ah) = top_left_rect_to_appkit(rect, primary_h);
    let frame = CGRect::new(CGPoint::new(ax, ay), CGSize::new(aw, ah));
    win.setFrame_display(frame, true);
}

// --- MacWindowController ---

pub struct MacWindowController;

impl WindowController for MacWindowController {
    fn visibility_state(&self, raw_handle: isize) -> VisibilityState {
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return VisibilityState::Hidden;
        };
        if !win.isVisible() {
            return VisibilityState::Hidden;
        }
        if win.isOnActiveSpace() {
            VisibilityState::VisibleOnCurrentDesktop
        } else {
            VisibilityState::VisibleOnOtherDesktop
        }
    }

    fn position_on_cursor_monitor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        anchor: WindowAnchor,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        let primary_h = primary_screen_height(mtm);
        let cursor = NSEvent::mouseLocation();
        let Some(screen) = screen_containing_appkit_point(mtm, cursor) else {
            return;
        };
        let (wl, wt, wr, wb) = screen_work_area_top_left(&screen, primary_h);
        // AppKit coordinates are already logical points -> dpi_scale = 1.0.
        let rect = compute_clamped_monitor_rect(wl, wt, wr, wb, 1.0, logical_size, anchor);
        apply_top_left_rect(win, rect, primary_h);
    }

    fn position_on_window_monitor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        anchor: WindowAnchor,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        let primary_h = primary_screen_height(mtm);
        let Some(screen) = win.screen().or_else(|| NSScreen::mainScreen(mtm)) else {
            return;
        };
        let (wl, wt, wr, wb) = screen_work_area_top_left(&screen, primary_h);
        let rect = compute_clamped_monitor_rect(wl, wt, wr, wb, 1.0, logical_size, anchor);
        apply_top_left_rect(win, rect, primary_h);
    }

    fn position_at_manual_origin(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        origin_x: i32,
        origin_y: i32,
    ) -> Option<PhysicalRect> {
        let mtm = MainThreadMarker::new()?;
        let win = unsafe { ns_window_ref(raw_handle) }?;
        let primary_h = primary_screen_height(mtm);
        let screen = screen_nearest_top_left_point(mtm, origin_x, origin_y, primary_h)?;
        let (wl, wt, wr, wb) = screen_work_area_top_left(&screen, primary_h);
        let rect =
            clamp_manual_monitor_rect(wl, wt, wr, wb, 1.0, logical_size, (origin_x, origin_y));
        apply_top_left_rect(win, rect, primary_h);
        Some(rect)
    }

    fn drag_window_to_cursor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        grab_frac_x: f32,
        grab_offset_y_logical: f32,
    ) -> Option<PhysicalRect> {
        let mtm = MainThreadMarker::new()?;
        let win = unsafe { ns_window_ref(raw_handle) }?;
        let primary_h = primary_screen_height(mtm);
        let cursor = NSEvent::mouseLocation();
        let screen = screen_containing_appkit_point(mtm, cursor)?;
        let (wl, wt, wr, wb) = screen_work_area_top_left(&screen, primary_h);

        let cur_x = cursor.x.round() as i32;
        let cur_y = (primary_h - cursor.y).round() as i32;
        let w = logical_size.width.max(MIN_POPUP_WIDTH_LOGICAL);
        let origin_x = cur_x - (w * grab_frac_x.clamp(0.0, 1.0)).round() as i32;
        let origin_y = cur_y - grab_offset_y_logical.max(0.0).round() as i32;

        let rect = clamp_drag_monitor_rect(wl, wt, wr, wb, 1.0, logical_size, (origin_x, origin_y));
        apply_top_left_rect(win, rect, primary_h);
        Some(rect)
    }

    fn window_rect(&self, raw_handle: isize) -> Option<PhysicalRect> {
        let mtm = MainThreadMarker::new()?;
        let win = unsafe { ns_window_ref(raw_handle) }?;
        let primary_h = primary_screen_height(mtm);
        let f = win.frame();
        Some(appkit_rect_to_top_left(
            f.origin.x,
            f.origin.y,
            f.size.width,
            f.size.height,
            primary_h,
        ))
    }

    fn cursor_screen_pos(&self) -> Option<(i32, i32)> {
        let mtm = MainThreadMarker::new()?;
        let primary_h = primary_screen_height(mtm);
        let c = NSEvent::mouseLocation();
        Some((c.x.round() as i32, (primary_h - c.y).round() as i32))
    }

    fn show_and_focus(&self, raw_handle: isize) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        win.orderFrontRegardless();
        win.makeKeyAndOrderFront(None);
    }

    fn hide_and_restore_focus(&self, raw_handle: isize, prev_foreground: Option<isize>) {
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        win.orderOut(None);
        if let Some(pid) = prev_foreground
            && pid > 0
            && pid != std::process::id() as isize
            && let Some(prev_app) =
                NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
        {
            #[allow(deprecated)]
            let _ = prev_app
                .activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
        }
    }

    fn set_always_on_top(&self, raw_handle: isize, topmost: bool) {
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        let level = if topmost {
            NSFloatingWindowLevel
        } else {
            NSNormalWindowLevel
        };
        win.setLevel(level);
    }

    fn configure_popup_chrome(&self, raw_handle: isize, exclude_from_capture: bool) {
        let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        // Ensure native 8-edge resize handles, borderless custom header, shadow, and full-screen Space support.
        let mut mask = win.styleMask();
        mask |= NSWindowStyleMask::Resizable
            | NSWindowStyleMask::Titled
            | NSWindowStyleMask::FullSizeContentView;
        // Remove NonactivatingPanel so clicking/summoning activates Scratchpad cleanly and blur-dismiss fires reliably.
        mask.remove(NSWindowStyleMask::NonactivatingPanel);
        win.setStyleMask(mask);

        win.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        win.setTitlebarAppearsTransparent(true);
        win.setHasShadow(true);
        win.setHidesOnDeactivate(false);
        win.setMovableByWindowBackground(false);
        win.setMinSize(CGSize::new(
            MIN_POPUP_WIDTH_LOGICAL as CGFloat,
            MIN_POPUP_HEIGHT_LOGICAL as CGFloat,
        ));
        win.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        win.setSharingType(if exclude_from_capture {
            NSWindowSharingType::None
        } else {
            NSWindowSharingType::ReadOnly
        });

        for btn_kind in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(btn) = win.standardWindowButton(btn_kind) {
                btn.setHidden(true);
            }
        }
    }

    fn trim_working_set(&self) {
        // macOS manages inactive pages automatically via the kernel VM compressor.
    }

    fn is_on_battery(&self) -> bool {
        unsafe {
            let snapshot = IOPSCopyPowerSourcesInfo();
            if snapshot.is_null() {
                return false;
            }
            let source_cf = IOPSGetProvidingPowerSourceType(snapshot);
            let mut on_battery = false;
            if !source_cf.is_null() {
                let mut buf = [0 as libc::c_char; 64];
                if CFStringGetCString(
                    source_cf,
                    buf.as_mut_ptr(),
                    buf.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                ) && let Ok(s) = CStr::from_ptr(buf.as_ptr()).to_str()
                {
                    on_battery = s == "Battery Power";
                }
            }
            CFRelease(snapshot);
            on_battery
        }
    }
}

/// Returns OS double-click interval and DPI-scaled spatial tolerance.
pub fn double_click_metrics_for_dpi(dpi: u32) -> crate::DoubleClickMetrics {
    let scale = dpi.max(96) as f32 / 96.0;
    let interval_secs = NSEvent::doubleClickInterval();
    let interval_ms = if interval_secs.is_finite() && interval_secs > 0.0 {
        (interval_secs * 1000.0).round() as u32
    } else {
        500
    };
    let tol_px = (4.0 * scale).round().max(2.0) as i32;
    crate::DoubleClickMetrics {
        interval_ms: interval_ms.max(100),
        width_px: tol_px,
        height_px: tol_px,
    }
}

// --- Native Live-Resize Notification Observer ---

pub fn install_popup_resize_observer(
    raw_handle: isize,
    resize_tx: Sender<ResizeCommitEvent>,
    in_size_move: Arc<AtomicBool>,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(win) = (unsafe { ns_window_ref(raw_handle) }) else {
        return;
    };
    let center = NSNotificationCenter::defaultCenter();
    let win_obj: &AnyObject = unsafe { &*(raw_handle as *const AnyObject) };

    let flag_start = in_size_move.clone();
    let start_block = RcBlock::new(move |_notif: NonNull<NSNotification>| {
        flag_start.store(true, Ordering::Release);
    });
    let start_token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWindowWillStartLiveResizeNotification),
            Some(win_obj),
            None,
            &start_block,
        )
    };

    let flag_end = in_size_move.clone();
    let tx_end = resize_tx;
    let end_block = RcBlock::new(move |_notif: NonNull<NSNotification>| {
        flag_end.store(false, Ordering::Release);
        let Some(mtm_now) = MainThreadMarker::new() else {
            return;
        };
        let Some(w) = (unsafe { ns_window_ref(raw_handle) }) else {
            return;
        };
        let primary_h = primary_screen_height(mtm_now);
        let f = w.frame();
        let rect = appkit_rect_to_top_left(
            f.origin.x,
            f.origin.y,
            f.size.width,
            f.size.height,
            primary_h,
        );
        let scale = w.backingScaleFactor() as f32;
        let dpi = (scale.max(1.0) * 96.0).round() as u32;
        let _ = tx_end.try_send(ResizeCommitEvent {
            rect,
            logical_size: LogicalSize {
                width: f.size.width as f32,
                height: f.size.height as f32,
            },
            dpi,
        });
    });
    let end_token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWindowDidEndLiveResizeNotification),
            Some(win_obj),
            None,
            &end_block,
        )
    };

    // Clean up both observers automatically when the window closes.
    type ObserverToken = Retained<objc2::runtime::ProtocolObject<dyn NSObjectProtocol>>;
    let tokens_slot: std::rc::Rc<RefCell<Option<(ObserverToken, ObserverToken)>>> =
        std::rc::Rc::new(RefCell::new(Some((start_token, end_token))));
    let close_token_slot: std::rc::Rc<RefCell<Option<ObserverToken>>> =
        std::rc::Rc::new(RefCell::new(None));
    let tokens_for_close = tokens_slot.clone();
    let close_slot_cb = close_token_slot.clone();
    let flag_close = in_size_move;
    let close_block = RcBlock::new(move |_notif: NonNull<NSNotification>| {
        flag_close.store(false, Ordering::Release);
        let nc = NSNotificationCenter::defaultCenter();
        if let Some((t1, t2)) = tokens_for_close.borrow_mut().take() {
            unsafe {
                nc.removeObserver(&*(Retained::as_ptr(&t1).cast::<AnyObject>()));
                nc.removeObserver(&*(Retained::as_ptr(&t2).cast::<AnyObject>()));
            }
        }
        if let Some(tc) = close_slot_cb.borrow_mut().take() {
            unsafe {
                nc.removeObserver(&*(Retained::as_ptr(&tc).cast::<AnyObject>()));
            }
        }
    });
    let close_token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWindowWillCloseNotification),
            Some(win_obj),
            None,
            &close_block,
        )
    };
    *close_token_slot.borrow_mut() = Some(close_token);
    let _ = (mtm, win);
}

// --- Clipboard & Safe URL Opener ---

pub fn write_clipboard_text(
    _raw_handle: Option<isize>,
    text: &str,
    exclude_from_history: bool,
) -> Result<(), PlatformError> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    let ok = pb.setString_forType(&ns_text, unsafe { NSPasteboardTypeString });
    if !ok {
        return Err(PlatformError::Os {
            op: "NSPasteboard::setString_forType",
            detail: "failed to write string to pasteboard".to_owned(),
        });
    }
    if exclude_from_history {
        let empty = NSData::new();
        let _ = pb.setData_forType(Some(&empty), ns_string!("org.nspasteboard.TransientType"));
        let _ = pb.setData_forType(Some(&empty), ns_string!("org.nspasteboard.ConcealedType"));
    }
    Ok(())
}

pub fn open_url_safe(url: &str) -> bool {
    if !is_allowed_external_url(url) {
        return false;
    }
    let ns_str = NSString::from_str(url.trim());
    let Some(ns_url) = NSURL::URLWithString(&ns_str) else {
        return false;
    };
    NSWorkspace::sharedWorkspace().openURL(&ns_url)
}

// --- Native SMAppService (macOS 13+) + LaunchAgent Fallback Startup Registrar ---

const SM_APP_SERVICE_STATUS_NOT_REGISTERED: isize = 0;
const SM_APP_SERVICE_STATUS_ENABLED: isize = 1;
const SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL: isize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacLoginItemStatus {
    NotRegistered,
    Enabled,
    RequiresApproval,
    Unavailable,
}

static SERVICE_MANAGEMENT_LOADED: OnceLock<bool> = OnceLock::new();

fn sm_app_service_class() -> Option<&'static objc2::runtime::AnyClass> {
    let _ = SERVICE_MANAGEMENT_LOADED.get_or_init(|| {
        let handle = unsafe {
            libc::dlopen(
                c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement"
                    .as_ptr(),
                libc::RTLD_LAZY,
            )
        };
        !handle.is_null()
    });
    objc2::runtime::AnyClass::get(c"SMAppService")
}

fn is_bundled_app_exe(exe_path: &Path) -> bool {
    exe_path
        .to_str()
        .is_some_and(|s| s.contains(".app/Contents/MacOS/"))
}

pub fn sm_main_app_status() -> MacLoginItemStatus {
    let Some(cls) = sm_app_service_class() else {
        return MacLoginItemStatus::Unavailable;
    };
    objc2::rc::autoreleasepool(|_| unsafe {
        let svc: *mut AnyObject = msg_send![cls, mainAppService];
        if svc.is_null() {
            return MacLoginItemStatus::Unavailable;
        }
        let status: isize = msg_send![svc, status];
        match status {
            SM_APP_SERVICE_STATUS_ENABLED => MacLoginItemStatus::Enabled,
            SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL => MacLoginItemStatus::RequiresApproval,
            SM_APP_SERVICE_STATUS_NOT_REGISTERED => MacLoginItemStatus::NotRegistered,
            _ => MacLoginItemStatus::NotRegistered,
        }
    })
}

fn sm_open_login_items() -> bool {
    let Some(cls) = sm_app_service_class() else {
        return false;
    };
    objc2::rc::autoreleasepool(|_| unsafe {
        let responds: bool = msg_send![cls, respondsToSelector: sel!(openSystemSettingsLoginItems)];
        if responds {
            let _: () = msg_send![cls, openSystemSettingsLoginItems];
            return true;
        }
        false
    })
}

fn sm_set_main_app_enabled(enabled: bool) -> Result<MacLoginItemStatus, PlatformError> {
    let Some(cls) = sm_app_service_class() else {
        return Ok(MacLoginItemStatus::Unavailable);
    };
    objc2::rc::autoreleasepool(|_| unsafe {
        let svc: *mut AnyObject = msg_send![cls, mainAppService];
        if svc.is_null() {
            return Ok(MacLoginItemStatus::Unavailable);
        }
        let current: isize = msg_send![svc, status];
        if enabled {
            if current == SM_APP_SERVICE_STATUS_ENABLED {
                return Ok(MacLoginItemStatus::Enabled);
            }
            if current == SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL {
                let _ = sm_open_login_items();
                return Ok(MacLoginItemStatus::RequiresApproval);
            }
            let mut err: *mut AnyObject = ptr::null_mut();
            let ok: bool = msg_send![svc, registerAndReturnError: &mut err];
            let after: isize = msg_send![svc, status];
            if after == SM_APP_SERVICE_STATUS_ENABLED {
                return Ok(MacLoginItemStatus::Enabled);
            }
            if after == SM_APP_SERVICE_STATUS_REQUIRES_APPROVAL {
                let _ = sm_open_login_items();
                return Ok(MacLoginItemStatus::RequiresApproval);
            }
            if ok {
                return Ok(MacLoginItemStatus::Enabled);
            }
            let detail = if !err.is_null() {
                let desc: Option<Retained<NSString>> = msg_send![err, localizedDescription];
                desc.map(|s| s.to_string())
                    .unwrap_or_else(|| "SMAppService registration failed".to_owned())
            } else {
                "SMAppService registration failed".to_owned()
            };
            Err(PlatformError::Os {
                op: "SMAppService::register",
                detail,
            })
        } else {
            if current == SM_APP_SERVICE_STATUS_NOT_REGISTERED {
                return Ok(MacLoginItemStatus::NotRegistered);
            }
            let mut err: *mut AnyObject = ptr::null_mut();
            let ok: bool = msg_send![svc, unregisterAndReturnError: &mut err];
            let after: isize = msg_send![svc, status];
            if ok || after == SM_APP_SERVICE_STATUS_NOT_REGISTERED {
                return Ok(MacLoginItemStatus::NotRegistered);
            }
            let detail = if !err.is_null() {
                let desc: Option<Retained<NSString>> = msg_send![err, localizedDescription];
                desc.map(|s| s.to_string())
                    .unwrap_or_else(|| "SMAppService unregister failed".to_owned())
            } else {
                "SMAppService unregister failed".to_owned()
            };
            Err(PlatformError::Os {
                op: "SMAppService::unregister",
                detail,
            })
        }
    })
}

/// Returns `true` when macOS launched the app as a Login Item (`keyAELaunchedAsLogInItem`).
pub fn launched_as_login_item() -> bool {
    let Some(cls) = objc2::runtime::AnyClass::get(c"NSAppleEventManager") else {
        return false;
    };
    const KEY_AE_PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
    const KEY_AE_LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
    objc2::rc::autoreleasepool(|_| unsafe {
        let mgr: *mut AnyObject = msg_send![cls, sharedAppleEventManager];
        if mgr.is_null() {
            return false;
        }
        let ev: *mut AnyObject = msg_send![mgr, currentAppleEvent];
        if ev.is_null() {
            return false;
        }
        let desc: *mut AnyObject = msg_send![ev, paramDescriptorForKeyword: KEY_AE_PROP_DATA];
        if desc.is_null() {
            return false;
        }
        let code: u32 = msg_send![desc, enumCodeValue];
        code == KEY_AE_LAUNCHED_AS_LOGIN_ITEM
    })
}

pub struct MacStartupRegistrar {
    agents_dir: Option<PathBuf>,
    label: String,
}

impl Default for MacStartupRegistrar {
    fn default() -> Self {
        Self {
            agents_dir: None,
            label: LAUNCH_AGENT_LABEL.to_owned(),
        }
    }
}

impl MacStartupRegistrar {
    pub fn with_dir_for_test(dir: PathBuf, label: impl Into<String>) -> Self {
        Self {
            agents_dir: Some(dir),
            label: label.into(),
        }
    }

    fn resolve_agents_dir(&self) -> Result<PathBuf, PlatformError> {
        if let Some(dir) = &self.agents_dir {
            return Ok(dir.clone());
        }
        user_home_dir()
            .map(|h| h.join("Library").join("LaunchAgents"))
            .ok_or_else(|| PlatformError::Os {
                op: "resolve_launch_agents_dir",
                detail: "could not resolve user home directory".to_owned(),
            })
    }

    fn plist_path(&self) -> Result<PathBuf, PlatformError> {
        Ok(self
            .resolve_agents_dir()?
            .join(format!("{}.plist", self.label)))
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

pub fn render_launch_agent_plist(label: &str, exe_path: &Path) -> Result<String, PlatformError> {
    let raw = exe_path.to_str().ok_or_else(|| PlatformError::Os {
        op: "render_launch_agent_plist",
        detail: "executable path is not valid UTF-8".to_owned(),
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err(PlatformError::Os {
            op: "render_launch_agent_plist",
            detail: "executable path contains invalid characters".to_owned(),
        });
    }
    let esc_label = xml_escape(label);
    let esc_exe = xml_escape(trimmed);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{esc_label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{esc_exe}</string>
        <string>--start-hidden</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>{esc_label}</string>
    </array>
</dict>
</plist>
"#
    ))
}

impl StartupRegistrar for MacStartupRegistrar {
    fn is_enabled(&self, expected_exe: &Path) -> Result<bool, PlatformError> {
        if self.agents_dir.is_none() && is_bundled_app_exe(expected_exe) {
            match sm_main_app_status() {
                MacLoginItemStatus::Enabled => return Ok(true),
                MacLoginItemStatus::NotRegistered | MacLoginItemStatus::RequiresApproval => {
                    return Ok(false);
                }
                MacLoginItemStatus::Unavailable => {}
            }
        }
        let path = self.plist_path()?;
        if !path.is_file() {
            return Ok(false);
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            return Ok(false);
        };
        let Ok(expected) = render_launch_agent_plist(&self.label, expected_exe) else {
            return Ok(false);
        };
        if contents == expected {
            return Ok(true);
        }
        // Tolerate whitespace differences while ensuring exe path & --start-hidden match.
        let Some(exe_str) = expected_exe.to_str() else {
            return Ok(false);
        };
        let esc_exe = format!("<string>{}</string>", xml_escape(exe_str.trim()));
        Ok(contents.contains(&esc_exe) && contents.contains("<string>--start-hidden</string>"))
    }

    fn set_enabled(&self, enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
        if self.agents_dir.is_none() && is_bundled_app_exe(exe_path) {
            // Clean up any legacy LaunchAgent plist so macOS only tracks the native Login Item.
            if let Ok(legacy_path) = self.plist_path() {
                let _ = fs::remove_file(legacy_path);
            }
            match sm_set_main_app_enabled(enabled)? {
                MacLoginItemStatus::Unavailable => {}
                _ => return Ok(()),
            }
        }
        let dir = self.resolve_agents_dir()?;
        let path = dir.join(format!("{}.plist", self.label));
        if !enabled {
            match fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => {
                    return Err(PlatformError::Os {
                        op: "remove_launch_agent",
                        detail: e.to_string(),
                    });
                }
            }
        }

        fs::create_dir_all(&dir).map_err(|e| PlatformError::Os {
            op: "create_launch_agents_dir",
            detail: e.to_string(),
        })?;
        let plist = render_launch_agent_plist(&self.label, exe_path)?;
        let tmp_path = dir.join(format!("{}.plist.tmp.{}", self.label, std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&tmp_path)
            .map_err(|e| PlatformError::Os {
                op: "write_launch_agent_tmp",
                detail: e.to_string(),
            })?;
        f.write_all(plist.as_bytes())
            .map_err(|e| PlatformError::Os {
                op: "write_launch_agent_tmp",
                detail: e.to_string(),
            })?;
        let _ = f.sync_all();
        drop(f);
        fs::rename(&tmp_path, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            PlatformError::Os {
                op: "rename_launch_agent",
                detail: e.to_string(),
            }
        })?;
        Ok(())
    }
}

/// Ensures `NSArray` import is used cleanly across AppKit helpers.
#[allow(dead_code)]
fn _keep_nsarray_linked(_a: &NSArray<NSString>) {}
