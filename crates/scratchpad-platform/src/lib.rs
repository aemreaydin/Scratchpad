use std::sync::Arc;
use thiserror::Error;

#[cfg(not(any(windows, target_os = "macos")))]
pub mod portable_adapter;
#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

pub mod update;

pub fn reveal_path_in_file_manager(path: &std::path::Path) -> bool {
    current::reveal_path_in_file_manager(path)
}

pub fn platform_window_controller() -> Arc<dyn WindowController> {
    Arc::new(current::PlatformWindowController)
}

pub fn platform_startup_registrar() -> Arc<dyn StartupRegistrar> {
    #[cfg(windows)]
    {
        Arc::new(windows::WindowsStartupRegistrar::default())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacStartupRegistrar::default())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Arc::new(portable_adapter::PortableStartupRegistrar)
    }
}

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
        if m.win
            && !m.ctrl
            && !m.alt
            && matches!(self.vk, 0x4C | 0x44 | 0x47 | 0x56 | 0x09 | 0x20 | 0xBE)
        {
            return true;
        }
        // Win+Shift+S (Snipping Tool)
        if m.win && m.shift && !m.ctrl && !m.alt && self.vk == 0x53 {
            return true;
        }
        false
    }

    pub fn is_reserved_macos_hotkey(&self) -> bool {
        let m = self.modifiers;
        // Cmd+Space (Spotlight), Ctrl+Cmd+Space (Emoji & Symbols), Opt+Cmd+Space (Finder Search)
        if m.win && !m.shift && self.vk == 0x20 {
            return true;
        }
        // Cmd+Tab / Cmd+Shift+Tab (App Switcher)
        if m.win && !m.ctrl && !m.alt && self.vk == 0x09 {
            return true;
        }
        // Cmd+Q / Cmd+H / Cmd+M (Quit / Hide / Minimize)
        if m.win && !m.ctrl && !m.alt && !m.shift && matches!(self.vk, 0x51 | 0x48 | 0x4D) {
            return true;
        }
        // Opt+Cmd+Esc (Force Quit)
        if m.win && m.alt && !m.ctrl && !m.shift && self.vk == 0x1B {
            return true;
        }
        // Ctrl+Cmd+Q (Lock Screen)
        if m.win && m.ctrl && !m.alt && !m.shift && self.vk == 0x51 {
            return true;
        }
        // Shift+Cmd+3 / 4 / 5 (Screenshots)
        if m.win && m.shift && !m.ctrl && !m.alt && matches!(self.vk, 0x33..=0x35) {
            return true;
        }
        false
    }

    pub fn display_label(&self) -> String {
        #[cfg(target_os = "macos")]
        {
            let mut out = String::new();
            if self.modifiers.ctrl {
                out.push('⌃');
            }
            if self.modifiers.alt {
                out.push('⌥');
            }
            if self.modifiers.shift {
                out.push('⇧');
            }
            if self.modifiers.win {
                out.push('⌘');
            }
            let key = match self.vk {
                0x20 => "Space".to_owned(),
                0x41..=0x5A => ((self.vk as u8) as char).to_string(),
                0x30..=0x39 => ((self.vk as u8) as char).to_string(),
                other => format!("VK(0x{other:02X})"),
            };
            out.push_str(&key);
            out
        }
        #[cfg(not(target_os = "macos"))]
        {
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
    OpenPermissions,
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationCheckState {
    Ready,
    Optional,
    NeedsAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSettingsPane {
    Accessibility,
    LoginItems,
    KeyboardShortcuts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemIntegrationItem {
    pub id: &'static str,
    pub title: &'static str,
    pub state: IntegrationCheckState,
    pub badge: String,
    pub detail: String,
    pub primary_action_label: Option<&'static str>,
    pub settings_pane: Option<SystemSettingsPane>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemIntegrationReport {
    pub platform_name: &'static str,
    pub status_bar_active: bool,
    pub status_bar_visible: bool,
    pub accessibility_trusted: bool,
    pub hotkey_registered: bool,
    pub login_item_enabled: bool,
    pub items: Vec<SystemIntegrationItem>,
}

impl SystemIntegrationReport {
    pub fn has_attention_items(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.state == IntegrationCheckState::NeedsAttention)
    }
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("hotkey {spec} is reserved by the operating system")]
    ReservedHotkey { spec: String },

    #[error("hotkey {spec} is already registered by another application")]
    HotkeyAlreadyRegistered { spec: String },

    #[error("os error during {op}: {detail}")]
    Os { op: &'static str, detail: String },

    #[error("{feature} is not yet supported on this platform")]
    Unsupported { feature: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoubleClickMetrics {
    pub interval_ms: u32,
    pub width_px: i32,
    pub height_px: i32,
}

impl Default for DoubleClickMetrics {
    fn default() -> Self {
        Self {
            interval_ms: 500,
            width_px: 4,
            height_px: 4,
        }
    }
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
pub const MICRO_FOOTER_HEIGHT_LOGICAL: f32 = 22.0;
pub const EDITOR_PAD_TOP_LOGICAL: f32 = 14.0;
pub const EDITOR_PAD_BOTTOM_LOGICAL: f32 = 6.0;
pub const MIN_EDITOR_BODY_HEIGHT_LOGICAL: f32 = 152.0;
pub const APP_BAR_PAD_X_LOGICAL: f32 = 12.0;
pub const APP_BAR_GAP_LOGICAL: f32 = 4.0;
pub const APP_BAR_GROUP_GAP_LOGICAL: f32 = 16.0;
pub const NEW_TAB_BUTTON_WIDTH_LOGICAL: f32 = 24.0;
pub const SETTINGS_BUTTON_WIDTH_LOGICAL: f32 = 24.0;
pub const DRAG_GRIP_WIDTH_LOGICAL: f32 = 28.0;
pub const MIN_TAB_STRIP_WIDTH_LOGICAL: f32 = 196.0;
pub const MIN_POPUP_WIDTH_LOGICAL: f32 = 2.0 * APP_BAR_PAD_X_LOGICAL
    + MIN_TAB_STRIP_WIDTH_LOGICAL
    + APP_BAR_GAP_LOGICAL
    + NEW_TAB_BUTTON_WIDTH_LOGICAL
    + APP_BAR_GROUP_GAP_LOGICAL
    + SETTINGS_BUTTON_WIDTH_LOGICAL
    + APP_BAR_GAP_LOGICAL
    + DRAG_GRIP_WIDTH_LOGICAL;
pub const MIN_POPUP_HEIGHT_LOGICAL: f32 = DRAG_BAR_HEIGHT_LOGICAL
    + EDITOR_PAD_TOP_LOGICAL
    + MIN_EDITOR_BODY_HEIGHT_LOGICAL
    + EDITOR_PAD_BOTTOM_LOGICAL
    + MICRO_FOOTER_HEIGHT_LOGICAL;
pub const DEFAULT_POPUP_WIDTH_LOGICAL: f32 = 580.0;
pub const DEFAULT_POPUP_HEIGHT_LOGICAL: f32 = 440.0;
pub const RESIZE_EDGE_HIT_LOGICAL: f32 = 4.5;
pub const RESIZE_CORNER_HIT_LOGICAL: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHit {
    None,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizeCommitEvent {
    pub rect: PhysicalRect,
    pub logical_size: LogicalSize,
    pub dpi: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

fn sanitize_scale(dpi_scale: f32) -> f32 {
    if dpi_scale.is_finite() {
        dpi_scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

fn sanitize_logical_dim(val: f32, fallback: f32, min_val: f32) -> f32 {
    if val.is_finite() && val > 0.0 {
        val.max(min_val)
    } else {
        fallback.max(min_val)
    }
}

/// Pure 8-direction resize hit-test against a window's physical outer rect.
pub fn compute_resize_hit_test(
    rect: PhysicalRect,
    cursor: (i32, i32),
    dpi_scale: f32,
) -> ResizeHit {
    if rect.width <= 0 || rect.height <= 0 {
        return ResizeHit::None;
    }
    let right = rect.x.saturating_add(rect.width);
    let bottom = rect.y.saturating_add(rect.height);
    if cursor.0 < rect.x || cursor.0 >= right || cursor.1 < rect.y || cursor.1 >= bottom {
        return ResizeHit::None;
    }

    let scale = sanitize_scale(dpi_scale);
    let edge = ((RESIZE_EDGE_HIT_LOGICAL * scale).round() as i32)
        .max(4)
        .min((rect.width / 4).max(1))
        .min((rect.height / 4).max(1));
    let corner = ((RESIZE_CORNER_HIT_LOGICAL * scale).round() as i32)
        .max(edge)
        .min((rect.width / 3).max(edge))
        .min((rect.height / 3).max(edge));

    let dx_l = cursor.0 - rect.x;
    let dx_r = right - 1 - cursor.0;
    let dy_t = cursor.1 - rect.y;
    let dy_b = bottom - 1 - cursor.1;

    let near_left = dx_l < edge;
    let near_right = dx_r < edge;
    let near_top = dy_t < edge;
    let near_bottom = dy_b < edge;

    if (near_top && dx_l < corner) || (near_left && dy_t < corner) {
        return ResizeHit::TopLeft;
    }
    if (near_top && dx_r < corner) || (near_right && dy_t < corner) {
        return ResizeHit::TopRight;
    }
    if (near_bottom && dx_l < corner) || (near_left && dy_b < corner) {
        return ResizeHit::BottomLeft;
    }
    if (near_bottom && dx_r < corner) || (near_right && dy_b < corner) {
        return ResizeHit::BottomRight;
    }
    if near_left {
        return ResizeHit::Left;
    }
    if near_right {
        return ResizeHit::Right;
    }
    if near_top {
        return ResizeHit::Top;
    }
    if near_bottom {
        return ResizeHit::Bottom;
    }
    ResizeHit::None
}

/// Clamps an interactive resize rectangle (`WM_SIZING`) against `rcWork` and minimum logical size,
/// anchoring the opposite edge so dragging past a boundary never pushes the window off-screen.
#[allow(clippy::too_many_arguments)]
pub fn clamp_resize_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    candidate: PhysicalRect,
    edge: ResizeEdge,
) -> PhysicalRect {
    let work_w = work_right.saturating_sub(work_left).max(1);
    let work_h = work_bottom.saturating_sub(work_top).max(1);
    let scale = sanitize_scale(dpi_scale);
    let min_w = ((MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32)
        .max(1)
        .min(work_w);
    let min_h = ((MIN_POPUP_HEIGHT_LOGICAL * scale).round() as i32)
        .max(1)
        .min(work_h);

    let mut left = candidate.x;
    let mut top = candidate.y;
    let mut right = candidate.x.saturating_add(candidate.width.max(1));
    let mut bottom = candidate.y.saturating_add(candidate.height.max(1));

    let moves_left = matches!(
        edge,
        ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft
    );
    let moves_right = matches!(
        edge,
        ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight
    );
    let moves_top = matches!(
        edge,
        ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight
    );
    let moves_bottom = matches!(
        edge,
        ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight
    );

    if moves_left {
        let hi = right.saturating_sub(min_w).clamp(work_left, work_right);
        left = left.clamp(work_left, hi);
    }
    if moves_right {
        let lo = left.saturating_add(min_w).clamp(work_left, work_right);
        right = right.clamp(lo, work_right);
    }
    if moves_top {
        let hi = bottom.saturating_sub(min_h).clamp(work_top, work_bottom);
        top = top.clamp(work_top, hi);
    }
    if moves_bottom {
        let lo = top.saturating_add(min_h).clamp(work_top, work_bottom);
        bottom = bottom.clamp(lo, work_bottom);
    }

    let w = right.saturating_sub(left).clamp(min_w, work_w);
    let h = bottom.saturating_sub(top).clamp(min_h, work_h);
    let max_x = work_right.saturating_sub(w).max(work_left);
    let max_y = work_bottom.saturating_sub(h).max(work_top);
    let x = left.clamp(work_left, max_x);
    let y = top.clamp(work_top, max_y);

    PhysicalRect {
        x,
        y,
        width: w,
        height: h,
    }
}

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
        grab_offset_y_logical: f32,
    ) -> Option<PhysicalRect>;
    fn window_rect(&self, raw_handle: isize) -> Option<PhysicalRect>;
    fn cursor_screen_pos(&self) -> Option<(i32, i32)>;
    fn show_and_focus(&self, raw_handle: isize);
    fn hide_and_restore_focus(&self, raw_handle: isize, prev_foreground: Option<isize>);
    fn set_always_on_top(&self, raw_handle: isize, topmost: bool);
    fn configure_popup_chrome(&self, raw_handle: isize, exclude_from_capture: bool);
    fn trim_working_set(&self);
    fn is_on_battery(&self) -> bool;
    fn open_external_url(&self, url: &str) -> bool {
        crate::current::open_url_safe(url)
    }
    fn write_clipboard_text(
        &self,
        raw_handle: isize,
        text: &str,
        exclude_from_history: bool,
    ) -> Result<(), PlatformError> {
        crate::current::write_clipboard_text(
            (raw_handle != 0).then_some(raw_handle),
            text,
            exclude_from_history,
        )
    }
    fn window_corner_radius(&self, raw_handle: isize) -> f32 {
        crate::current::window_corner_radius(raw_handle)
    }
}

/// Pure anchor-aware positioning calculation inside `rcWork` with DPI-scaled margin.
fn clamp_rect_geometry(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
) -> (i32, i32, f32, i32, i32) {
    let work_w = work_right.saturating_sub(work_left).max(1);
    let work_h = work_bottom.saturating_sub(work_top).max(1);
    let scale = sanitize_scale(dpi_scale);
    let min_w = ((MIN_POPUP_WIDTH_LOGICAL * scale).round() as i32)
        .max(1)
        .min(work_w);
    let min_h = ((MIN_POPUP_HEIGHT_LOGICAL * scale).round() as i32)
        .max(1)
        .min(work_h);
    let lw = sanitize_logical_dim(
        logical_size.width,
        DEFAULT_POPUP_WIDTH_LOGICAL,
        MIN_POPUP_WIDTH_LOGICAL,
    );
    let lh = sanitize_logical_dim(
        logical_size.height,
        DEFAULT_POPUP_HEIGHT_LOGICAL,
        MIN_POPUP_HEIGHT_LOGICAL,
    );
    let w = ((lw * scale).round() as i32).clamp(min_w, work_w);
    let h = ((lh * scale).round() as i32).clamp(min_h, work_h);
    (work_w, work_h, scale, w, h)
}

pub fn compute_clamped_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
    anchor: WindowAnchor,
) -> PhysicalRect {
    let (work_w, work_h, scale, w, h) = clamp_rect_geometry(
        work_left,
        work_top,
        work_right,
        work_bottom,
        dpi_scale,
        logical_size,
    );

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

    let max_x = work_right.saturating_sub(w).max(work_left);
    let max_y = work_bottom.saturating_sub(h).max(work_top);
    PhysicalRect {
        x: raw_x.clamp(work_left, max_x),
        y: raw_y.clamp(work_top, max_y),
        width: w,
        height: h,
    }
}

/// Clamps a manually dragged/resized origin so the full window stays inside the target monitor's `rcWork`.
pub fn clamp_manual_monitor_rect(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi_scale: f32,
    logical_size: LogicalSize,
    origin: (i32, i32),
) -> PhysicalRect {
    let (_work_w, _work_h, _scale, w, h) = clamp_rect_geometry(
        work_left,
        work_top,
        work_right,
        work_bottom,
        dpi_scale,
        logical_size,
    );
    let max_x = work_right.saturating_sub(w).max(work_left);
    let max_y = work_bottom.saturating_sub(h).max(work_top);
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
    let (work_w, work_h, scale, w, h) = clamp_rect_geometry(
        work_left,
        work_top,
        work_right,
        work_bottom,
        dpi_scale,
        logical_size,
    );
    let bar_h = ((DRAG_BAR_HEIGHT_LOGICAL * scale).round() as i32).clamp(1, work_h);
    let min_visible_x = ((80.0 * scale).round() as i32).min(w).min(work_w);
    let min_x = work_left.saturating_sub(w.saturating_sub(min_visible_x));
    let max_x = work_right.saturating_sub(min_visible_x);
    let max_y = work_bottom.saturating_sub(bar_h).max(work_top);
    PhysicalRect {
        x: origin.0.clamp(min_x, max_x.max(min_x)),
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

pub const MAX_EXTERNAL_URL_BYTES: usize = 8192;

pub fn is_allowed_external_url(url: &str) -> bool {
    if url.is_empty()
        || url.len() > MAX_EXTERNAL_URL_BYTES
        || url.chars().any(|c| {
            c == '\0'
                || c == '\\'
                || c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
    {
        return false;
    }
    for prefix in ["https://", "http://", "mailto:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return !rest.is_empty();
        }
    }
    false
}

fn is_windows_reserved_device_stem(stem: &str) -> bool {
    let upper = stem.to_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM\u{00B9}"
            | "COM\u{00B2}"
            | "COM\u{00B3}"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT\u{00B9}"
            | "LPT\u{00B2}"
            | "LPT\u{00B3}"
    )
}

fn is_reparse_or_symlink(path: &std::path::Path) -> Result<bool, PlatformError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| PlatformError::Os {
        op: "validate_safe_local_image_path",
        detail: e.to_string(),
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        Ok(meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
    }
    #[cfg(not(windows))]
    {
        Ok(meta.file_type().is_symlink())
    }
}

/// Validates a relative local image path against `base_dir`, enforcing lexical safety,
/// strict containment inside canonical `base_dir`, and zero symlinks/junctions/reparse points
/// on any relative path component.
pub fn validate_safe_local_image_path(
    base_dir: &std::path::Path,
    rel_path: &str,
) -> Result<std::path::PathBuf, PlatformError> {
    if rel_path.is_empty()
        || rel_path.len() > MAX_EXTERNAL_URL_BYTES
        || rel_path.contains(['\0', '\\', ':'])
        || rel_path.starts_with('/')
        || rel_path.ends_with('/')
        || rel_path.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
    {
        return Err(PlatformError::Os {
            op: "validate_safe_local_image_path",
            detail: "unsafe local image path".to_owned(),
        });
    }
    let mut last_seg = "";
    for seg in rel_path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.ends_with('.') || seg.ends_with(' ') {
            return Err(PlatformError::Os {
                op: "validate_safe_local_image_path",
                detail: "unsafe path segment".to_owned(),
            });
        }
        let stem = seg.split('.').next().unwrap_or("");
        if stem.is_empty() || is_windows_reserved_device_stem(stem) {
            return Err(PlatformError::Os {
                op: "validate_safe_local_image_path",
                detail: "reserved device name in image path".to_owned(),
            });
        }
        last_seg = seg;
    }
    let Some((_, ext)) = last_seg.rsplit_once('.') else {
        return Err(PlatformError::Os {
            op: "validate_safe_local_image_path",
            detail: "missing image extension".to_owned(),
        });
    };
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    ) {
        return Err(PlatformError::Os {
            op: "validate_safe_local_image_path",
            detail: "disallowed image extension".to_owned(),
        });
    }

    let canon_base = std::fs::canonicalize(base_dir).map_err(|e| PlatformError::Os {
        op: "validate_safe_local_image_path",
        detail: e.to_string(),
    })?;
    let mut current = canon_base.clone();
    for seg in rel_path.split('/') {
        current.push(seg);
        if is_reparse_or_symlink(&current)? {
            return Err(PlatformError::Os {
                op: "validate_safe_local_image_path",
                detail: "ReparsePointRejected".to_owned(),
            });
        }
    }
    let canon_target = std::fs::canonicalize(&current).map_err(|e| PlatformError::Os {
        op: "validate_safe_local_image_path",
        detail: e.to_string(),
    })?;
    if !canon_target.starts_with(&canon_base) {
        return Err(PlatformError::Os {
            op: "validate_safe_local_image_path",
            detail: "path escapes base directory".to_owned(),
        });
    }
    let final_meta = std::fs::symlink_metadata(&canon_target).map_err(|e| PlatformError::Os {
        op: "validate_safe_local_image_path",
        detail: e.to_string(),
    })?;
    if !final_meta.file_type().is_file() {
        return Err(PlatformError::Os {
            op: "validate_safe_local_image_path",
            detail: "image target is not a regular file".to_owned(),
        });
    }
    Ok(canon_target)
}

#[cfg(test)]
mod url_tests {
    use super::{is_allowed_external_url, validate_safe_local_image_path};

    #[test]
    fn local_image_path_guard_rejects_traversal_reserved_and_allows_valid_relative() {
        let dir = std::env::temp_dir().join(format!("scratchpad_img_guard_{}", std::process::id()));
        let assets = dir.join("assets");
        let _ = std::fs::create_dir_all(&assets);
        let pic = assets.join("ok.png");
        let _ = std::fs::write(&pic, b"\x89PNG\r\n\x1a\n");

        assert!(validate_safe_local_image_path(&dir, "assets/ok.png").is_ok());
        let fake_dir = assets.join("dir.png");
        let _ = std::fs::create_dir_all(&fake_dir);
        assert!(validate_safe_local_image_path(&dir, "assets/dir.png").is_err());

        for bad in [
            "",
            "../ok.png",
            "assets/../../ok.png",
            "/etc/passwd.png",
            r"assets\ok.png",
            "C:/assets/ok.png",
            "https://example.com/a.png",
            "assets/CON.png",
            "assets/COM0.png",
            "assets/COM\u{00B9}.png",
            "assets/LPT\u{00B2}.png",
            "assets/\u{202E}gnp.png",
            "assets/ok.png:ads",
            "assets/ok.svg",
            "assets/ok.png.",
        ] {
            assert!(
                validate_safe_local_image_path(&dir, bad).is_err(),
                "expected reject for {bad:?}"
            );
        }
        #[cfg(windows)]
        {
            let outside = std::env::temp_dir()
                .join(format!("scratchpad_img_outside_{}.png", std::process::id()));
            let _ = std::fs::write(&outside, b"\x89PNG\r\n\x1a\n");
            let link = assets.join("escape.png");
            if std::os::windows::fs::symlink_file(&outside, &link).is_ok() {
                assert!(validate_safe_local_image_path(&dir, "assets/escape.png").is_err());
            }
            let _ = std::fs::remove_file(&outside);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allowed_external_url_rejects_whitespace_and_bare_schemes() {
        let too_long = format!("https://example.com/{}", "a".repeat(8192));
        for bad in [
            " https://a.com",
            "https://a.com ",
            "https://a.com/x y",
            "https://a.com/\tfoo",
            "https://",
            "http://",
            "mailto:",
            "https://a.com/\0",
            "javascript:alert(1)",
            "file:///etc/passwd",
            too_long.as_str(),
        ] {
            assert!(!is_allowed_external_url(bad), "expected reject for {bad:?}");
        }
        for good in [
            "http://a",
            "https://example.org/a(b)",
            "mailto:user@example.com",
        ] {
            assert!(
                is_allowed_external_url(good),
                "expected accept for {good:?}"
            );
        }
    }

    #[test]
    fn reveal_path_rejects_missing_or_non_directory_paths() {
        let missing = std::env::temp_dir().join(format!(
            "scratchpad_missing_dir_{}_{}",
            std::process::id(),
            99999
        ));
        assert!(!crate::reveal_path_in_file_manager(&missing));

        let file =
            std::env::temp_dir().join(format!("scratchpad_reveal_file_{}.txt", std::process::id()));
        let _ = std::fs::write(&file, b"hello");
        assert!(!crate::reveal_path_in_file_manager(&file));
        let _ = std::fs::remove_file(&file);
    }
}

/// Unified platform facade selecting the active OS adapter (`windows` or `macos`).
#[cfg(windows)]
pub mod current {
    pub use crate::windows::{
        HotkeyService, SingleInstanceGuard, SingleInstanceOutcome,
        Win32WindowController as PlatformWindowController,
        WindowsStartupRegistrar as PlatformStartupRegistrar, double_click_metrics_for_dpi,
        init_process_windows as init_process,
        install_popup_resize_subclass as install_popup_resize_hook, open_url_safe, process_cpu_ms,
        process_memory_snapshot, qpc_elapsed_ms, qpc_now, query_accessibility_settings,
        request_running_instance_quit, reveal_path_in_file_manager, write_cli_stdout,
        write_clipboard_text,
    };
    use crate::{SystemIntegrationReport, SystemSettingsPane};

    pub fn is_accessibility_trusted() -> bool {
        true
    }

    pub fn request_accessibility_permission() -> bool {
        true
    }

    pub fn open_system_settings(_pane: SystemSettingsPane) -> bool {
        false
    }

    pub fn window_corner_radius(_raw_handle: isize) -> f32 {
        8.0
    }

    pub fn query_system_integration(
        status_bar_active: bool,
        status_bar_visible: bool,
        hotkey_registered: bool,
        _hotkey_label: &str,
        login_item_enabled: bool,
    ) -> SystemIntegrationReport {
        SystemIntegrationReport {
            platform_name: "Windows",
            status_bar_active,
            status_bar_visible,
            accessibility_trusted: true,
            hotkey_registered,
            login_item_enabled,
            items: Vec::new(),
        }
    }

    pub fn launched_as_login_item() -> bool {
        false
    }

    pub fn is_window_foreground(hwnd: isize, prev_fg: isize) -> bool {
        prev_fg == hwnd
    }

    pub fn window_coord_scale(window_scale_factor: f32) -> f32 {
        window_scale_factor.max(0.5)
    }
}

#[cfg(target_os = "macos")]
pub mod current {
    pub use crate::macos::{
        HotkeyService, MacStartupRegistrar as PlatformStartupRegistrar,
        MacWindowController as PlatformWindowController, SingleInstanceGuard,
        SingleInstanceOutcome, double_click_metrics_for_dpi, init_process_macos as init_process,
        install_popup_resize_observer as install_popup_resize_hook, is_accessibility_trusted,
        launched_as_login_item, ns_window_from_ns_view, open_system_settings, open_url_safe,
        process_cpu_ms, process_memory_snapshot, qpc_elapsed_ms, qpc_now,
        query_accessibility_settings, query_system_integration, request_accessibility_permission,
        request_running_instance_quit, reveal_path_in_file_manager, window_corner_radius,
        write_cli_stdout, write_clipboard_text,
    };

    pub fn is_window_foreground(hwnd: isize, prev_fg: isize) -> bool {
        prev_fg == 0 && crate::macos::is_window_key(hwnd)
    }

    pub fn window_coord_scale(_window_scale_factor: f32) -> f32 {
        1.0
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub mod current {
    pub use crate::portable_adapter::{
        HotkeyService, PortableStartupRegistrar as PlatformStartupRegistrar,
        PortableWindowController as PlatformWindowController, SingleInstanceGuard,
        SingleInstanceOutcome, init_process,
        install_popup_resize_subclass as install_popup_resize_hook,
        monotonic_elapsed_ms as qpc_elapsed_ms, monotonic_now as qpc_now, open_url_safe,
        process_cpu_ms, process_memory_snapshot, query_accessibility_settings,
        request_running_instance_quit, reveal_path_in_file_manager, write_cli_stdout,
        write_clipboard_text,
    };
    use crate::{DoubleClickMetrics, SystemIntegrationReport, SystemSettingsPane};

    pub fn double_click_metrics_for_dpi(_dpi: u32) -> DoubleClickMetrics {
        DoubleClickMetrics::default()
    }

    pub fn is_accessibility_trusted() -> bool {
        true
    }

    pub fn request_accessibility_permission() -> bool {
        true
    }

    pub fn open_system_settings(_pane: SystemSettingsPane) -> bool {
        false
    }

    pub fn window_corner_radius(_raw_handle: isize) -> f32 {
        8.0
    }

    pub fn query_system_integration(
        status_bar_active: bool,
        status_bar_visible: bool,
        hotkey_registered: bool,
        _hotkey_label: &str,
        login_item_enabled: bool,
    ) -> SystemIntegrationReport {
        SystemIntegrationReport {
            platform_name: "Linux",
            status_bar_active,
            status_bar_visible,
            accessibility_trusted: true,
            hotkey_registered,
            login_item_enabled,
            items: Vec::new(),
        }
    }

    pub fn launched_as_login_item() -> bool {
        false
    }

    pub fn is_window_foreground(hwnd: isize, prev_fg: isize) -> bool {
        prev_fg == hwnd
    }

    pub fn window_coord_scale(window_scale_factor: f32) -> f32 {
        window_scale_factor.max(0.5)
    }
}
