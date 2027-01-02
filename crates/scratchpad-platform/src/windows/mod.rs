use crate::{
    AccessibilitySettings, HotkeyEvent, HotkeySpec, LogicalSize, MIN_POPUP_HEIGHT_LOGICAL,
    MIN_POPUP_WIDTH_LOGICAL, PhysicalRect, PlatformError, ProcessMemorySnapshot, ResizeCommitEvent,
    ResizeEdge, ResizeHit, StartupRegistrar, VisibilityState, WindowAnchor, WindowController,
    clamp_drag_monitor_rect, clamp_manual_monitor_rect, clamp_resize_monitor_rect,
    compute_clamped_monitor_rect, compute_resize_hit_test, format_startup_command,
    is_allowed_external_url, startup_command_matches_exe,
};
use async_channel::{Receiver, Sender};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_HOTKEY_ALREADY_REGISTERED,
    FILETIME, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT,
    WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_SHELL, DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType, WriteFile};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole, GetStdHandle, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetProcessTimes, OpenMutexW, OpenProcess, PROCESS_SYNCHRONIZE,
    SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, IVirtualDesktopManager, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass, SetWindowSubclass,
    Shell_NotifyIconW, ShellExecuteW, VirtualDesktopManager,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, BringWindowToTop, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowExW,
    GWL_STYLE, GWLP_USERDATA, GetCaretBlinkTime, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HICON, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    HWND_NOTOPMOST, HWND_TOPMOST, IDI_APPLICATION, IMAGE_ICON, IsIconic, IsWindow, IsWindowVisible,
    LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, MINMAXINFO, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXDOUBLECLK, SM_CXSMICON, SM_CXVIRTUALSCREEN,
    SM_CYDOUBLECLK, SM_CYSMICON, SM_CYVIRTUALSCREEN, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_ENDSESSION, WM_ENTERSIZEMOVE,
    WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_HOTKEY, WM_KILLFOCUS, WM_LBUTTONUP, WM_NCCALCSIZE,
    WM_NCDESTROY, WM_NCHITTEST, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_SIZING, WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP,
    WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{PCWSTR, w};

const HOTKEY_WINDOW_CLASS: PCWSTR = w!("Scratchpad.HotkeyMessageWindow.v1");
const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\Scratchpad.InstantWidget.SingleInstance.v1");
const HOTKEY_ID: i32 = 0x4A1B; // Inside safe 0x0000..=0xBFFF application range
const TRAY_ICON_ID: u32 = 1;
const APP_ICON_RES_ID: usize = 1;
const TRAY_ICON_DARK_RES_ID: usize = 2; // White Fluent glyph for dark Windows taskbar
const TRAY_ICON_LIGHT_RES_ID: usize = 3; // Obsidian Fluent glyph for light Windows taskbar
const WM_APP_SUMMON: u32 = WM_APP + 1;
const WM_APP_REBIND: u32 = WM_APP + 2;
const WM_APP_TRAY: u32 = WM_APP + 3;
const WM_APP_REMOVE_TRAY: u32 = WM_APP + 4;
pub const WM_APP_QUIT: u32 = WM_APP + 5;
const WM_APP_NOTIFY: u32 = WM_APP + 6;
const MENU_CMD_SUMMON: usize = 1001;
const MENU_CMD_SETTINGS: usize = 1002;
const MENU_CMD_QUIT: usize = 1003;
const CF_UNICODETEXT_FMT: u32 = 13;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1; // NIN_SELECT | NINF_KEY

/// Must be called as the very first statement in `main()` before GPUI / COM / DirectWrite init.
pub fn init_process_windows() {
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

/// Writes CLI output in both console and `windows_subsystem = "windows"` builds.
pub fn write_cli_stdout(text: &str) {
    let bytes = text.as_bytes();
    unsafe {
        if let Ok(handle) = GetStdHandle(STD_OUTPUT_HANDLE)
            && !handle.is_invalid()
            && !handle.0.is_null()
            && GetFileType(handle) != FILE_TYPE_UNKNOWN
        {
            let mut written = 0u32;
            let _ = WriteFile(handle, Some(bytes), Some(&mut written), None);
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            if let Ok(mut con) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                use std::io::Write;
                let _ = con.write_all(bytes);
                let _ = con.flush();
            }
            let _ = FreeConsole();
        }
    }
}

/// Signals a running Scratchpad instance to flush WAL/settings and exit cleanly.
/// Returns `true` if no instance is running or the instance exited within `timeout`.
pub fn request_running_instance_quit(timeout: Duration) -> bool {
    request_named_instance_quit(SINGLE_INSTANCE_MUTEX, HOTKEY_WINDOW_CLASS, timeout)
}

pub fn request_named_instance_quit(
    mutex_name: PCWSTR,
    window_class: PCWSTR,
    timeout: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    let mutex = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, mutex_name) };
    let Ok(mhandle) = mutex else {
        return unsafe { GetLastError() == ERROR_FILE_NOT_FOUND };
    };
    unsafe {
        let _ = CloseHandle(mhandle);
    }

    let mut posted = false;
    let mut proc_handle: Option<HANDLE> = None;
    while std::time::Instant::now() < deadline {
        if !posted {
            unsafe {
                if let Ok(hwnd) = FindWindowExW(None, None, window_class, None)
                    && !hwnd.0.is_null()
                {
                    let mut pid = 0u32;
                    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0
                        && let Ok(ph) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)
                    {
                        proc_handle = Some(ph);
                    }
                    let _ = PostMessageW(Some(hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
                    posted = true;
                }
            }
        }
        if let Some(ph) = proc_handle {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let wait_ms = remaining.as_millis().min(u32::MAX as u128) as u32;
            let res = unsafe { WaitForSingleObject(ph, wait_ms) };
            unsafe {
                let _ = CloseHandle(ph);
            }
            return res == WAIT_OBJECT_0;
        }
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, mutex_name) } {
            Ok(h) => unsafe {
                let _ = CloseHandle(h);
            },
            Err(_) if unsafe { GetLastError() == ERROR_FILE_NOT_FOUND } => return true,
            Err(_) => return false,
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

pub fn qpc_now() -> i64 {
    let mut v = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    v
}

pub fn qpc_frequency() -> f64 {
    static FREQ: OnceLock<f64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut f = 1i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f as f64
    })
}

pub fn qpc_elapsed_ms(start_qpc: i64, end_qpc: i64) -> f64 {
    (end_qpc - start_qpc) as f64 * 1000.0 / qpc_frequency()
}

pub fn process_memory_snapshot() -> ProcessMemorySnapshot {
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            pmc.cb,
        );
    }
    ProcessMemorySnapshot {
        working_set_bytes: pmc.WorkingSetSize,
        private_bytes: pmc.PrivateUsage,
    }
}

