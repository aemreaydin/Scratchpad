use thiserror::Error;

#[cfg(windows)]
pub mod windows_adapter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub modifiers: HotkeyModifiers,
    /// Platform virtual key code (e.g. `0x20` for `VK_SPACE`).
    pub vk: u32,
}

impl Default for HotkeySpec {
    fn default() -> Self {
        // Ctrl+Alt+Space avoids Win32 Alt+Space system menu, Win+Alt+S Sticky Notes, and Win+Shift+S Snipping Tool.
        Self {
            modifiers: HotkeyModifiers {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
            },
            vk: 0x20, // VK_SPACE
        }
    }
}

impl HotkeySpec {
    pub fn is_reserved_windows_hotkey(&self) -> bool {
        let m = self.modifiers;
        // VK_F12 (0x7B) is reserved by Windows kernel/JIT debugger
        if self.vk == 0x7B && !m.ctrl && !m.alt && !m.shift && !m.win {
            return true;
        }
        // Ctrl+Alt+Del (0x2E)
        if m.ctrl && m.alt && self.vk == 0x2E {
            return true;
        }
        // Ctrl+Shift+Esc (0x1B)
        if m.ctrl && m.shift && !m.alt && !m.win && self.vk == 0x1B {
            return true;
        }
        // Alt+Tab (0x09), Alt+Esc (0x1B)
        if m.alt && !m.ctrl && !m.win && matches!(self.vk, 0x09 | 0x1B) {
            return true;
        }
        // Reserved Windows Shell Win+... bindings (L, D, G, V, Tab, Space, Period)
        if m.win && !m.ctrl && !m.alt && matches!(self.vk, 0x4C | 0x44 | 0x47 | 0x56 | 0x09 | 0x20 | 0xBE) {
            return true;
        }
        // Win+Shift+S (Snipping Tool)
        if m.win && m.shift && !m.ctrl && !m.alt && self.vk == 0x53 {
            return true;
        }
        false
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl");
        }
        if self.modifiers.alt {
            parts.push("Alt");
        }
        if self.modifiers.shift {
            parts.push("Shift");
        }
        if self.modifiers.win {
            parts.push("Win");
        }
        let key = match self.vk {
            0x20 => "Space".to_owned(),
            0x41..=0x5A => ((self.vk as u8) as char).to_string(),
            0x30..=0x39 => ((self.vk as u8) as char).to_string(),
            other => format!("VK(0x{other:02X})"),
        };
        parts.push(&key);
        parts.join("+")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Toggle {
        prev_foreground: isize,
        qpc_at_trigger: i64,
    },
    SummonFromSecondInstance {
        prev_foreground: isize,
        qpc_at_trigger: i64,
    },
    OpenSettings,
    QuitApp,
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("hotkey {spec} is reserved by the operating system")]
    ReservedHotkey { spec: String },

    #[error("hotkey {spec} is already registered by another application")]
    HotkeyAlreadyRegistered { spec: String },

    #[error("os error during {op}: {detail}")]
    Os { op: &'static str, detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessibilitySettings {
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub caret_blink_ms: Option<u32>,
}

