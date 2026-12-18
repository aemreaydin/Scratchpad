use crate::{
    AccessibilitySettings, HotkeyEvent, HotkeySpec, LogicalSize, PlatformError,
    ProcessMemorySnapshot, VisibilityState, WindowController, compute_clamped_monitor_rect,
    is_allowed_external_url,
};
use async_channel::{Receiver, Sender};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_HOTKEY_ALREADY_REGISTERED, FILETIME, GetLastError,
    HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, ShellExecuteW, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, FindWindowExW, GWLP_USERDATA, GetCaretBlinkTime, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, HWND_MESSAGE,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SW_HIDE,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP, WM_CLOSE, WM_DESTROY, WM_HOTKEY, WNDCLASSW,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, w};

const HOTKEY_WINDOW_CLASS: PCWSTR = w!("Scratchpad.HotkeyMessageWindow.v1");
const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\Scratchpad.InstantWidget.SingleInstance.v1");
const HOTKEY_ID: i32 = 0x4A1B; // Inside safe 0x0000..=0xBFFF application range
const WM_APP_SUMMON: u32 = WM_APP + 1;
const WM_APP_REBIND: u32 = WM_APP + 2;
const CF_UNICODETEXT_FMT: u32 = 13;

/// Must be called as the very first statement in `main()` before GPUI / COM / DirectWrite init.
pub fn init_process_windows() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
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
        let handle = unsafe { CreateMutexW(None, false, mutex_name) }.map_err(|e| {
            PlatformError::Os {
                op: "CreateMutexW",
                detail: e.to_string(),
            }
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
        if let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, class_name, None)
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

/// Dedicated Win32 OS thread owning an `HWND_MESSAGE` window for global `RegisterHotKey`.
pub struct HotkeyService {
    msg_hwnd: Arc<AtomicIsize>,
    rx: Receiver<HotkeyEvent>,
    thread: Option<JoinHandle<()>>,
}

struct HotkeyWndState {
    tx: Sender<HotkeyEvent>,
    current_spec: HotkeySpec,
}

impl HotkeyService {
    pub fn start(spec: HotkeySpec) -> Result<Self, PlatformError> {
        Self::start_with_class(spec, HOTKEY_WINDOW_CLASS)
    }

    pub fn start_with_class(spec: HotkeySpec, class_name: PCWSTR) -> Result<Self, PlatformError> {
        if spec.is_reserved_windows_hotkey() {
            return Err(PlatformError::ReservedHotkey {
                spec: spec.display_label(),
            });
        }

        let (tx, rx) = async_channel::bounded(16);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<isize, PlatformError>>();
        let msg_hwnd = Arc::new(AtomicIsize::new(0));
        let hwnd_clone = msg_hwnd.clone();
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
                run_hotkey_thread(spec, class_u16, tx, init_tx, hwnd_clone);
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn_hotkey_thread",
                detail: e.to_string(),
            })?;

        match init_rx.recv() {
            Ok(Ok(_hwnd)) => Ok(Self {
                msg_hwnd,
                rx,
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

fn run_hotkey_thread(
    spec: HotkeySpec,
    class_u16: Vec<u16>,
    tx: Sender<HotkeyEvent>,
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

        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_u16.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = init_tx.send(Err(PlatformError::Os {
                    op: "CreateWindowExW(HWND_MESSAGE)",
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

        let state = Box::new(HotkeyWndState {
            tx,
            current_spec: spec,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        msg_hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
        let _ = init_tx.send(Ok(hwnd.0 as isize));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HotkeyWndState;
        if !ptr.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
        }
    }
}

unsafe extern "system" fn hotkey_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
            let qpc = qpc_now();
            unsafe {
                let prev_fg = GetForegroundWindow().0 as isize;
                let _ = AllowSetForegroundWindow(std::process::id());
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const HotkeyWndState;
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
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const HotkeyWndState;
                if !ptr.is_null() {
                    let _ = (*ptr)
                        .tx
                        .try_send(HotkeyEvent::SummonFromSecondInstance {
                            prev_foreground: prev_fg,
                            qpc_at_trigger: qpc,
                        });
                }
            }
            LRESULT(0)
        }
        WM_APP_REBIND => {
            unsafe {
                let mods = HOT_KEY_MODIFIERS(wparam.0 as u32);
                let vk = lparam.0 as u32;
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                if RegisterHotKey(Some(hwnd), HOTKEY_ID, mods, vk).is_err() {
                    // Roll back to previous binding if rebind collides.
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const HotkeyWndState;
                    if !ptr.is_null() {
                        let prev = (*ptr).current_spec;
                        let _ = RegisterHotKey(Some(hwnd), HOTKEY_ID, to_win_modifiers(prev), prev.vk);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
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
            if let Ok(vdm) =
                CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER)
                && let Ok(on_current) = vdm.IsWindowOnCurrentVirtualDesktop(hwnd)
            {
                return on_current.as_bool();
            }
        }
        true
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

    fn position_on_cursor_monitor(&self, raw_handle: isize, logical_size: LogicalSize) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return;
            }
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let scale = dpi_x as f32 / 96.0;

            let rect = compute_clamped_monitor_rect(
                mi.rcWork.left,
                mi.rcWork.top,
                mi.rcWork.right,
                mi.rcWork.bottom,
                scale,
                logical_size,
            );

            let old_dpi = GetDpiForWindow(hwnd);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE,
            );
            // Moving across monitors with different DPIs fires WM_DPICHANGED synchronously,
            // where GPUI applies Windows' suggested rect; enforce exact clamped rcWork bounds once more.
            if old_dpi != 0 && old_dpi != dpi_x {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    SWP_NOACTIVATE,
                );
            }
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
        let z = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn configure_popup_chrome(&self, raw_handle: isize, exclude_from_capture: bool) {
        let hwnd = HWND(raw_handle as *mut _);
        unsafe {
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corner).cast(),
                std::mem::size_of_val(&corner) as u32,
            );
            let affinity = if exclude_from_capture {
                WDA_EXCLUDEFROMCAPTURE
            } else {
                WDA_NONE
            };
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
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
            let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len).map_err(|e| {
                PlatformError::Os {
                    op: "GlobalAlloc",
                    detail: e.to_string(),
                }
            })?;
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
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
            let _ = SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hmem.0)));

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
    let wide: Vec<u16> = url.trim().encode_utf16().chain(std::iter::once(0)).collect();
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