pub fn process_cpu_ms() -> f64 {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
    }
    let to_u64 = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    (to_u64(k) + to_u64(u)) as f64 / 10_000.0
}

pub fn query_accessibility_settings() -> AccessibilitySettings {
    let mut high_contrast = false;
    let mut hc = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        if SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&mut hc as *mut HIGHCONTRASTW).cast()),
            Default::default(),
        )
        .is_ok()
        {
            high_contrast = (hc.dwFlags & HCF_HIGHCONTRASTON) != Default::default();
        }
    }

    let mut animations_enabled: i32 = 1;
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut animations_enabled as *mut i32).cast()),
            Default::default(),
        );
    }

    let blink = unsafe { GetCaretBlinkTime() };
    let caret_blink_ms = if blink == u32::MAX || blink == 0 {
        None
    } else {
        Some(blink)
    };

    AccessibilitySettings {
        high_contrast,
        reduced_motion: animations_enabled == 0,
        caret_blink_ms,
    }
}

/// Single-instance guard backed by a `Local\` namespace Win32 mutex.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    AlreadyRunningNotified,
}

impl SingleInstanceGuard {
    pub fn acquire_or_notify() -> Result<SingleInstanceOutcome, PlatformError> {
        Self::acquire_named(SINGLE_INSTANCE_MUTEX, Some(HOTKEY_WINDOW_CLASS))
    }

    pub fn acquire_named(
        mutex_name: PCWSTR,
        notify_window_class: Option<PCWSTR>,
    ) -> Result<SingleInstanceOutcome, PlatformError> {
        let handle =
            unsafe { CreateMutexW(None, false, mutex_name) }.map_err(|e| PlatformError::Os {
                op: "CreateMutexW",
                detail: e.to_string(),
            })?;
        let already = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        if already {
            unsafe {
                let _ = CloseHandle(handle);
            }
            if let Some(class) = notify_window_class {
                notify_existing_instance(class);
            }
            return Ok(SingleInstanceOutcome::AlreadyRunningNotified);
        }
        Ok(SingleInstanceOutcome::Primary(Self { handle }))
    }
}