impl Default for AccessibilitySettings {
    fn default() -> Self {
        Self {
            high_contrast: false,
            reduced_motion: false,
            caret_blink_ms: Some(530),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityState {
    Hidden,
    VisibleOnCurrentDesktop,
    VisibleOnOtherDesktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemorySnapshot {
    pub working_set_bytes: usize,
    pub private_bytes: usize,
}

pub const DEFAULT_WORK_AREA_MARGIN_LOGICAL: f32 = 16.0;
pub const DRAG_BAR_HEIGHT_LOGICAL: f32 = 32.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowAnchor {
    #[default]
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
    Center,
}

/// Cross-platform window control seam (Windows implemented via `windows-rs`; macOS/Linux plug in here).
pub trait WindowController: Send + Sync {
    fn visibility_state(&self, raw_handle: isize) -> VisibilityState;
    fn position_on_cursor_monitor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        anchor: WindowAnchor,
    );
    fn position_on_window_monitor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        anchor: WindowAnchor,
    );
    fn position_at_manual_origin(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        origin_x: i32,
        origin_y: i32,
    ) -> Option<PhysicalRect>;
    fn drag_window_to_cursor(
        &self,
        raw_handle: isize,
        logical_size: LogicalSize,
        grab_frac_x: f32,
        grab_offset_y: i32,
    ) -> Option<PhysicalRect>;
    fn window_rect(&self, raw_handle: isize) -> Option<PhysicalRect>;
    fn cursor_screen_pos(&self) -> Option<(i32, i32)>;
    fn show_and_focus(&self, raw_handle: isize);
    fn hide_and_restore_focus(&self, raw_handle: isize, prev_foreground: Option<isize>);
    fn set_always_on_top(&self, raw_handle: isize, topmost: bool);
    fn configure_popup_chrome(&self, raw_handle: isize, exclude_from_capture: bool);
    fn trim_working_set(&self);
    fn is_on_battery(&self) -> bool;
}

/// Pure anchor-aware positioning calculation inside `rcWork` with DPI-scaled margin.
pub fn compute_clamped_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
    anchor: WindowAnchor,
) -> PhysicalRect {
    let work_w = (work_right - work_left).max(1);
    let work_h = (work_bottom - work_top).max(1);
    let scale = dpi_scale.clamp(0.5, 4.0);
    let w = ((logical_size.width * scale).round() as i32).clamp(200.min(work_w), work_w);
    let h = ((logical_size.height * scale).round() as i32).clamp(160.min(work_h), work_h);

    let margin = (DEFAULT_WORK_AREA_MARGIN_LOGICAL * scale).round() as i32;
    let margin_x = margin.min((work_w - w).max(0) / 2);
    let margin_y = margin.min((work_h - h).max(0) / 2);

    let (raw_x, raw_y) = match anchor {
        WindowAnchor::BottomLeft => (work_left + margin_x, work_bottom - h - margin_y),
        WindowAnchor::BottomRight => (work_right - w - margin_x, work_bottom - h - margin_y),
        WindowAnchor::TopLeft => (work_left + margin_x, work_top + margin_y),
        WindowAnchor::TopRight => (work_right - w - margin_x, work_top + margin_y),
        WindowAnchor::Center => (work_left + (work_w - w) / 2, work_top + (work_h - h) / 2),
    };

    let max_x = (work_right - w).max(work_left);
    let max_y = (work_bottom - h).max(work_top);
    PhysicalRect {
        x: raw_x.clamp(work_left, max_x),
        y: raw_y.clamp(work_top, max_y),
        width: w,
        height: h,
    }
}

/// Clamps a manually dragged origin so the full window stays inside the target monitor's `rcWork`.
pub fn clamp_manual_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
    origin: (i32, i32),
) -> PhysicalRect {
    let work_w = (work_right - work_left).max(1);
    let work_h = (work_bottom - work_top).max(1);
    let scale = dpi_scale.clamp(0.5, 4.0);
    let w = ((logical_size.width * scale).round() as i32).clamp(200.min(work_w), work_w);
    let h = ((logical_size.height * scale).round() as i32).clamp(160.min(work_h), work_h);
    let max_x = (work_right - w).max(work_left);
    let max_y = (work_bottom - h).max(work_top);
    PhysicalRect {
        x: origin.0.clamp(work_left, max_x),
        y: origin.1.clamp(work_top, max_y),
        width: w,
        height: h,
    }
}

/// Clamps an in-flight drag rect to the cursor monitor's `rcWork` while keeping the top bar reachable.
pub fn clamp_drag_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
    origin: (i32, i32),
) -> PhysicalRect {
    let work_w = (work_right - work_left).max(1);
    let work_h = (work_bottom - work_top).max(1);
    let scale = dpi_scale.clamp(0.5, 4.0);
    let w = ((logical_size.width * scale).round() as i32).clamp(200.min(work_w), work_w);
    let h = ((logical_size.height * scale).round() as i32).clamp(160.min(work_h), work_h);
    let bar_h = ((DRAG_BAR_HEIGHT_LOGICAL * scale).round() as i32).clamp(1, work_h);
    let min_visible_x = ((80.0 * scale).round() as i32).min(w).min(work_w);
    let min_x = work_left - (w - min_visible_x);
    let max_x = work_right - min_visible_x;
    let max_y = (work_bottom - bar_h).max(work_top);
    PhysicalRect {
        x: origin.0.clamp(min_x, max_x),
        y: origin.1.clamp(work_top, max_y),
        width: w,
        height: h,
    }
}

/// Cross-platform startup registration seam (`HKCU\...\Run` on Windows).
pub trait StartupRegistrar: Send + Sync {
    fn is_enabled(&self, expected_exe: &std::path::Path) -> Result<bool, PlatformError>;
    fn set_enabled(&self, enabled: bool, exe_path: &std::path::Path) -> Result<(), PlatformError>;
}

/// Formats a quoted startup command line appending `--start-hidden`.
pub fn format_startup_command(exe_path: &std::path::Path) -> Result<String, PlatformError> {
    let raw = exe_path.to_str().ok_or_else(|| PlatformError::Os {
        op: "format_startup_command",
        detail: "executable path is not valid UTF-8".to_owned(),
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) || trimmed.contains('"') {
        return Err(PlatformError::Os {
            op: "format_startup_command",
            detail: "executable path contains invalid characters".to_owned(),
        });
    }
    Ok(format!("\"{trimmed}\" --start-hidden"))
}

/// Reconciles an existing registry Run entry against the current executable path (case-insensitive).
pub fn startup_command_matches_exe(cmd: &str, exe_path: &std::path::Path) -> bool {
    let Ok(expected) = format_startup_command(exe_path) else {
        return false;
    };
    cmd.trim().eq_ignore_ascii_case(&expected)
}

pub fn is_allowed_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    (trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("mailto:"))
        && !trimmed.contains('\0')
        && !trimmed.chars().any(|c| c.is_control())
}
