use crate::{
    AccessibilitySettings, HotkeyEvent, HotkeySpec, LogicalSize, PhysicalRect, PlatformError,
    ProcessMemorySnapshot, ResizeCommitEvent, StartupRegistrar, VisibilityState, WindowAnchor,
    WindowController, is_allowed_external_url,
};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub fn init_process() {}

pub fn write_cli_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

pub fn request_running_instance_quit(_timeout: Duration) -> bool {
    false
}

fn epoch() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

pub fn monotonic_now() -> i64 {
    epoch().elapsed().as_nanos().min(i64::MAX as u128) as i64
}

pub fn monotonic_elapsed_ms(start: i64, end: i64) -> f64 {
    (end.saturating_sub(start)) as f64 / 1_000_000.0
}

pub fn process_memory_snapshot() -> ProcessMemorySnapshot {
    #[cfg(target_os = "linux")]
    if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
        let mut parts = statm.split_whitespace();
        let size_pages = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let rss_pages = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let page = 4096usize;
        return ProcessMemorySnapshot {
            working_set_bytes: rss_pages.saturating_mul(page),
            private_bytes: size_pages.saturating_mul(page),
        };
    }
    ProcessMemorySnapshot {
        working_set_bytes: 0,
        private_bytes: 0,
    }
}

pub fn process_cpu_ms() -> f64 {
    0.0
}

pub fn query_accessibility_settings() -> AccessibilitySettings {
    AccessibilitySettings::default()
}

pub struct SingleInstanceGuard {
    _lock_file: File,
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    AlreadyRunningNotified,
}

impl SingleInstanceGuard {
    pub fn acquire_or_notify() -> Result<SingleInstanceOutcome, PlatformError> {
        let path = instance_lock_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| PlatformError::Os {
                op: "open_instance_lock",
                detail: e.to_string(),
            })?;
        match file.try_lock() {
            Ok(()) => Ok(SingleInstanceOutcome::Primary(Self { _lock_file: file })),
            Err(std::fs::TryLockError::WouldBlock) => {
                Ok(SingleInstanceOutcome::AlreadyRunningNotified)
            }
            Err(std::fs::TryLockError::Error(e)) => Err(PlatformError::Os {
                op: "lock_instance",
                detail: e.to_string(),
            }),
        }
    }
}

fn instance_lock_path() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("scratchpad.lock");
    }
    std::env::temp_dir().join("scratchpad-instance.lock")
}

/// Capability boundary on non-Windows targets until native Carbon/Portal hotkey & tray backends land.
pub struct HotkeyService {
    rx: async_channel::Receiver<HotkeyEvent>,
}

impl HotkeyService {
    pub fn start(_spec: HotkeySpec) -> Result<Self, PlatformError> {
        Err(PlatformError::Unsupported {
            feature: "Global hotkey and system tray",
        })
    }

    pub fn receiver(&self) -> async_channel::Receiver<HotkeyEvent> {
        self.rx.clone()
    }

    pub fn remove_tray_icon(&self) {}
}

pub struct PortableWindowController;

impl WindowController for PortableWindowController {
    fn visibility_state(&self, _raw_handle: isize) -> VisibilityState {
        VisibilityState::VisibleOnCurrentDesktop
    }

    fn position_on_cursor_monitor(
        &self,
        _raw_handle: isize,
        _logical_size: LogicalSize,
        _anchor: WindowAnchor,
    ) {
    }

    fn position_on_window_monitor(
        &self,
        _raw_handle: isize,
        _logical_size: LogicalSize,
        _anchor: WindowAnchor,
    ) {
    }

    fn position_at_manual_origin(
        &self,
        _raw_handle: isize,
        _logical_size: LogicalSize,
        _origin_x: i32,
        _origin_y: i32,
    ) -> Option<PhysicalRect> {
        None
    }

    fn drag_window_to_cursor(
        &self,
        _raw_handle: isize,
        _logical_size: LogicalSize,
        _grab_frac_x: f32,
        _grab_offset_y_logical: f32,
    ) -> Option<PhysicalRect> {
        None
    }

    fn window_rect(&self, _raw_handle: isize) -> Option<PhysicalRect> {
        None
    }

    fn cursor_screen_pos(&self) -> Option<(i32, i32)> {
        None
    }

    fn show_and_focus(&self, _raw_handle: isize) {}

    fn hide_and_restore_focus(&self, _raw_handle: isize, _prev_foreground: Option<isize>) {}

    fn set_always_on_top(&self, _raw_handle: isize, _topmost: bool) {}

    fn configure_popup_chrome(&self, _raw_handle: isize, _exclude_from_capture: bool) {}

    fn trim_working_set(&self) {}

    fn is_on_battery(&self) -> bool {
        false
    }
}

pub fn install_popup_resize_subclass(
    _raw_handle: isize,
    _resize_tx: async_channel::Sender<ResizeCommitEvent>,
    _in_size_move: Arc<AtomicBool>,
) {
}

pub fn write_clipboard_text(
    _raw_handle: Option<isize>,
    _text: &str,
    _exclude_from_history: bool,
) -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported {
        feature: "Privacy-aware OS clipboard",
    })
}

pub fn open_url_safe(url: &str) -> bool {
    if !is_allowed_external_url(url) {
        return false;
    }
    let trimmed = url.trim();
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(trimmed).spawn().is_ok()
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open").arg(trimmed).spawn().is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = trimmed;
        false
    }
}

pub fn reveal_path_in_file_manager(path: &std::path::Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(canon) = std::fs::canonicalize(path) else {
            return false;
        };
        Command::new("xdg-open").arg(canon).spawn().is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

#[derive(Default)]
pub struct PortableStartupRegistrar;

#[cfg(target_os = "linux")]
fn xdg_autostart_path() -> Option<PathBuf> {
    if let Some(cfg) = std::env::var_os("XDG_CONFIG_HOME")
        && !cfg.is_empty()
    {
        return Some(
            PathBuf::from(cfg)
                .join("autostart")
                .join("scratchpad.desktop"),
        );
    }
    std::env::var_os("HOME").map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("autostart")
            .join("scratchpad.desktop")
    })
}

impl StartupRegistrar for PortableStartupRegistrar {
    fn is_enabled(&self, _expected_exe: &Path) -> Result<bool, PlatformError> {
        #[cfg(target_os = "linux")]
        {
            Ok(xdg_autostart_path().is_some_and(|p| p.is_file()))
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(PlatformError::Unsupported {
                feature: "Launch at login",
            })
        }
    }

    fn set_enabled(&self, enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
        #[cfg(target_os = "linux")]
        {
            let path = xdg_autostart_path().ok_or(PlatformError::Os {
                op: "xdg_autostart_path",
                detail: "HOME and XDG_CONFIG_HOME are unset".to_owned(),
            })?;
            if !enabled {
                match std::fs::remove_file(&path) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(e) => {
                        return Err(PlatformError::Os {
                            op: "remove_autostart_desktop",
                            detail: e.to_string(),
                        });
                    }
                }
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| PlatformError::Os {
                    op: "create_autostart_dir",
                    detail: e.to_string(),
                })?;
            }
            let exec = crate::format_startup_command(exe_path)?;
            let contents = format!(
                "[Desktop Entry]\nType=Application\nName=Scratchpad\nExec={exec}\nX-GNOME-Autostart-enabled=true\n"
            );
            std::fs::write(&path, contents).map_err(|e| PlatformError::Os {
                op: "write_autostart_desktop",
                detail: e.to_string(),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (enabled, exe_path);
            Err(PlatformError::Unsupported {
                feature: "Launch at login",
            })
        }
    }
}