fn notify_existing_instance(class_name: PCWSTR) {
    unsafe {
        if let Ok(hwnd) = FindWindowExW(None, None, class_name, None)
            && !hwnd.0.is_null()
        {
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            let _ = PostMessageW(Some(hwnd), WM_APP_SUMMON, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayStatsSnapshot {
    pub active_owned_hicons: usize,
    pub register_calls: usize,
    pub remove_calls: usize,
    pub icon_registered: bool,
}

#[derive(Default)]
struct TrayStats {
    active_owned_hicons: AtomicUsize,
    register_calls: AtomicUsize,
    remove_calls: AtomicUsize,
    icon_registered: AtomicBool,
}

impl TrayStats {
    fn snapshot(&self) -> TrayStatsSnapshot {
        TrayStatsSnapshot {
            active_owned_hicons: self.active_owned_hicons.load(Ordering::Acquire),
            register_calls: self.register_calls.load(Ordering::Acquire),
            remove_calls: self.remove_calls.load(Ordering::Acquire),
            icon_registered: self.icon_registered.load(Ordering::Acquire),
        }
    }
}

/// Dedicated Win32 OS thread owning a hidden top-level `WS_EX_TOOLWINDOW` message window
/// for global `RegisterHotKey`, `Shell_NotifyIconW` (`NOTIFYICON_VERSION_4`) tray icon,
/// `TaskbarCreated` broadcast recovery, `WM_DPICHANGED` icon reload, and `WM_ENDSESSION` cleanup.
/// (`HWND_MESSAGE` cannot receive `TaskbarCreated` or `WM_ENDSESSION` broadcasts.)
pub struct HotkeyService {
    msg_hwnd: Arc<AtomicIsize>,
    rx: Receiver<HotkeyEvent>,
    tray_stats: Arc<TrayStats>,
    pending_balloon: Arc<std::sync::Mutex<Option<(String, String)>>>,
    thread: Option<JoinHandle<()>>,
}

struct HotkeyWndState {
    tx: Sender<HotkeyEvent>,
    current_spec: HotkeySpec,
    tray_enabled: bool,
    tray_icon_active: bool,
    tray_hicon: HICON,
    owns_hicon: bool,
    msg_hwnd_slot: Arc<AtomicIsize>,
    taskbar_created_msg: u32,
    tray_stats: Arc<TrayStats>,
    pending_balloon: Arc<std::sync::Mutex<Option<(String, String)>>>,
}

/// Returns `true` when Windows is configured with a light taskbar (`SystemUsesLightTheme == 1`).
/// Defaults to `false` (dark taskbar -> light tray glyph) if the registry key is absent.
fn is_windows_taskbar_light_theme() -> bool {
    unsafe {
        let mut key = HKEY::default();
        let open_res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            Some(0),
            KEY_QUERY_VALUE,
            &mut key,
        );
        if open_res.is_err() {
            return false;
        }
        let mut value: u32 = 0;
        let mut byte_len = std::mem::size_of::<u32>() as u32;
        let mut val_type = REG_DWORD;
        let query_res = RegQueryValueExW(
            key,
            w!("SystemUsesLightTheme"),
            None,
            Some(&mut val_type),
            Some(std::ptr::from_mut(&mut value).cast()),
            Some(&mut byte_len),
        );
        let _ = RegCloseKey(key);
        query_res.is_ok() && val_type == REG_DWORD && value != 0
    }
}

impl HotkeyWndState {
    fn load_dpi_icon(hwnd: HWND, dpi_override: Option<u32>) -> (HICON, bool) {
        unsafe {
            let dpi = dpi_override
                .filter(|&d| d > 0)
                .unwrap_or_else(|| GetDpiForWindow(hwnd));
            let cx = if dpi > 0 {
                GetSystemMetricsForDpi(SM_CXSMICON, dpi)
            } else {
                GetSystemMetrics(SM_CXSMICON)
            }
            .max(16);
            let cy = if dpi > 0 {
                GetSystemMetricsForDpi(SM_CYSMICON, dpi)
            } else {
                GetSystemMetrics(SM_CYSMICON)
            }
            .max(16);

            if let Ok(hinst) = GetModuleHandleW(None) {
                let preferred_res = if is_windows_taskbar_light_theme() {
                    TRAY_ICON_LIGHT_RES_ID
                } else {
                    TRAY_ICON_DARK_RES_ID
                };
                for res_id in [preferred_res, APP_ICON_RES_ID] {
                    if let Ok(handle) = LoadImageW(
                        Some(hinst.into()),
                        PCWSTR(res_id as _),
                        IMAGE_ICON,
                        cx,
                        cy,
                        Default::default(),
                    ) && !handle.is_invalid()
                    {
                        return (HICON(handle.0), true);
                    }
                }
            }
            let fallback = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
            (fallback, false)
        }
    }

    fn destroy_icon_pair(&self, icon: HICON, owns: bool) {
        if !icon.is_invalid() && owns {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            self.tray_stats
                .active_owned_hicons
                .fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn destroy_current_icon(&mut self) {
        let icon = self.tray_hicon;
        let owns = self.owns_hicon;
        self.tray_hicon = HICON::default();
        self.owns_hicon = false;
        self.destroy_icon_pair(icon, owns);
    }

    fn make_nid(&self, hwnd: HWND) -> NOTIFYICONDATAW {
        let mut tip = [0u16; 128];
        let label = "Scratchpad (Ctrl+Alt+Space)";
        for (i, u) in label.encode_utf16().take(127).enumerate() {
            tip[i] = u;
        }
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.tray_hicon,
            szTip: tip,
            Anonymous: windows::Win32::UI::Shell::NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        }
    }

    fn show_balloon(&self, hwnd: HWND, title: &str, body: &str) {
        if !self.tray_enabled || !self.tray_icon_active {
            return;
        }
        let mut nid = self.make_nid(hwnd);
        nid.uFlags |= NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        write_utf16_bounded(&mut nid.szInfoTitle, title);
        write_utf16_bounded(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn register_or_refresh_tray(
        &mut self,
        hwnd: HWND,
        reload_icon: bool,
        dpi_override: Option<u32>,
    ) {
        if !self.tray_enabled {
            return;
        }
        let mut old_icon: Option<(HICON, bool)> = None;
        if reload_icon || self.tray_hicon.is_invalid() {
            let (icon, owns) = Self::load_dpi_icon(hwnd, dpi_override);
            if owns {
                self.tray_stats
                    .active_owned_hicons
                    .fetch_add(1, Ordering::AcqRel);
            }
            if !self.tray_hicon.is_invalid() {
                old_icon = Some((self.tray_hicon, self.owns_hicon));
            }
            self.tray_hicon = icon;
            self.owns_hicon = owns;
        }
        let nid = self.make_nid(hwnd);
        let registered = unsafe {
            // Try modify first so repeated TaskbarCreated events never create duplicates.
            let updated = self.tray_icon_active && Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool();
            if updated {
                true
            } else {
                let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
                if added {
                    let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
                }
                added
            }
        };
        if let Some((prev, prev_owns)) = old_icon {
            self.destroy_icon_pair(prev, prev_owns);
        }
        self.tray_icon_active = registered;
        self.tray_stats
            .icon_registered
            .store(registered, Ordering::Release);
        if registered {
            self.tray_stats
                .register_calls
                .fetch_add(1, Ordering::AcqRel);
        }
    }

    fn remove_tray(&mut self, hwnd: HWND) {
        if self.tray_icon_active {
            let nid = self.make_nid(hwnd);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.tray_icon_active = false;
            self.tray_stats.remove_calls.fetch_add(1, Ordering::AcqRel);
            self.tray_stats
                .icon_registered
                .store(false, Ordering::Release);
        }
        self.destroy_current_icon();
    }

    fn show_tray_context_menu(&self, hwnd: HWND) {
        unsafe {
            // Capture prior foreground BEFORE SetForegroundWindow steals focus for TrackPopupMenuEx.
            let prev_fg = GetForegroundWindow().0 as isize;
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_SUMMON, w!("Toggle Scratchpad"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_SETTINGS, w!("Settings (Ctrl+,)"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_QUIT, w!("Quit"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                MENU_CMD_SUMMON => {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = self.tx.try_send(HotkeyEvent::Toggle {
                        prev_foreground: prev_fg,
                        qpc_at_trigger: qpc_now(),
                    });
                }
                MENU_CMD_SETTINGS => {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = self.tx.try_send(HotkeyEvent::OpenSettings);
                }
                MENU_CMD_QUIT => {
                    let _ = self.tx.try_send(HotkeyEvent::QuitApp);
                }
                _ => {}
            }
        }
    }
}

impl HotkeyService {
    pub fn start(spec: HotkeySpec) -> Result<Self, PlatformError> {
        Self::start_with_options(spec, HOTKEY_WINDOW_CLASS, true)
    }

    pub fn start_with_class(spec: HotkeySpec, class_name: PCWSTR) -> Result<Self, PlatformError> {
        Self::start_with_options(spec, class_name, false)
    }

    pub fn start_with_options(
        spec: HotkeySpec,
        class_name: PCWSTR,
        enable_tray: bool,
    ) -> Result<Self, PlatformError> {
        if spec.is_reserved_windows_hotkey() {
            return Err(PlatformError::ReservedHotkey {
                spec: spec.display_label(),
            });
        }

        let (tx, rx) = async_channel::bounded(16);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<isize, PlatformError>>();
        let msg_hwnd = Arc::new(AtomicIsize::new(0));
        let hwnd_clone = msg_hwnd.clone();
        let tray_stats = Arc::new(TrayStats::default());
        let stats_clone = tray_stats.clone();
        let pending_balloon: Arc<std::sync::Mutex<Option<(String, String)>>> =
            Arc::new(std::sync::Mutex::new(None));
        let balloon_clone = pending_balloon.clone();
        // Encode class name to owned UTF-16 so it can cross thread boundary cleanly.
        let class_u16: Vec<u16> = unsafe {
            let mut len = 0;
            while *class_name.0.add(len) != 0 {
                len += 1;
            }
            std::slice::from_raw_parts(class_name.0, len + 1).to_vec()
        };

        let thread = std::thread::Builder::new()
            .name("ScratchpadHotkeyThread".to_owned())
            .spawn(move || {
                run_hotkey_thread(
                    spec,
                    class_u16,
                    enable_tray,
                    tx,
                    stats_clone,
                    balloon_clone,
                    init_tx,
                    hwnd_clone,
                );
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn_hotkey_thread",
                detail: e.to_string(),
            })?;

        match init_rx.recv() {
            Ok(Ok(_hwnd)) => Ok(Self {
                msg_hwnd,
                rx,
                tray_stats,
                pending_balloon,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(PlatformError::Os {
                    op: "hotkey_init_channel",
                    detail: "hotkey thread exited before initialization".to_owned(),
                })
            }
        }
    }

    pub fn receiver(&self) -> Receiver<HotkeyEvent> {
        self.rx.clone()
    }

    pub fn raw_hwnd(&self) -> isize {
        self.msg_hwnd.load(Ordering::Acquire)
    }

    pub fn tray_stats(&self) -> TrayStatsSnapshot {
        self.tray_stats.snapshot()
    }

    /// Synchronously removes the tray icon and destroys any owned `HICON`.
    /// Must be called from `on_app_quit` because GPUI's `WM_ENDSESSION` calls `std::process::exit(0)`.
    pub fn remove_tray_icon(&self) {
        let raw = self.msg_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let mut result: usize = 0;
            unsafe {
                let _ = SendMessageTimeoutW(
                    HWND(raw as *mut _),
                    WM_APP_REMOVE_TRAY,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    500,
                    Some(&mut result),
                );
            }
        }
    }

    /// Displays a non-focus-stealing tray balloon notification (`NIF_INFO`).
    pub fn show_tray_notification(&self, title: &str, body: &str) {
        let raw = self.msg_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        if let Ok(mut slot) = self.pending_balloon.lock() {
            *slot = Some((title.to_owned(), body.to_owned()));
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut _)),
                WM_APP_NOTIFY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    pub fn rebind(&self, new_spec: HotkeySpec) -> Result<(), PlatformError> {
        if new_spec.is_reserved_windows_hotkey() {
            return Err(PlatformError::ReservedHotkey {
                spec: new_spec.display_label(),
            });
        }
        let raw = self.msg_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return Err(PlatformError::Os {
                op: "rebind",
                detail: "hotkey thread not running".to_owned(),
            });
        }
        let mods = to_win_modifiers(new_spec).0 as usize;
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut _)),
                WM_APP_REBIND,
                WPARAM(mods),
                LPARAM(new_spec.vk as isize),
            );
        }
        Ok(())
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        let raw = self.msg_hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn to_win_modifiers(spec: HotkeySpec) -> HOT_KEY_MODIFIERS {
    let mut mods = MOD_NOREPEAT;
    if spec.modifiers.ctrl {
        mods |= MOD_CONTROL;
    }
    if spec.modifiers.alt {
        mods |= MOD_ALT;
    }
    if spec.modifiers.shift {
        mods |= MOD_SHIFT;
    }
    if spec.modifiers.win {
        mods |= MOD_WIN;
    }
    mods
}

fn write_utf16_bounded(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let max_units = dst.len().saturating_sub(1);
    let mut pos = 0usize;
    for ch in text.chars() {
        let mut enc = [0u16; 2];
        let units = ch.encode_utf16(&mut enc);
        if pos + units.len() > max_units {
            break;
        }
        dst[pos..pos + units.len()].copy_from_slice(units);
        pos += units.len();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_hotkey_thread(
    spec: HotkeySpec,
    class_u16: Vec<u16>,
    enable_tray: bool,
    tx: Sender<HotkeyEvent>,
    tray_stats: Arc<TrayStats>,
    pending_balloon: Arc<std::sync::Mutex<Option<(String, String)>>>,
    init_tx: std::sync::mpsc::Sender<Result<isize, PlatformError>>,
    msg_hwnd_slot: Arc<AtomicIsize>,
) {
    unsafe {
        let hinst = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(e) => {
                let _ = init_tx.send(Err(PlatformError::Os {
                    op: "GetModuleHandleW",
                    detail: e.to_string(),
                }));
                return;
            }
        };

        let wc = WNDCLASSW {
            lpfnWndProc: Some(hotkey_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_u16.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // Hidden top-level WS_EX_TOOLWINDOW (not HWND_MESSAGE) so we receive
        // broadcast TaskbarCreated (Explorer restart) and WM_ENDSESSION messages.
        let hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_u16.as_ptr()),
            w!("Scratchpad Message Host"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = init_tx.send(Err(PlatformError::Os {
                    op: "CreateWindowExW(hidden host)",
                    detail: e.to_string(),
                }));
                return;
            }
        };

        if let Err(e) = RegisterHotKey(Some(hwnd), HOTKEY_ID, to_win_modifiers(spec), spec.vk) {
            let last = GetLastError();
            let _ = DestroyWindow(hwnd);
            if last == ERROR_HOTKEY_ALREADY_REGISTERED {
                let _ = init_tx.send(Err(PlatformError::HotkeyAlreadyRegistered {
                    spec: spec.display_label(),
                }));
            } else {
                let _ = init_tx.send(Err(PlatformError::Os {
                    op: "RegisterHotKey",
                    detail: e.to_string(),
                }));
            }
            return;
        }

        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let state = Box::new(HotkeyWndState {
            tx,
            current_spec: spec,
            tray_enabled: enable_tray,
            tray_icon_active: false,
            tray_hicon: HICON::default(),
            owns_hicon: false,
            msg_hwnd_slot: msg_hwnd_slot.clone(),
            taskbar_created_msg,
            tray_stats,
            pending_balloon,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HotkeyWndState;
        (*ptr).register_or_refresh_tray(hwnd, true, None);
        msg_hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
        let _ = init_tx.send(Ok(hwnd.0 as isize));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        msg_hwnd_slot.store(0, Ordering::Release);
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HotkeyWndState;
        if !ptr.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let mut st = Box::from_raw(ptr);
            st.remove_tray(hwnd);
            drop(st);
        }
    }
}

unsafe extern "system" fn hotkey_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HotkeyWndState };
    if !ptr.is_null() {
        let tb_msg = unsafe { (*ptr).taskbar_created_msg };
        if tb_msg != 0 && msg == tb_msg {
            unsafe { (*ptr).register_or_refresh_tray(hwnd, true, None) };
            return LRESULT(0);
        }
    }

    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
            let qpc = qpc_now();
            unsafe {
                let prev_fg = GetForegroundWindow().0 as isize;
                let _ = AllowSetForegroundWindow(std::process::id());
                if !ptr.is_null() {
                    let _ = (*ptr).tx.try_send(HotkeyEvent::Toggle {
                        prev_foreground: prev_fg,
                        qpc_at_trigger: qpc,
                    });
                }
            }
            LRESULT(0)
        }
        WM_APP_SUMMON => {
            let qpc = qpc_now();
            unsafe {
                let prev_fg = GetForegroundWindow().0 as isize;
                if !ptr.is_null() {
                    let _ = (*ptr).tx.try_send(HotkeyEvent::SummonFromSecondInstance {
                        prev_foreground: prev_fg,
                        qpc_at_trigger: qpc,
                    });
                }
            }
            LRESULT(0)
        }
        WM_APP_TRAY if !ptr.is_null() => {
            // Under NOTIFYICON_VERSION_4, LOWORD(lParam) is the tray event message.
            let tray_evt = (lparam.0 as usize & 0xFFFF) as u32;
            match tray_evt {
                x if x == WM_LBUTTONUP || x == NIN_SELECT || x == NIN_KEYSELECT => unsafe {
                    let prev_fg = GetForegroundWindow().0 as isize;
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = (*ptr).tx.try_send(HotkeyEvent::Toggle {
                        prev_foreground: prev_fg,
                        qpc_at_trigger: qpc_now(),
                    });
                },
                x if x == WM_CONTEXTMENU || x == WM_RBUTTONUP => unsafe {
                    (*ptr).show_tray_context_menu(hwnd);
                },
                x if x == NIN_BALLOONUSERCLICK => unsafe {
                    let _ = AllowSetForegroundWindow(std::process::id());
                    let _ = (*ptr).tx.try_send(HotkeyEvent::OpenSettings);
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_NOTIFY if !ptr.is_null() => {
            let msg = unsafe {
                (*ptr)
                    .pending_balloon
                    .lock()
                    .ok()
                    .and_then(|mut s| s.take())
            };
            if let Some((title, body)) = msg {
                unsafe { (*ptr).show_balloon(hwnd, &title, &body) };
            }
            LRESULT(0)
        }
        WM_APP_REMOVE_TRAY => {
            if !ptr.is_null() {
                unsafe { (*ptr).remove_tray(hwnd) };
            }
            LRESULT(0)
        }
        WM_APP_QUIT => {
            if !ptr.is_null() {
                unsafe {
                    let _ = (*ptr).tx.force_send(HotkeyEvent::QuitApp);
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if !ptr.is_null() {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                unsafe {
                    (*ptr).register_or_refresh_tray(hwnd, true, (new_dpi > 0).then_some(new_dpi))
                };
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if !ptr.is_null() {
                unsafe { (*ptr).register_or_refresh_tray(hwnd, true, None) };
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 && !ptr.is_null() {
                unsafe { (*ptr).remove_tray(hwnd) };
            }
            LRESULT(0)
        }
        WM_APP_REBIND => {
            unsafe {
                let mods = HOT_KEY_MODIFIERS(wparam.0 as u32);
                let vk = lparam.0 as u32;
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                if RegisterHotKey(Some(hwnd), HOTKEY_ID, mods, vk).is_err() && !ptr.is_null() {
                    let prev = (*ptr).current_spec;
                    let _ = RegisterHotKey(Some(hwnd), HOTKEY_ID, to_win_modifiers(prev), prev.vk);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                if !ptr.is_null() {
                    (*ptr).remove_tray(hwnd);
                }
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                if !ptr.is_null() {
                    (*ptr).msg_hwnd_slot.store(0, Ordering::Release);
                    (*ptr).remove_tray(hwnd);
                }
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Windows implementation of `WindowController`: Per-Monitor V2 DPI clamping, virtual desktop cloak
/// detection, legal `WM_HOTKEY` focus summon (no `SendInput(VK_MENU)`), UIPI-safe dismiss, and working-set trim.
pub struct Win32WindowController;

impl Win32WindowController {
    fn is_on_current_virtual_desktop(hwnd: HWND) -> bool {
        unsafe {
            // Check DWM shell cloak first (cheap, no COM needed).
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && (cloaked & DWM_CLOAKED_SHELL) != 0
            {
                return false;
            }
            // Cross-check with IVirtualDesktopManager on the STA UI thread.
            if let Ok(vdm) = CoCreateInstance::<_, IVirtualDesktopManager>(
                &VirtualDesktopManager,
                None,
                CLSCTX_INPROC_SERVER,
            ) && let Ok(on_current) = vdm.IsWindowOnCurrentVirtualDesktop(hwnd)
            {
                return on_current.as_bool();
            }
        }
        true
    }
    unsafe fn apply_rect_with_dpi_reassert(hwnd: HWND, rect: PhysicalRect, _target_dpi: u32) {
        unsafe {
            let old_dpi = GetDpiForWindow(hwnd);
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            // Re-assert only if WM_DPICHANGED actually changed the window's DPI mid-move.
            let post_dpi = GetDpiForWindow(hwnd);
            if old_dpi != 0 && post_dpi != 0 && old_dpi != post_dpi {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }

    unsafe fn monitor_work_and_dpi(
        hmon: windows::Win32::Graphics::Gdi::HMONITOR,
    ) -> Option<(RECT, u32)> {
        unsafe {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return None;
            }
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            Some((mi.rcWork, dpi_x))
        }
    }
}

impl WindowController for Win32WindowController {
    fn visibility_state(&self, raw_handle: isize) -> VisibilityState {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                return VisibilityState::Hidden;
            }
        }
        if Self::is_on_current_virtual_desktop(hwnd) {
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
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let Some((work, dpi_x)) = Self::monitor_work_and_dpi(hmon) else {
                return;
            };
            let rect = compute_clamped_monitor_rect(
                work.left,
                work.top,
                work.right,
                work.bottom,
                dpi_x as f32 / 96.0,
                logical_size,
                anchor,
            );
            Self::apply_rect_with_dpi_reassert(hwnd, rect, dpi_x);
        }
    }

    fn position_on_window_monitor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        anchor: WindowAnchor,
    ) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return;
            }
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let Some((work, dpi_x)) = Self::monitor_work_and_dpi(hmon) else {
                return;
            };
            let rect = compute_clamped_monitor_rect(
                work.left,
                work.top,
                work.right,
                work.bottom,
                dpi_x as f32 / 96.0,
                logical_size,
                anchor,
            );
            Self::apply_rect_with_dpi_reassert(hwnd, rect, dpi_x);
        }
    }

    fn position_at_manual_origin(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        origin_x: i32,
        origin_y: i32,
    ) -> Option<PhysicalRect> {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return None;
            }
            let origin_mon = MonitorFromPoint(
                POINT {
                    x: origin_x,
                    y: origin_y,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            let initial_dpi = Self::monitor_work_and_dpi(origin_mon)
                .map(|(_, d)| d)
                .unwrap_or_else(|| GetDpiForWindow(hwnd).max(96));
            let init_scale = (initial_dpi as f32 / 96.0).clamp(0.5, 4.0);
            let probe = POINT {
                x: origin_x.saturating_add((logical_size.width * 0.5 * init_scale).round() as i32),
                y: origin_y.saturating_add((16.0 * init_scale).round() as i32),
            };
            let hmon = MonitorFromPoint(probe, MONITOR_DEFAULTTONEAREST);
            let (work, dpi_x) = Self::monitor_work_and_dpi(hmon)?;
            let rect = clamp_manual_monitor_rect(
                work.left,
                work.top,
                work.right,
                work.bottom,
                dpi_x as f32 / 96.0,
                logical_size,
                (origin_x, origin_y),
            );
            Self::apply_rect_with_dpi_reassert(hwnd, rect, dpi_x);
            Some(rect)
        }
    }

    fn drag_window_to_cursor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        grab_frac_x: f32,
        grab_offset_y_logical: f32,
    ) -> Option<PhysicalRect> {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return None;
            }
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return None;
            }
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let (work, dpi_x) = Self::monitor_work_and_dpi(hmon)?;
            let scale = (dpi_x as f32 / 96.0).clamp(0.5, 4.0);
            let work_w = work.right.saturating_sub(work.left).max(1);
            let min_w = ((MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32)
                .max(1)
                .min(work_w);
            let lw = if logical_size.width.is_finite() && logical_size.width > 0.0 {
                logical_size.width.max(MIN_POPUP_WIDTH_LOGICAL)
            } else {
                crate::DEFAULT_POPUP_WIDTH_LOGICAL
            };
            let w = ((lw * scale).round() as i32).clamp(min_w, work_w);
            let grab_y_px = (grab_offset_y_logical.max(0.0) * scale).round() as i32;
            let raw_x = pt.x - (grab_frac_x.clamp(0.0, 1.0) * w as f32).round() as i32;
            let raw_y = pt.y - grab_y_px;
            let rect = clamp_drag_monitor_rect(
                work.left,
                work.top,
                work.right,
                work.bottom,
                scale,
                logical_size,
                (raw_x, raw_y),
            );
            Self::apply_rect_with_dpi_reassert(hwnd, rect, dpi_x);
            Some(rect)
        }
    }

    fn window_rect(&self, raw_handle: isize) -> Option<PhysicalRect> {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return None;
            }
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).ok()?;
            Some(PhysicalRect {
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
            })
        }
    }

    fn cursor_screen_pos(&self) -> Option<(i32, i32)> {
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt).ok()?;
            Some((pt.x, pt.y))
        }
    }

    fn show_and_focus(&self, raw_handle: isize) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            // If visible on a different virtual desktop, hide first so SW_SHOW rebinds to active desktop.
            if IsWindowVisible(hwnd).as_bool() && !Self::is_on_current_virtual_desktop(hwnd) {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            if !SetForegroundWindow(hwnd).as_bool() {
                let _ = BringWindowToTop(hwnd);
            }
        }
    }

    fn hide_and_restore_focus(&self, raw_handle: isize, prev_foreground: Option<isize>) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            let we_are_fg = GetForegroundWindow() == hwnd;
            if we_are_fg
                && let Some(prev_raw) = prev_foreground
                && prev_raw != 0
                && prev_raw != raw_handle
            {
                let prev = HWND(prev_raw as *mut _);
                if IsWindow(Some(prev)).as_bool()
                    && IsWindowVisible(prev).as_bool()
                    && !IsIconic(prev).as_bool()
                {
                    let _ = SetForegroundWindow(prev);
                }
            }
            // SW_HIDE lets win32k safely restore focus to an elevated (UIPI) foreground window beneath us.
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    fn set_always_on_top(&self, raw_handle: isize, topmost: bool) {
        let hwnd = HWND(raw_handle as *mut _);
        let z = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(z),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn configure_popup_chrome(&self, raw_handle: isize, exclude_from_capture: bool) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            // Enable native 8-direction resize loop without caption/taskbar styles.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            if (style & WS_THICKFRAME.0 as isize) == 0 {
                let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_THICKFRAME.0 as isize);
            }
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corner).cast(),
                std::mem::size_of_val(&corner) as u32,
            );
            let border_none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                std::ptr::from_ref(&border_none).cast(),
                std::mem::size_of_val(&border_none) as u32,
            );
            let affinity = if exclude_from_capture {
                WDA_EXCLUDEFROMCAPTURE
            } else {
                WDA_NONE
            };
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    fn trim_working_set(&self) {
        unsafe {
            let _ = EmptyWorkingSet(GetCurrentProcess());
        }
    }

    fn is_on_battery(&self) -> bool {
        let mut status = SYSTEM_POWER_STATUS::default();
        unsafe {
            if GetSystemPowerStatus(&mut status).is_ok() {
                return status.ACLineStatus == 0;
            }
        }
        false
    }
}

/// Writes UTF-16 text to the Windows clipboard with retry backoff on transient `OpenClipboard`
/// contention and optional Windows Clipboard History / Cloud Sync exclusion markers.
pub fn write_clipboard_text(
    owner_hwnd: Option<isize>,
    text: &str,
    exclude_from_history: bool,
) -> Result<(), PlatformError> {
    let hwnd = owner_hwnd.map(|h| HWND(h as *mut _));
    let mut opened = false;
    for _ in 0..5 {
        if unsafe { OpenClipboard(hwnd).is_ok() } {
            opened = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !opened {
        return Err(PlatformError::Os {
            op: "OpenClipboard",
            detail: "clipboard busy after retries".to_owned(),
        });
    }

    let result = (|| -> Result<(), PlatformError> {
        unsafe {
            EmptyClipboard().map_err(|e| PlatformError::Os {
                op: "EmptyClipboard",
                detail: e.to_string(),
            })?;

            let mut utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let byte_len = utf16.len() * std::mem::size_of::<u16>();
            let hmem: HGLOBAL =
                GlobalAlloc(GMEM_MOVEABLE, byte_len).map_err(|e| PlatformError::Os {
                    op: "GlobalAlloc",
                    detail: e.to_string(),
                })?;
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err(PlatformError::Os {
                    op: "GlobalLock",
                    detail: "null pointer".to_owned(),
                });
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr.cast::<u16>(), utf16.len());
            let _ = GlobalUnlock(hmem);
            // Zeroize temporary copy buffer
            for unit in &mut utf16 {
                std::ptr::write_volatile(unit, 0);
            }
            if SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
            }

            if exclude_from_history {
                for fmt_name in [
                    w!("ExcludeClipboardContentFromMonitorProcessing"),
                    w!("CanIncludeInClipboardHistory"),
                    w!("CanUploadToCloudClipboard"),
                ] {
                    let fmt = RegisterClipboardFormatW(fmt_name);
                    if fmt != 0
                        && let Ok(flag_mem) = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>())
                    {
                        let p = GlobalLock(flag_mem);
                        if !p.is_null() {
                            *(p.cast::<u32>()) = 0u32;
                            let _ = GlobalUnlock(flag_mem);
                            let _ = SetClipboardData(fmt, Some(HANDLE(flag_mem.0)));
                        }
                    }
                }
            }
        }
        Ok(())
    })();

    unsafe {
        let _ = CloseClipboard();
    }
    result
}

/// Opens a URL in the default Windows handler only if it matches the safe scheme allowlist.
pub fn open_url_safe(url: &str) -> bool {
    if !is_allowed_external_url(url) {
        return false;
    }
    let wide: Vec<u16> = url
        .trim()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    (res.0 as isize) > 32
}

/// Reveals an existing directory in Windows Explorer without shell interpolation.
pub fn reveal_path_in_file_manager(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt as _;
    if !path.is_dir() {
        return false;
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return false;
    }
    // ShellExecuteW rejects `\\?\` verbatim prefixes; normalize `\\?\UNC\...` -> `\\...` and `\\?\C:\...` -> `C:\...`.
    const VERBATIM_UNC: [u16; 8] = [
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if wide.len() > VERBATIM_UNC.len()
        && wide[..VERBATIM_UNC.len()]
            .iter()
            .zip(VERBATIM_UNC.iter())
            .all(|(a, b)| (*a as u8).eq_ignore_ascii_case(&(*b as u8)) && *a < 128)
    {
        wide.splice(..VERBATIM_UNC.len(), [b'\\' as u16, b'\\' as u16]);
    } else if wide.starts_with(&VERBATIM) {
        wide.drain(..4);
    }
    if wide.is_empty() {
        return false;
    }
    wide.push(0);
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("explore"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    (res.0 as isize) > 32
}

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "Scratchpad";

/// Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` startup registrar.
pub struct WindowsStartupRegistrar {
    subkey_u16: Vec<u16>,
    value_u16: Vec<u16>,
}

impl Default for WindowsStartupRegistrar {
    fn default() -> Self {
        Self::new(RUN_SUBKEY, RUN_VALUE_NAME)
    }
}

impl WindowsStartupRegistrar {
    pub fn new(subkey: &str, value_name: &str) -> Self {
        Self {
            subkey_u16: subkey.encode_utf16().chain(std::iter::once(0)).collect(),
            value_u16: value_name
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect(),
        }
    }

    pub fn read_raw_command(&self) -> Result<Option<String>, PlatformError> {
        unsafe {
            let mut key = HKEY::default();
            let open_res = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(self.subkey_u16.as_ptr()),
                Some(0),
                KEY_QUERY_VALUE,
                &mut key,
            );
            if open_res == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if open_res.is_err() {
                return Err(PlatformError::Os {
                    op: "RegOpenKeyExW",
                    detail: format!("win32 error {}", open_res.0),
                });
            }

            let mut byte_len: u32 = 0;
            let mut val_type = REG_SZ;
            let q1 = RegQueryValueExW(
                key,
                PCWSTR(self.value_u16.as_ptr()),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            );
            if q1 == ERROR_FILE_NOT_FOUND {
                let _ = RegCloseKey(key);
                return Ok(None);
            }
            if q1.is_err() || byte_len == 0 {
                let _ = RegCloseKey(key);
                if q1.is_err() {
                    return Err(PlatformError::Os {
                        op: "RegQueryValueExW(size)",
                        detail: format!("win32 error {}", q1.0),
                    });
                }
                return Ok(Some(String::new()));
            }

            let word_len = (byte_len as usize).div_ceil(2);
            let mut buf = vec![0u16; word_len];
            let q2 = RegQueryValueExW(
                key,
                PCWSTR(self.value_u16.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut byte_len),
            );
            let _ = RegCloseKey(key);
            if q2.is_err() {
                return Err(PlatformError::Os {
                    op: "RegQueryValueExW(data)",
                    detail: format!("win32 error {}", q2.0),
                });
            }
            if val_type != REG_SZ {
                return Ok(None);
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Ok(Some(String::from_utf16_lossy(&buf[..end])))
        }
    }
}

impl StartupRegistrar for WindowsStartupRegistrar {
    fn is_enabled(&self, expected_exe: &Path) -> Result<bool, PlatformError> {
        let Some(raw) = self.read_raw_command()? else {
            return Ok(false);
        };
        Ok(startup_command_matches_exe(&raw, expected_exe))
    }

    fn set_enabled(&self, enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
        unsafe {
            let mut key = HKEY::default();
            if enabled {
                let cmd = format_startup_command(exe_path)?;
                let cmd_u16: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = std::slice::from_raw_parts(
                    cmd_u16.as_ptr().cast::<u8>(),
                    cmd_u16.len() * std::mem::size_of::<u16>(),
                );
                let create_res = RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(self.subkey_u16.as_ptr()),
                    Some(0),
                    PCWSTR::null(),
                    Default::default(),
                    KEY_SET_VALUE,
                    None,
                    &mut key,
                    None,
                );
                if create_res.is_err() {
                    return Err(PlatformError::Os {
                        op: "RegCreateKeyExW",
                        detail: format!("win32 error {}", create_res.0),
                    });
                }
                let set_res = RegSetValueExW(
                    key,
                    PCWSTR(self.value_u16.as_ptr()),
                    Some(0),
                    REG_SZ,
                    Some(bytes),
                );
                let _ = RegCloseKey(key);
                if set_res.is_err() {
                    return Err(PlatformError::Os {
                        op: "RegSetValueExW",
                        detail: format!("win32 error {}", set_res.0),
                    });
                }
            } else {
                let open_res = RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(self.subkey_u16.as_ptr()),
                    Some(0),
                    KEY_SET_VALUE,
                    &mut key,
                );
                if open_res == ERROR_FILE_NOT_FOUND {
                    return Ok(());
                }
                if open_res.is_err() {
                    return Err(PlatformError::Os {
                        op: "RegOpenKeyExW(delete)",
                        detail: format!("win32 error {}", open_res.0),
                    });
                }
                let del_res = RegDeleteValueW(key, PCWSTR(self.value_u16.as_ptr()));
                let _ = RegCloseKey(key);
                if del_res.is_err() && del_res != ERROR_FILE_NOT_FOUND {
                    return Err(PlatformError::Os {
                        op: "RegDeleteValueW",
                        detail: format!("win32 error {}", del_res.0),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Returns OS double-click interval and DPI-scaled spatial tolerance.
pub fn double_click_metrics_for_dpi(dpi: u32) -> crate::DoubleClickMetrics {
    let eff_dpi = dpi.max(96);
    unsafe {
        let interval_ms = GetDoubleClickTime();
        let w = GetSystemMetricsForDpi(SM_CXDOUBLECLK, eff_dpi);
        let h = GetSystemMetricsForDpi(SM_CYDOUBLECLK, eff_dpi);
        crate::DoubleClickMetrics {
            interval_ms: if interval_ms == 0 { 500 } else { interval_ms },
            width_px: w.max(2),
            height_px: h.max(2),
        }
    }
}

const POPUP_RESIZE_SUBCLASS_ID: usize = 0x5350_525A;

struct PopupResizeState {
    commit_tx: Sender<ResizeCommitEvent>,
    in_size_move: Arc<AtomicBool>,
    entry_rect: Option<RECT>,
}

/// Installs an 8-direction borderless resize subclass on the popup HWND.
/// Call BEFORE `configure_popup_chrome` so `SWP_FRAMECHANGED` routes through `WM_NCCALCSIZE`.
pub fn install_popup_resize_subclass(
    raw_handle: isize,
    commit_tx: Sender<ResizeCommitEvent>,
    in_size_move: Arc<AtomicBool>,
) -> bool {
    let hwnd = HWND(raw_handle as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let state = Box::new(PopupResizeState {
            commit_tx,
            in_size_move,
            entry_rect: None,
        });
        let raw_ptr = Box::into_raw(state);
        if SetWindowSubclass(
            hwnd,
            Some(popup_resize_subclass_proc),
            POPUP_RESIZE_SUBCLASS_ID,
            raw_ptr as usize,
        )
        .as_bool()
        {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            true
        } else {
            drop(Box::from_raw(raw_ptr));
            false
        }
    }
}

fn wmsz_to_edge(wparam: WPARAM) -> Option<ResizeEdge> {
    match wparam.0 as u32 {
        WMSZ_LEFT => Some(ResizeEdge::Left),
        WMSZ_RIGHT => Some(ResizeEdge::Right),
        WMSZ_TOP => Some(ResizeEdge::Top),
        WMSZ_BOTTOM => Some(ResizeEdge::Bottom),
        WMSZ_TOPLEFT => Some(ResizeEdge::TopLeft),
        WMSZ_TOPRIGHT => Some(ResizeEdge::TopRight),
        WMSZ_BOTTOMLEFT => Some(ResizeEdge::BottomLeft),
        WMSZ_BOTTOMRIGHT => Some(ResizeEdge::BottomRight),
        _ => None,
    }
}

unsafe extern "system" fn popup_resize_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    ref_data: usize,
) -> LRESULT {
    let state_ptr = ref_data as *mut PopupResizeState;
    match msg {
        // Keep the full window rect as client area so WS_THICKFRAME adds zero visible chrome or inset.
        WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
        WM_NCHITTEST => {
            let mut r = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let scale = dpi as f32 / 96.0;
                // Sign-extend 16-bit screen coords for negative virtual-screen monitors.
                let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let hit = compute_resize_hit_test(
                    PhysicalRect {
                        x: r.left,
                        y: r.top,
                        width: r.right - r.left,
                        height: r.bottom - r.top,
                    },
                    (cx, cy),
                    scale,
                );
                let code = match hit {
                    ResizeHit::Left => HTLEFT,
                    ResizeHit::Right => HTRIGHT,
                    ResizeHit::Top => HTTOP,
                    ResizeHit::Bottom => HTBOTTOM,
                    ResizeHit::TopLeft => HTTOPLEFT,
                    ResizeHit::TopRight => HTTOPRIGHT,
                    ResizeHit::BottomLeft => HTBOTTOMLEFT,
                    ResizeHit::BottomRight => HTBOTTOMRIGHT,
                    // Return HTCLIENT directly so GPUI's hide_title_bar hit-test cannot hijack top tabs/grip.
                    ResizeHit::None => HTCLIENT,
                };
                if cx >= r.left && cx < r.right && cy >= r.top && cy < r.bottom {
                    return LRESULT(code as isize);
                }
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_GETMINMAXINFO if lparam.0 != 0 => {
            let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let scale = dpi as f32 / 96.0;
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let min_w = (MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32;
            let min_h = (MIN_POPUP_HEIGHT_LOGICAL * scale).round() as i32;
            info.ptMinTrackSize.x = min_w;
            info.ptMinTrackSize.y = min_h;
            let vscreen_w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let vscreen_h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            if vscreen_w > 0 && vscreen_h > 0 {
                info.ptMaxTrackSize.x = vscreen_w.max(min_w);
                info.ptMaxTrackSize.y = vscreen_h.max(min_h);
            }
            res
        }
        WM_ENTERSIZEMOVE => {
            if !state_ptr.is_null() {
                let mut entry = RECT::default();
                let got = unsafe { GetWindowRect(hwnd, &mut entry) }.is_ok();
                unsafe {
                    (*state_ptr).in_size_move.store(true, Ordering::Release);
                    (*state_ptr).entry_rect = got.then_some(entry);
                }
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_SIZING if lparam.0 != 0 => {
            if let Some(edge) = wmsz_to_edge(wparam) {
                let r = unsafe { &mut *(lparam.0 as *mut RECT) };
                let probe = POINT {
                    x: r.left.saturating_add(r.right.saturating_sub(r.left) / 2),
                    y: r.top.saturating_add(r.bottom.saturating_sub(r.top) / 2),
                };
                let hmon = unsafe { MonitorFromPoint(probe, MONITOR_DEFAULTTONEAREST) };
                if let Some((work, dpi_x)) =
                    unsafe { Win32WindowController::monitor_work_and_dpi(hmon) }
                {
                    let clamped = clamp_resize_monitor_rect(
                        work.left,
                        work.top,
                        work.right,
                        work.bottom,
                        dpi_x as f32 / 96.0,
                        PhysicalRect {
                            x: r.left,
                            y: r.top,
                            width: r.right.saturating_sub(r.left),
                            height: r.bottom.saturating_sub(r.top),
                        },
                        edge,
                    );
                    r.left = clamped.x;
                    r.top = clamped.y;
                    r.right = clamped.x.saturating_add(clamped.width);
                    r.bottom = clamped.y.saturating_add(clamped.height);
                }
            }
            LRESULT(1)
        }
        WM_EXITSIZEMOVE => {
            let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if !state_ptr.is_null() {
                let entry_rect = unsafe { (*state_ptr).entry_rect.take() };
                unsafe { (*state_ptr).in_size_move.store(false, Ordering::Release) };
                let Some(e) = entry_rect else {
                    return res;
                };
                let mut r = RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                    let unchanged = e.left == r.left
                        && e.top == r.top
                        && e.right == r.right
                        && e.bottom == r.bottom;
                    if !unchanged {
                        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                        let scale = dpi as f32 / 96.0;
                        let width_px = r.right.saturating_sub(r.left).max(1);
                        let height_px = r.bottom.saturating_sub(r.top).max(1);
                        let logical_size = LogicalSize {
                            width: (width_px as f32 / scale).max(MIN_POPUP_WIDTH_LOGICAL),
                            height: (height_px as f32 / scale).max(MIN_POPUP_HEIGHT_LOGICAL),
                        };
                        let evt = ResizeCommitEvent {
                            rect: PhysicalRect {
                                x: r.left,
                                y: r.top,
                                width: width_px,
                                height: height_px,
                            },
                            logical_size,
                            dpi,
                        };
                        let _ = unsafe { (*state_ptr).commit_tx.try_send(evt) };
                    }
                }
            }
            res
        }
        WM_CAPTURECHANGED | WM_CANCELMODE | WM_KILLFOCUS => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).entry_rect = None;
                    (*state_ptr).in_size_move.store(false, Ordering::Release);
                }
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_NCDESTROY => {
            let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).in_size_move.store(false, Ordering::Release);
                    let _ =
                        RemoveWindowSubclass(hwnd, Some(popup_resize_subclass_proc), uid_subclass);
                    drop(Box::from_raw(state_ptr));
                }
            }
            res
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    }
}
