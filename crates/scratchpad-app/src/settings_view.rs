use crate::sync_coordinator::SyncUiController;
use crate::theme::{Theme, as_hsla};
use crate::theme_catalog::{self, CatalogEntry, ThemePolarity};
use gpui::{
    App, Context, FocusHandle, Focusable, Font, FontStyle, FontWeight, KeyBinding, KeyDownEvent,
    MouseButton, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Window, accesskit, actions,
    div, prelude::*, px,
};
#[cfg(target_os = "macos")]
use scratchpad_platform::IntegrationCheckState;
use scratchpad_platform::current::{
    pick_sync_folder, reveal_path_in_file_manager, write_clipboard_secret_text,
};
use scratchpad_platform::{StartupRegistrar, SystemIntegrationReport, SystemSettingsPane};
use scratchpad_storage::{AppSettings, ThemeId, WindowCorner};
use scratchpad_sync_core::{DeviceId, SyncHealth, SyncStatusSnapshot, hex_encode};
use std::path::PathBuf;
use std::sync::Arc;

pub trait SystemIntegrationController: Send + Sync {
    fn query_report(&self, launch_at_login: bool) -> SystemIntegrationReport;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn trigger_action(&self, item_id: &str) -> Result<Option<String>, String>;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn open_settings_pane(&self, pane: SystemSettingsPane);
}

const WINDOW_CORNER_OPTIONS: [WindowCorner; 5] = [
    WindowCorner::BottomLeft,
    WindowCorner::BottomRight,
    WindowCorner::TopLeft,
    WindowCorner::TopRight,
    WindowCorner::Center,
];

const RAIL_WIDTH: f32 = 184.0;
const SECTION_GAP: f32 = 16.0;
const CARD_PAD: f32 = 16.0;
const DROPDOWN_MAX_HEIGHT: f32 = 196.0;
const DROPDOWN_MAX_WIDTH: f32 = 248.0;
const DROPDOWN_LIST_WIDTH: f32 = 220.0;

actions!(
    scratchpad_settings,
    [
        NavUp,
        NavDown,
        NavPrevSection,
        NavNextSection,
        NavHome,
        NavEnd,
        ActivateControl,
        ActivateSpace,
        CloseSettings,
        FocusNext,
        FocusPrev,
    ]
);

pub fn bind_settings_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let close_key = "cmd-w";
    #[cfg(not(target_os = "macos"))]
    let close_key = "ctrl-w";

    cx.bind_keys([
        KeyBinding::new("up", NavUp, Some("Settings")),
        KeyBinding::new("down", NavDown, Some("Settings")),
        KeyBinding::new("left", NavPrevSection, Some("Settings")),
        KeyBinding::new("right", NavNextSection, Some("Settings")),
        KeyBinding::new("home", NavHome, Some("Settings")),
        KeyBinding::new("end", NavEnd, Some("Settings")),
        KeyBinding::new("enter", ActivateControl, Some("Settings")),
        KeyBinding::new("space", ActivateSpace, Some("Settings")),
        KeyBinding::new("escape", CloseSettings, Some("Settings")),
        KeyBinding::new(close_key, CloseSettings, Some("Settings")),
        KeyBinding::new("tab", FocusNext, Some("Settings")),
        KeyBinding::new("shift-tab", FocusPrev, Some("Settings")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    #[cfg(target_os = "macos")]
    Permissions,
    Typography,
    Appearance,
    Sync,
    ShortcutsPrivacy,
}

impl SettingsSection {
    #[cfg(target_os = "macos")]
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Permissions,
        Self::Typography,
        Self::Appearance,
        Self::Sync,
        Self::ShortcutsPrivacy,
    ];

    #[cfg(not(target_os = "macos"))]
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Typography,
        Self::Appearance,
        Self::Sync,
        Self::ShortcutsPrivacy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            #[cfg(target_os = "macos")]
            Self::Permissions => "Permissions",
            Self::Typography => "Typography",
            Self::Appearance => "Appearance",
            Self::Sync => "Sync",
            Self::ShortcutsPrivacy => "Keybinds",
        }
    }

    pub fn window_title(self) -> String {
        format!("Scratchpad Settings — {}", self.label())
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    pub fn from_index(idx: usize) -> Self {
        Self::ALL[idx.min(Self::ALL.len() - 1)]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenDropdown {
    None,
    FontFamily,
    FontSize,
    FontWeight,
    ContentWidth,
}

const FONT_SIZE_OPTIONS: [f32; 10] = [11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 22.0, 24.0];
const FONT_WEIGHT_OPTIONS: [(u16, &str); 5] = [
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "Semibold"),
    (700, "Bold"),
];
const CONTENT_WIDTH_OPTIONS: [(f32, &str); 6] = [
    (0.0, "Auto"),
    (360.0, "Compact (360 px)"),
    (420.0, "Narrow (420 px)"),
    (480.0, "Medium (480 px)"),
    (540.0, "Comfortable (540 px)"),
    (680.0, "Wide (680 px)"),
];

#[cfg(target_os = "macos")]
const FALLBACK_FONTS: [&str; 6] = [
    ".SystemUIFont",
    "Helvetica Neue",
    "Avenir Next",
    "Georgia",
    "Menlo",
    "SF Mono",
];

#[cfg(not(target_os = "macos"))]
const FALLBACK_FONTS: [&str; 6] = [
    "Segoe UI Variable Text",
    "Segoe UI",
    "Calibri",
    "Georgia",
    "Cascadia Mono",
    "Consolas",
];

#[cfg(target_os = "macos")]
const PREVIEW_MONO_FONT: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const PREVIEW_MONO_FONT: &str = "Cascadia Mono";

fn display_font_name(raw: &str) -> &str {
    if raw == ".SystemUIFont" {
        "System UI"
    } else {
        raw
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Rail,
    Content,
}

pub type ApplySettingsFn = Arc<dyn Fn(AppSettings, &mut App) + Send + Sync>;
pub type CloseSettingsFn = Arc<dyn Fn() + Send + Sync>;

pub struct SettingsView {
    pub focus_handle: FocusHandle,
    dropdown_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    pub section: SettingsSection,
    focus_zone: FocusZone,
    pub settings: AppSettings,
    pub os_high_contrast: bool,
    pub font_families: Vec<String>,
    pub open_dropdown: OpenDropdown,
    pub focused_control: usize,
    pub dropdown_cursor: usize,
    pub typeahead: String,
    pub startup_error: Option<String>,
    pub hotkey_error: Option<String>,
    pub hotkey_label: String,
    pub integration_report: SystemIntegrationReport,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub integration_feedback: Option<(String, bool)>,
    pub integration_controller: Arc<dyn SystemIntegrationController>,
    pub sync_controller: Option<Arc<dyn SyncUiController>>,
    pub sync_status: SyncStatusSnapshot,
    pub sync_encrypt_new: bool,
    pub sync_pending_join_folder: Option<PathBuf>,
    pub sync_recovery_input: String,
    pub sync_recovery_focused: bool,
    pub sync_new_recovery_key: Option<String>,
    pub sync_feedback: Option<(String, bool)>,
    pub startup_registrar: Arc<dyn StartupRegistrar>,
    pub on_apply: ApplySettingsFn,
    pub on_close: CloseSettingsFn,
}

impl SettingsView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        initial_settings: AppSettings,
        initial_section: SettingsSection,
        os_high_contrast: bool,
        hotkey_label: String,
        hotkey_error: Option<String>,
        startup_registrar: Arc<dyn StartupRegistrar>,
        integration_controller: Arc<dyn SystemIntegrationController>,
        sync_controller: Option<Arc<dyn SyncUiController>>,
        on_apply: ApplySettingsFn,
        on_close: CloseSettingsFn,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut settings = initial_settings.sanitized();
        let mut startup_error = None;
        if let Ok(exe) = std::env::current_exe() {
            match startup_registrar.is_enabled(&exe) {
                Ok(enabled) => settings.launch_at_login = enabled,
                Err(err) => startup_error = Some(format!("Couldn't check startup setting: {err}")),
            }
        }

        let font_families = enumerate_fonts(cx);
        let integration_report = integration_controller.query_report(settings.launch_at_login);
        let sync_status = sync_controller
            .as_ref()
            .map(|c| c.status())
            .unwrap_or_default();

        Self {
            focus_handle: cx.focus_handle(),
            dropdown_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
            section: initial_section,
            focus_zone: FocusZone::Rail,
            settings,
            os_high_contrast,
            font_families,
            open_dropdown: OpenDropdown::None,
            focused_control: 0,
            dropdown_cursor: 0,
            typeahead: String::new(),
            startup_error,
            hotkey_error,
            hotkey_label,
            integration_report,
            integration_feedback: None,
            integration_controller,
            sync_controller,
            sync_status,
            sync_encrypt_new: true,
            sync_pending_join_folder: None,
            sync_recovery_input: String::new(),
            sync_recovery_focused: false,
            sync_new_recovery_key: None,
            sync_feedback: None,
            startup_registrar,
            on_apply,
            on_close,
        }
    }

    pub fn refresh_sync_status(&mut self, cx: &mut Context<Self>) {
        if let Some(ref ctrl) = self.sync_controller {
            self.sync_status = ctrl.status();
            cx.notify();
        }
    }

    fn sync_choose_folder(&mut self, cx: &mut Context<Self>) {
        let Some(ctrl) = self.sync_controller.clone() else {
            self.sync_feedback = Some(("Sync engine is unavailable.".to_owned(), true));
            cx.notify();
            return;
        };
        let Some(folder) = pick_sync_folder(
            "Choose a Sync Folder (iCloud Drive, OneDrive, Dropbox, Syncthing, or Git)",
        ) else {
            return;
        };
        match ctrl.inspect_folder(&folder) {
            Ok(Some(marker)) if marker.encrypted => {
                self.sync_pending_join_folder = Some(folder);
                self.sync_recovery_input.clear();
                self.sync_recovery_focused = true;
                self.sync_feedback = Some((
                    "Encrypted Scratchpad vault found. Paste your Recovery Key (SPV1-...) to join."
                        .to_owned(),
                    false,
                ));
            }
            Ok(Some(_plain_marker)) => match ctrl.join_existing_vault(folder, None) {
                Ok(msg) => {
                    self.sync_pending_join_folder = None;
                    self.sync_new_recovery_key = None;
                    self.sync_status = ctrl.status();
                    self.sync_feedback = Some((msg, false));
                }
                Err(err) => {
                    self.sync_feedback = Some((format!("Couldn't join sync folder: {err}"), true));
                }
            },
            Ok(None) => match ctrl.init_new_vault(folder, self.sync_encrypt_new) {
                Ok(recovery_key) => {
                    self.sync_pending_join_folder = None;
                    self.sync_new_recovery_key = recovery_key;
                    self.sync_status = ctrl.status();
                    let msg = if self.sync_new_recovery_key.is_some() {
                        "Encrypted Sync Folder ready. Save your Recovery Key below — it is shown once."
                            .to_owned()
                    } else {
                        "Unencrypted Sync Folder ready.".to_owned()
                    };
                    self.sync_feedback = Some((msg, false));
                }
                Err(err) => {
                    self.sync_feedback =
                        Some((format!("Couldn't initialize sync folder: {err}"), true));
                }
            },
            Err(err) => {
                self.sync_feedback = Some((format!("Couldn't inspect folder: {err}"), true));
            }
        }
        cx.notify();
    }

    fn sync_submit_join(&mut self, cx: &mut Context<Self>) {
        let Some(ctrl) = self.sync_controller.clone() else {
            return;
        };
        let Some(folder) = self.sync_pending_join_folder.clone() else {
            return;
        };
        let key = self.sync_recovery_input.trim().to_owned();
        if key.is_empty() {
            self.sync_feedback = Some(("Paste your SPV1-... Recovery Key first.".to_owned(), true));
            cx.notify();
            return;
        }
        match ctrl.join_existing_vault(folder, Some(&key)) {
            Ok(msg) => {
                self.sync_pending_join_folder = None;
                self.sync_recovery_input.clear();
                self.sync_recovery_focused = false;
                self.sync_status = ctrl.status();
                self.sync_feedback = Some((msg, false));
            }
            Err(err) => {
                self.sync_feedback = Some((format!("Couldn't unlock vault: {err}"), true));
            }
        }
        cx.notify();
    }

    fn sync_run_now(&mut self, cx: &mut Context<Self>) {
        let Some(ctrl) = self.sync_controller.clone() else {
            return;
        };
        match ctrl.sync_now() {
            Ok(msg) => {
                self.sync_status = ctrl.status();
                self.sync_feedback = Some((msg, false));
            }
            Err(err) => {
                self.sync_status = ctrl.status();
                self.sync_feedback = Some((format!("Sync error: {err}"), true));
            }
        }
        cx.notify();
    }

    fn sync_disconnect(&mut self, cx: &mut Context<Self>) {
        let Some(ctrl) = self.sync_controller.clone() else {
            return;
        };
        match ctrl.disconnect() {
            Ok(()) => {
                self.sync_new_recovery_key = None;
                self.sync_pending_join_folder = None;
                self.sync_recovery_input.clear();
                self.sync_status = ctrl.status();
                self.sync_feedback = Some((
                    "Disconnected from Sync Folder. All local notes remain safely on this device."
                        .to_owned(),
                    false,
                ));
            }
            Err(err) => {
                self.sync_feedback = Some((format!("Couldn't disconnect: {err}"), true));
            }
        }
        cx.notify();
    }

    fn sync_revoke_device(&mut self, device_id: DeviceId, cx: &mut Context<Self>) {
        let Some(ctrl) = self.sync_controller.clone() else {
            return;
        };
        match ctrl.revoke_device(device_id) {
            Ok(new_epoch) => {
                self.sync_status = ctrl.status();
                self.sync_feedback = Some((
                    format!(
                        "Device revoked and vault rotated to epoch {new_epoch}. Future edits can no longer be read by that device."
                    ),
                    false,
                ));
            }
            Err(err) => {
                self.sync_feedback = Some((format!("Couldn't revoke device: {err}"), true));
            }
        }
        cx.notify();
    }

    pub fn select_section(
        &mut self,
        next: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_section(next, window, cx);
        self.refresh_integration_status(cx);
    }

    pub fn refresh_integration_status(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Ok(exe) = std::env::current_exe()
            && let Ok(enabled) = self.startup_registrar.is_enabled(&exe)
            && enabled != self.settings.launch_at_login
        {
            self.settings.launch_at_login = enabled;
            changed = true;
        }
        let next = self
            .integration_controller
            .query_report(self.settings.launch_at_login);
        if next != self.integration_report {
            changed = true;
        }
        if next.hotkey_registered {
            self.hotkey_error = None;
        }
        self.integration_report = next;
        if changed {
            cx.notify();
        }
    }

    #[cfg(target_os = "macos")]
    fn run_integration_action(&mut self, item_id: &'static str, cx: &mut Context<Self>) {
        if item_id == "login_item" {
            match std::env::current_exe() {
                Ok(exe) => match self.startup_registrar.set_enabled(true, &exe) {
                    Ok(()) => {
                        let enabled = self.startup_registrar.is_enabled(&exe).unwrap_or(false);
                        self.settings.launch_at_login = enabled;
                        self.startup_error = None;
                        self.integration_report = self.integration_controller.query_report(enabled);
                        self.emit_change(cx);
                        if enabled {
                            self.integration_feedback = Some((
                                "Launch at login enabled via macOS Login Items.".to_owned(),
                                false,
                            ));
                        } else {
                            self.integration_feedback = Some((
                                "macOS needs approval in Login Items — opened System Settings."
                                    .to_owned(),
                                false,
                            ));
                        }
                    }
                    Err(err) => {
                        let msg = format!("Couldn't enable Launch at login: {err}");
                        self.startup_error = Some(msg.clone());
                        self.integration_feedback = Some((msg, true));
                    }
                },
                Err(err) => {
                    let msg = format!("Couldn't locate Scratchpad executable: {err}");
                    self.startup_error = Some(msg.clone());
                    self.integration_feedback = Some((msg, true));
                }
            }
            cx.notify();
            return;
        }
        match self.integration_controller.trigger_action(item_id) {
            Ok(msg) => {
                self.integration_feedback = msg.map(|m| (m, false));
            }
            Err(err) => {
                self.integration_feedback = Some((err, true));
            }
        }
        self.integration_report = self
            .integration_controller
            .query_report(self.settings.launch_at_login);
        if self.integration_report.hotkey_registered {
            self.hotkey_error = None;
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn open_integration_pane(&mut self, pane: SystemSettingsPane, cx: &mut Context<Self>) {
        self.integration_controller.open_settings_pane(pane);
        self.integration_feedback = Some((
            "Opened macOS System Settings — status refreshes automatically when you return."
                .to_owned(),
            false,
        ));
        cx.notify();
    }

    pub fn effective_theme(&self) -> Theme {
        Theme::effective(&self.settings.theme_id, self.os_high_contrast)
    }

    fn appearance_themes() -> Vec<&'static CatalogEntry> {
        theme_catalog::grouped_entries()
    }

    fn scroll_appearance_card_into_view(&self, idx: usize) {
        // Approximate row Y offset so keyboard navigation keeps focused cards visible.
        let themes = Self::appearance_themes();
        let Some(target) = themes.get(idx) else {
            return;
        };
        let mut y = 61.0_f32 + if self.os_high_contrast { 72.0 } else { 0.0 };
        for pol in ThemePolarity::ALL {
            let group_len = themes.iter().filter(|e| e.polarity == pol).count();
            if group_len == 0 {
                continue;
            }
            y += 24.0;
            if target.polarity == pol {
                let local = themes
                    .iter()
                    .filter(|e| e.polarity == pol)
                    .position(|e| e.id == target.id)
                    .unwrap_or(0);
                let row = local / 2;
                let row_y = y + (row as f32) * 80.0;
                let max_y = f32::from(self.content_scroll.max_offset().y).max(0.0);
                let target_scroll = (row_y - 96.0).clamp(0.0, max_y);
                self.content_scroll
                    .set_offset(gpui::point(px(0.0), px(-target_scroll)));
                return;
            }
            let rows = group_len.div_ceil(2);
            y += (rows as f32) * 80.0 + 8.0;
        }
    }

    fn set_section(&mut self, next: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        if self.section != next {
            self.section = next;
            self.focused_control = 0;
            self.close_dropdown();
            self.content_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
            window.set_window_title(&next.window_title());
            cx.notify();
        }
    }

    fn control_count(&self) -> usize {
        match self.section {
            SettingsSection::General => 1 + WINDOW_CORNER_OPTIONS.len(),
            #[cfg(target_os = "macos")]
            SettingsSection::Permissions => self.integration_report.items.len(),
            SettingsSection::Typography => 4,
            SettingsSection::Appearance => Self::appearance_themes().len(),
            SettingsSection::Sync => {
                if self.sync_status.enabled {
                    3
                } else {
                    2
                }
            }
            SettingsSection::ShortcutsPrivacy => 0,
        }
    }

    fn dropdown_len(&self, dd: OpenDropdown) -> usize {
        match dd {
            OpenDropdown::None => 0,
            OpenDropdown::FontFamily => self.font_families.len(),
            OpenDropdown::FontSize => FONT_SIZE_OPTIONS.len(),
            OpenDropdown::FontWeight => FONT_WEIGHT_OPTIONS.len(),
            OpenDropdown::ContentWidth => CONTENT_WIDTH_OPTIONS.len(),
        }
    }

    fn close_dropdown(&mut self) {
        self.open_dropdown = OpenDropdown::None;
        self.typeahead.clear();
    }

    fn emit_change(&self, cx: &mut Context<Self>) {
        let clean = self.settings.clone().sanitized();
        let cb = self.on_apply.clone();
        cb(clean, cx);
    }

    fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let desired = !self.settings.launch_at_login;
        match std::env::current_exe() {
            Ok(exe) => match self.startup_registrar.set_enabled(desired, &exe) {
                Ok(()) => {
                    let actual = self.startup_registrar.is_enabled(&exe).unwrap_or(desired);
                    self.settings.launch_at_login = actual;
                    self.startup_error = None;
                    self.integration_report = self.integration_controller.query_report(actual);
                    self.emit_change(cx);
                }
                Err(err) => {
                    self.startup_error = Some(format!("Couldn't update startup setting: {err}"));
                }
            },
            Err(err) => {
                self.startup_error = Some(format!("Couldn't find Scratchpad: {err}"));
            }
        }
        cx.notify();
    }

    fn open_dd(&mut self, dd: OpenDropdown, cx: &mut Context<Self>) {
        if self.open_dropdown == dd {
            self.close_dropdown();
            cx.notify();
            return;
        }
        self.open_dropdown = dd;
        self.typeahead.clear();
        self.dropdown_cursor = match dd {
            OpenDropdown::FontFamily => self
                .font_families
                .iter()
                .position(|f| f.eq_ignore_ascii_case(&self.settings.font_family))
                .unwrap_or(0),
            OpenDropdown::FontSize => FONT_SIZE_OPTIONS
                .iter()
                .position(|&s| (s - self.settings.font_size).abs() < 0.1)
                .unwrap_or(3),
            OpenDropdown::FontWeight => FONT_WEIGHT_OPTIONS
                .iter()
                .position(|&(w, _)| w == self.settings.font_weight)
                .unwrap_or(1),
            OpenDropdown::ContentWidth => CONTENT_WIDTH_OPTIONS
                .iter()
                .position(|&(w, _)| (w - self.settings.content_max_width).abs() < 1.0)
                .unwrap_or(4),
            OpenDropdown::None => 0,
        };
        self.dropdown_scroll.scroll_to_item(self.dropdown_cursor);
        cx.notify();
    }

    fn commit_dropdown(&mut self, dd: OpenDropdown, index: usize, cx: &mut Context<Self>) {
        match dd {
            OpenDropdown::FontFamily => {
                if let Some(fam) = self.font_families.get(index) {
                    self.settings.font_family = fam.clone();
                }
            }
            OpenDropdown::FontSize => {
                if let Some(&sz) = FONT_SIZE_OPTIONS.get(index) {
                    self.settings.font_size = sz;
                }
            }
            OpenDropdown::FontWeight => {
                if let Some(&(w, _)) = FONT_WEIGHT_OPTIONS.get(index) {
                    self.settings.font_weight = w;
                }
            }
            OpenDropdown::ContentWidth => {
                if let Some(&(w, _)) = CONTENT_WIDTH_OPTIONS.get(index) {
                    self.settings.content_max_width = w;
                }
            }
            OpenDropdown::None => return,
        }
        self.close_dropdown();
        self.emit_change(cx);
        cx.notify();
    }

    fn select_theme(&mut self, id: ThemeId, cx: &mut Context<Self>) {
        self.settings.theme_id = id.resolve_known(theme_catalog::is_known_theme_id);
        self.emit_change(cx);
        cx.notify();
    }

    fn select_window_corner(&mut self, corner: WindowCorner, cx: &mut Context<Self>) {
        self.settings.window_corner = corner.normalized();
        self.emit_change(cx);
        cx.notify();
    }

    fn run_activate(&mut self, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            let dd = self.open_dropdown;
            let idx = self.dropdown_cursor;
            self.commit_dropdown(dd, idx, cx);
            return;
        }
        if self.focus_zone == FocusZone::Rail {
            if self.control_count() > 0 {
                self.focus_zone = FocusZone::Content;
                self.focused_control = 0;
                if self.section == SettingsSection::Appearance {
                    self.scroll_appearance_card_into_view(0);
                }
                cx.notify();
            }
            return;
        }
        match self.section {
            SettingsSection::General => {
                if self.focused_control == 0 {
                    self.toggle_launch_at_login(cx);
                } else if let Some(&corner) =
                    WINDOW_CORNER_OPTIONS.get(self.focused_control.saturating_sub(1))
                {
                    self.select_window_corner(corner, cx);
                }
            }
            #[cfg(target_os = "macos")]
            SettingsSection::Permissions => {
                if let Some(item) = self
                    .integration_report
                    .items
                    .get(self.focused_control)
                    .cloned()
                {
                    if item.primary_action_label.is_some() {
                        self.run_integration_action(item.id, cx);
                    } else if let Some(pane) = item.settings_pane {
                        self.open_integration_pane(pane, cx);
                    }
                }
            }
            SettingsSection::Typography => match self.focused_control {
                0 => self.open_dd(OpenDropdown::FontFamily, cx),
                1 => self.open_dd(OpenDropdown::FontSize, cx),
                2 => self.open_dd(OpenDropdown::FontWeight, cx),
                3 => self.open_dd(OpenDropdown::ContentWidth, cx),
                _ => {}
            },
            SettingsSection::Appearance => {
                if let Some(entry) = Self::appearance_themes().get(self.focused_control) {
                    self.select_theme(entry.id.clone(), cx);
                }
            }
            SettingsSection::Sync => {
                if self.sync_status.enabled {
                    match self.focused_control {
                        0 => self.sync_run_now(cx),
                        1 => {
                            if let Some(ref p) = self.sync_status.sync_folder {
                                let _ = reveal_path_in_file_manager(p);
                            }
                        }
                        2 => self.sync_disconnect(cx),
                        _ => {}
                    }
                } else {
                    match self.focused_control {
                        0 => {
                            self.sync_encrypt_new = !self.sync_encrypt_new;
                            cx.notify();
                        }
                        1 => self.sync_choose_folder(cx),
                        _ => {}
                    }
                }
            }
            SettingsSection::ShortcutsPrivacy => {}
        }
    }

    fn apply_typeahead_match(&mut self) {
        if !self.typeahead.is_empty()
            && let Some(pos) = self
                .font_families
                .iter()
                .position(|f| f.to_lowercase().starts_with(&self.typeahead))
        {
            self.dropdown_cursor = pos;
            self.dropdown_scroll.scroll_to_item(pos);
        }
    }

    fn on_nav_up(&mut self, _: &NavUp, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            if self.dropdown_cursor > 0 {
                self.dropdown_cursor -= 1;
                self.dropdown_scroll.scroll_to_item(self.dropdown_cursor);
            }
            cx.notify();
            return;
        }
        match self.focus_zone {
            FocusZone::Rail => {
                let idx = self.section.index();
                if idx > 0 {
                    self.set_section(SettingsSection::from_index(idx - 1), w, cx);
                }
            }
            FocusZone::Content => {
                if self.section == SettingsSection::ShortcutsPrivacy {
                    self.scroll_content_by(48.0);
                    cx.notify();
                } else if self.focused_control > 0 {
                    self.focused_control -= 1;
                    if self.section == SettingsSection::Appearance {
                        self.scroll_appearance_card_into_view(self.focused_control);
                    }
                    cx.notify();
                }
            }
        }
    }

    fn on_nav_down(&mut self, _: &NavDown, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            let len = self.dropdown_len(self.open_dropdown);
            if len > 0 && self.dropdown_cursor + 1 < len {
                self.dropdown_cursor += 1;
                self.dropdown_scroll.scroll_to_item(self.dropdown_cursor);
            }
            cx.notify();
            return;
        }
        match self.focus_zone {
            FocusZone::Rail => {
                let idx = self.section.index();
                if idx + 1 < SettingsSection::ALL.len() {
                    self.set_section(SettingsSection::from_index(idx + 1), w, cx);
                }
            }
            FocusZone::Content => {
                if self.section == SettingsSection::ShortcutsPrivacy {
                    self.scroll_content_by(-48.0);
                    cx.notify();
                } else {
                    let max = self.control_count();
                    if max > 0 && self.focused_control + 1 < max {
                        self.focused_control += 1;
                        if self.section == SettingsSection::Appearance {
                            self.scroll_appearance_card_into_view(self.focused_control);
                        }
                        cx.notify();
                    }
                }
            }
        }
    }

    fn scroll_content_by(&self, dy: f32) {
        let cur = self.content_scroll.offset();
        let max_y = f32::from(self.content_scroll.max_offset().y).max(0.0);
        let next_y = (f32::from(cur.y) + dy).clamp(-max_y, 0.0);
        self.content_scroll
            .set_offset(gpui::point(cur.x, px(next_y)));
    }

    fn on_nav_home(&mut self, _: &NavHome, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.dropdown_cursor = 0;
            self.dropdown_scroll.scroll_to_item(0);
            cx.notify();
        } else if self.focus_zone == FocusZone::Rail {
            self.set_section(SettingsSection::from_index(0), w, cx);
        } else if self.section == SettingsSection::General && self.focused_control >= 1 {
            self.focused_control = 1;
            cx.notify();
        } else if self.section == SettingsSection::Appearance {
            self.focused_control = 0;
            self.scroll_appearance_card_into_view(0);
            cx.notify();
        } else if self.section == SettingsSection::ShortcutsPrivacy {
            self.content_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    fn on_nav_end(&mut self, _: &NavEnd, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            let len = self.dropdown_len(self.open_dropdown);
            self.dropdown_cursor = len.saturating_sub(1);
            self.dropdown_scroll.scroll_to_item(self.dropdown_cursor);
            cx.notify();
        } else if self.focus_zone == FocusZone::Rail {
            self.set_section(
                SettingsSection::from_index(SettingsSection::ALL.len() - 1),
                w,
                cx,
            );
        } else if self.section == SettingsSection::General && self.focused_control >= 1 {
            self.focused_control = WINDOW_CORNER_OPTIONS.len();
            cx.notify();
        } else if self.section == SettingsSection::Appearance {
            self.focused_control = self.control_count().saturating_sub(1);
            self.scroll_appearance_card_into_view(self.focused_control);
            cx.notify();
        } else if self.section == SettingsSection::ShortcutsPrivacy {
            let max_y = f32::from(self.content_scroll.max_offset().y).max(0.0);
            self.content_scroll
                .set_offset(gpui::point(px(0.0), px(-max_y)));
            cx.notify();
        }
    }

    fn on_nav_prev(&mut self, _: &NavPrevSection, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
            cx.notify();
            return;
        }
        if (self.section == SettingsSection::Appearance
            && self.focus_zone == FocusZone::Content
            && self.focused_control > 0)
            || (self.section == SettingsSection::General
                && self.focus_zone == FocusZone::Content
                && self.focused_control > 1)
        {
            self.focused_control -= 1;
            if self.section == SettingsSection::Appearance {
                self.scroll_appearance_card_into_view(self.focused_control);
            }
        } else {
            self.focus_zone = FocusZone::Rail;
        }
        cx.notify();
    }

    fn on_nav_next(&mut self, _: &NavNextSection, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            return;
        }
        let count = self.control_count();
        if self.focus_zone == FocusZone::Rail && count > 0 {
            self.focus_zone = FocusZone::Content;
            self.focused_control = 0;
            if self.section == SettingsSection::Appearance {
                self.scroll_appearance_card_into_view(0);
            }
        } else if (self.section == SettingsSection::Appearance && self.focused_control + 1 < count)
            || (self.section == SettingsSection::General
                && self.focused_control >= 1
                && self.focused_control < WINDOW_CORNER_OPTIONS.len())
        {
            self.focused_control += 1;
            if self.section == SettingsSection::Appearance {
                self.scroll_appearance_card_into_view(self.focused_control);
            }
        }
        cx.notify();
    }

    fn on_focus_next(&mut self, _: &FocusNext, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
        }
        let count = self.control_count();
        match self.focus_zone {
            FocusZone::Rail if count > 0 => {
                self.focus_zone = FocusZone::Content;
                self.focused_control = 0;
                if self.section == SettingsSection::Appearance {
                    self.scroll_appearance_card_into_view(0);
                }
                cx.notify();
            }
            FocusZone::Content if self.focused_control + 1 < count => {
                self.focused_control += 1;
                if self.section == SettingsSection::Appearance {
                    self.scroll_appearance_card_into_view(self.focused_control);
                }
                cx.notify();
            }
            _ => {
                let next = (self.section.index() + 1) % SettingsSection::ALL.len();
                self.focus_zone = FocusZone::Rail;
                self.set_section(SettingsSection::from_index(next), w, cx);
            }
        }
    }

    fn on_focus_prev(&mut self, _: &FocusPrev, w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
        }
        match self.focus_zone {
            FocusZone::Content if self.focused_control > 0 => {
                self.focused_control -= 1;
                if self.section == SettingsSection::Appearance {
                    self.scroll_appearance_card_into_view(self.focused_control);
                }
                cx.notify();
            }
            FocusZone::Content => {
                self.focus_zone = FocusZone::Rail;
                cx.notify();
            }
            FocusZone::Rail => {
                let prev = (self.section.index() + SettingsSection::ALL.len() - 1)
                    % SettingsSection::ALL.len();
                self.set_section(SettingsSection::from_index(prev), w, cx);
            }
        }
    }

    fn on_activate(&mut self, _: &ActivateControl, _w: &mut Window, cx: &mut Context<Self>) {
        self.run_activate(cx);
    }

    fn on_activate_space(&mut self, _: &ActivateSpace, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown == OpenDropdown::FontFamily {
            self.typeahead.push(' ');
            self.apply_typeahead_match();
            cx.notify();
            return;
        }
        self.run_activate(cx);
    }

    fn on_close_settings(
        &mut self,
        _: &CloseSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
            cx.notify();
            return;
        }
        (self.on_close)();
        window.remove_window();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.section == SettingsSection::Sync
            && self.sync_pending_join_folder.is_some()
            && self.sync_recovery_focused
        {
            let mods = &event.keystroke.modifiers;
            let is_paste =
                (mods.platform || mods.control) && event.keystroke.key.eq_ignore_ascii_case("v");
            if is_paste {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    for ch in text.chars() {
                        if !ch.is_control() && self.sync_recovery_input.len() < 96 {
                            self.sync_recovery_input.push(ch);
                        }
                    }
                    cx.notify();
                }
                return;
            }
            if event.keystroke.key.as_str() == "backspace" {
                self.sync_recovery_input.pop();
                cx.notify();
                return;
            }
            if event.keystroke.key.as_str() == "enter" {
                self.sync_submit_join(cx);
                return;
            }
            if !mods.control
                && !mods.alt
                && !mods.platform
                && !mods.function
                && let Some(ch_str) = &event.keystroke.key_char
            {
                for ch in ch_str.chars() {
                    if !ch.is_control() && self.sync_recovery_input.len() < 96 {
                        self.sync_recovery_input.push(ch);
                    }
                }
                cx.notify();
            }
            return;
        }
        if self.open_dropdown != OpenDropdown::FontFamily {
            return;
        }
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return;
        }
        if event.keystroke.key.as_str() == "backspace" {
            self.typeahead.pop();
            self.apply_typeahead_match();
            cx.notify();
            return;
        }
        if let Some(ch_str) = &event.keystroke.key_char {
            let mut changed = false;
            for ch in ch_str.chars() {
                if !ch.is_control() {
                    for lc in ch.to_lowercase() {
                        self.typeahead.push(lc);
                    }
                    changed = true;
                }
            }
            if changed {
                self.apply_typeahead_match();
                cx.notify();
            }
        }
    }

    fn on_dropdown_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.dropdown_len(self.open_dropdown);
        if len == 0 {
            return;
        }
        let step = match event.delta {
            ScrollDelta::Lines(p) => -p.y.round() as isize,
            ScrollDelta::Pixels(p) => (-f32::from(p.y) / 26.0).round() as isize,
        };
        if step != 0 {
            let next = (self.dropdown_cursor as isize + step).clamp(0, (len - 1) as isize);
            self.dropdown_cursor = next as usize;
            self.dropdown_scroll.scroll_to_item(self.dropdown_cursor);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn weight_label(w: u16) -> &'static str {
        FONT_WEIGHT_OPTIONS
            .iter()
            .find(|&&(val, _)| val == w)
            .map(|&(_, label)| label)
            .unwrap_or("Regular")
    }

    fn width_label(w: f32) -> String {
        CONTENT_WIDTH_OPTIONS
            .iter()
            .find(|&&(val, _)| (val - w).abs() < 1.0)
            .map(|&(_, label)| label.to_owned())
            .unwrap_or_else(|| {
                if w <= 0.0 {
                    "Auto".to_owned()
                } else {
                    format!("{} px", w.round() as i32)
                }
            })
    }

    fn render_dropdown_overlay(
        &self,
        dd: OpenDropdown,
        anchor_up: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let items: Vec<String> = match dd {
            OpenDropdown::FontFamily => self
                .font_families
                .iter()
                .map(|f| display_font_name(f).to_owned())
                .collect(),
            OpenDropdown::FontSize => FONT_SIZE_OPTIONS
                .iter()
                .map(|s| format!("{} px", s.round() as i32))
                .collect(),
            OpenDropdown::FontWeight => FONT_WEIGHT_OPTIONS
                .iter()
                .map(|&(_, l)| l.to_owned())
                .collect(),
            OpenDropdown::ContentWidth => CONTENT_WIDTH_OPTIONS
                .iter()
                .map(|&(_, l)| l.to_owned())
                .collect(),
            OpenDropdown::None => Vec::new(),
        };
        let total = items.len();
        let cursor = self.dropdown_cursor.min(total.saturating_sub(1));
        let filter_bar = if dd == OpenDropdown::FontFamily && !self.typeahead.is_empty() {
            let matched = self
                .font_families
                .iter()
                .any(|f| f.to_lowercase().starts_with(&self.typeahead));
            Some(if matched {
                format!("Filter: {}", self.typeahead)
            } else {
                format!("No matches for \"{}\"", self.typeahead)
            })
        } else {
            None
        };

        let mut panel = div()
            .id("settings-dropdown-popover")
            .absolute()
            .right(px(2.0))
            .w(px(DROPDOWN_LIST_WIDTH))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_focused)
            .rounded_md()
            .p_1()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });

        if anchor_up {
            panel = panel.bottom(px(40.0));
        } else {
            panel = panel.top(px(40.0));
        }

        let popover = panel
            .when_some(filter_bar, |this, text| {
                this.child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .border_b_1()
                        .border_color(theme.border_idle)
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(text),
                )
            })
            .child(
                div()
                    .id("settings-dropdown-list")
                    .role(accesskit::Role::ListBox)
                    .aria_label(match dd {
                        OpenDropdown::FontFamily => "Font options",
                        OpenDropdown::FontSize => "Font size options",
                        OpenDropdown::FontWeight => "Font weight options",
                        OpenDropdown::ContentWidth => "Line width options",
                        OpenDropdown::None => "Options",
                    })
                    .max_h(px(DROPDOWN_MAX_HEIGHT))
                    .w_full()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.dropdown_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_scroll(cx.listener(Self::on_dropdown_wheel))
                    .children((0..total).map(|idx| {
                        let label = items[idx].clone();
                        let selected = idx == cursor;
                        let ent = cx.entity().clone();
                        let ent_a11y = ent.clone();
                        div()
                            .id(SharedString::from(format!("dd-opt-{idx}")))
                            .role(accesskit::Role::ListBoxOption)
                            .aria_label(label.clone())
                            .aria_selected(selected)
                            .aria_position_in_set(idx + 1)
                            .aria_size_of_set(total)
                            .when(selected, |el| el.aria_active_descendant())
                            .w_full()
                            .min_w_0()
                            .px_2()
                            .py(px(5.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .bg(if selected {
                                theme.accent
                            } else {
                                theme.surface_elevated
                            })
                            .text_color(if selected {
                                theme.accent_text
                            } else {
                                theme.text_primary
                            })
                            .hover(|s| if selected { s } else { s.bg(theme.bg) })
                            .child(div().w_full().min_w_0().truncate().child(label))
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                ent.update(cx, |view, cx| view.commit_dropdown(dd, idx, cx));
                            })
                            .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                ent_a11y.update(cx, |view, cx| view.commit_dropdown(dd, idx, cx));
                            })
                    })),
            );
        gpui::deferred(popover).with_priority(1)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dropdown_field(
        &self,
        id: &'static str,
        title: &str,
        value: &str,
        dd: OpenDropdown,
        ctrl_idx: usize,
        anchor_up: bool,
        focused: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let expanded = self.open_dropdown == dd;
        let chevron = if expanded { "▴" } else { "▾" };
        let ent_click = cx.entity().clone();
        let ent_a11y = ent_click.clone();

        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py(px(2.0))
            .child(
                div()
                    .flex_none()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .border(px(2.0))
                    .border_color(if focused {
                        as_hsla(theme.border_focused)
                    } else {
                        gpui::transparent_black()
                    })
                    .child(
                        div()
                            .id(SharedString::from(id))
                            .role(accesskit::Role::ComboBox)
                            .aria_label(title.to_owned())
                            .aria_value(value.to_owned())
                            .aria_expanded(expanded)
                            // Avoid duplicate active descendant claim when the open ListBoxOption holds it.
                            .when(focused && !expanded, |el| el.aria_active_descendant())
                            .w(px(220.0))
                            .max_w(px(DROPDOWN_MAX_WIDTH))
                            .h(px(28.0))
                            .px_3()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .bg(theme.bg)
                            .border_1()
                            .border_color(if expanded || focused {
                                theme.border_focused
                            } else {
                                theme.border_control
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .child(div().min_w_0().flex_1().truncate().child(value.to_owned()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(chevron),
                            )
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                ent_click.update(cx, |view, cx| {
                                    view.focus_zone = FocusZone::Content;
                                    view.focused_control = ctrl_idx;
                                    view.open_dd(dd, cx);
                                });
                            })
                            .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                ent_a11y.update(cx, |view, cx| {
                                    view.focus_zone = FocusZone::Content;
                                    view.focused_control = ctrl_idx;
                                    view.open_dd(dd, cx);
                                });
                            }),
                    ),
            )
            .when(expanded, |this| {
                this.child(self.render_dropdown_overlay(dd, anchor_up, theme, cx))
            })
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn enumerate_fonts(cx: &App) -> Vec<String> {
    let mut list: Vec<String> = cx
        .text_system()
        .all_font_names()
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && !s.starts_with('.') && !s.starts_with('@'))
        .collect();
    for fallback in FALLBACK_FONTS {
        if !list.iter().any(|f| f.eq_ignore_ascii_case(fallback)) {
            list.push(fallback.to_owned());
        }
    }
    list.sort_by_key(|a| {
        if a == ".SystemUIFont" {
            "\0".to_owned()
        } else {
            display_font_name(a).to_lowercase()
        }
    });
    list.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    list
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.effective_theme();
        let is_hc = self.os_high_contrast || theme.id.is_high_contrast();
        let win_focused = self.focus_handle.is_focused(window);
        let border_w = if is_hc { px(2.0) } else { px(1.0) };
        let section = self.section;
        let focus_zone = self.focus_zone;
        let focused_ctrl = self.focused_control;

        let rail = div()
            .id("settings-rail-tabs")
            .role(accesskit::Role::TabList)
            .aria_orientation(accesskit::Orientation::Vertical)
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .bg(theme.rail_bg)
            .when(is_hc, |el| el.border_r_2())
            .when(!is_hc, |el| el.border_r_1())
            .border_color(theme.border_idle)
            .px_3()
            .py_5()
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("settings-heading")
                            .role(accesskit::Role::Heading)
                            .aria_level(1)
                            .px_2()
                            .pb_4()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Settings"),
                    )
                    .children(SettingsSection::ALL.iter().copied().map(|sec| {
                        let active = sec == section;
                        let rail_focus = active && focus_zone == FocusZone::Rail && win_focused;
                        let ent = cx.entity().clone();
                        let ent_a11y = ent.clone();
                        div()
                            .id(SharedString::from(format!("rail-{}", sec.index())))
                            .role(accesskit::Role::Tab)
                            .aria_label(sec.label())
                            .aria_selected(active)
                            .aria_position_in_set(sec.index() + 1)
                            .aria_size_of_set(SettingsSection::ALL.len())
                            .when(rail_focus, |el| el.aria_active_descendant())
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py(px(7.0))
                            .rounded_md()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .bg(if active {
                                theme.surface_elevated
                            } else {
                                theme.rail_bg
                            })
                            .border(px(2.0))
                            .border_color(if rail_focus {
                                as_hsla(theme.border_focused)
                            } else if active {
                                as_hsla(theme.border_idle)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if active {
                                theme.text_primary
                            } else {
                                theme.text_muted
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().flex_1().truncate().child(sec.label()))
                                    .when(
                                        {
                                            #[cfg(target_os = "macos")]
                                            {
                                                sec == SettingsSection::Permissions
                                                    && self.integration_report.has_attention_items()
                                            }
                                            #[cfg(not(target_os = "macos"))]
                                            {
                                                false
                                            }
                                        },
                                        |el| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .size(px(7.0))
                                                    .rounded_full()
                                                    .bg(theme.error_text),
                                            )
                                        },
                                    ),
                            )
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                ent.update(cx, |view, cx| {
                                    view.focus_zone = FocusZone::Rail;
                                    view.set_section(sec, window, cx);
                                });
                            })
                            .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                                ent_a11y.update(cx, |view, cx| {
                                    view.focus_zone = FocusZone::Rail;
                                    view.set_section(sec, window, cx);
                                });
                            })
                    })),
            )
            .child(
                div()
                    .px_2()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child("Esc to close"),
            );

        let right_content = match section {
            SettingsSection::General => {
                let launch = self.settings.launch_at_login;
                let ctrl_focused =
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 0;
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .child(section_header("General", &theme))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(CARD_PAD))
                            .bg(theme.surface_elevated)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_primary)
                                            .child("Launch at login"),
                                    )
                                    .child({
                                        let ent_tog = cx.entity().clone();
                                        let ent_tog_a11y = ent_tog.clone();
                                        div()
                                            .flex_none()
                                            .p(px(2.0))
                                            .rounded_full()
                                            .border(px(2.0))
                                            .border_color(if ctrl_focused {
                                                as_hsla(theme.border_focused)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .child(
                                                div()
                                                    .id("toggle-launch-login")
                                                    .role(accesskit::Role::Switch)
                                                    .aria_label("Launch at login")
                                                    .aria_toggled(if launch {
                                                        accesskit::Toggled::True
                                                    } else {
                                                        accesskit::Toggled::False
                                                    })
                                                    .when(ctrl_focused, |el| el.aria_active_descendant())
                                                    .w(px(40.0))
                                                    .h(px(22.0))
                                                    .rounded_full()
                                                    .cursor_pointer()
                                                    .px(px(2.0))
                                                    .flex()
                                                    .items_center()
                                                    .when(launch, |this| this.justify_end())
                                                    .when(!launch, |this| this.justify_start())
                                                    .bg(if launch {
                                                        theme.accent
                                                    } else {
                                                        theme.bg
                                                    })
                                                    .border_1()
                                                    .border_color(if launch {
                                                        theme.accent
                                                    } else {
                                                        theme.border_control
                                                    })
                                                    .child(
                                                        div()
                                                            .size(px(16.0))
                                                            .rounded_full()
                                                            .bg(if launch {
                                                                theme.accent_text
                                                            } else {
                                                                theme.text_muted
                                                            }),
                                                    )
                                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                        ent_tog.update(cx, |view, cx| {
                                                            view.focus_zone = FocusZone::Content;
                                                            view.focused_control = 0;
                                                            view.toggle_launch_at_login(cx);
                                                        });
                                                    })
                                                    .on_a11y_action(
                                                        accesskit::Action::Click,
                                                        move |_, _, cx| {
                                                            ent_tog_a11y.update(cx, |view, cx| {
                                                                view.focus_zone = FocusZone::Content;
                                                                view.focused_control = 0;
                                                                view.toggle_launch_at_login(cx);
                                                            });
                                                        },
                                                    ),
                                            )
                                    }),
                            )
                            .when_some(self.startup_error.clone(), |this, err| {
                                this.child(
                                    div()
                                        .id("startup-error-banner")
                                        .role(accesskit::Role::Alert)
                                        .w_full()
                                        .min_w_0()
                                        .p_3()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .border(border_w)
                                        .border_color(theme.error_text)
                                        .text_size(px(12.0))
                                        .text_color(theme.error_text)
                                        .child(err),
                                )
                            })
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.text_primary)
                                                    .child("Opening position"),
                                            )
                                            .when(
                                                self.settings.window_corner == WindowCorner::Free,
                                                |this| {
                                                    this.child(
                                                        div()
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded_sm()
                                                            .bg(theme.bg)
                                                            .border_1()
                                                            .border_color(theme.border_idle)
                                                            .text_size(px(11.0))
                                                            .text_color(theme.text_muted)
                                                            .child("Custom"),
                                                    )
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("window-corner-group")
                                            .role(accesskit::Role::RadioGroup)
                                            .aria_label("Opening position")
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(6.0))
                                            .children(WINDOW_CORNER_OPTIONS.iter().enumerate().map(
                                                |(idx, &corner)| {
                                                    let selected =
                                                        self.settings.window_corner == corner;
                                                    let item_focused = win_focused
                                                        && self.focus_zone == FocusZone::Content
                                                        && self.focused_control == idx + 1;
                                                    let ent_click = cx.entity().clone();
                                                    let ent_a11y = ent_click.clone();
                                                    div()
                                                        .p(px(2.0))
                                                        .rounded(px(8.0))
                                                        .border(px(2.0))
                                                        .border_color(if item_focused {
                                                            as_hsla(theme.border_focused)
                                                        } else {
                                                            gpui::transparent_black()
                                                        })
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "corner-option-{idx}"
                                                                )))
                                                                .role(accesskit::Role::RadioButton)
                                                                .aria_label(corner.label())
                                                                .aria_position_in_set(idx + 1)
                                                                .aria_size_of_set(
                                                                    WINDOW_CORNER_OPTIONS.len(),
                                                                )
                                                                .aria_toggled(if selected {
                                                                    accesskit::Toggled::True
                                                                } else {
                                                                    accesskit::Toggled::False
                                                                })
                                                                .when(item_focused, |el| {
                                                                    el.aria_active_descendant()
                                                                })
                                                                .px(px(10.0))
                                                                .py(px(5.0))
                                                                .rounded(px(6.0))
                                                                .cursor_pointer()
                                                                .bg(if selected {
                                                                    theme.accent
                                                                } else {
                                                                    theme.bg
                                                                })
                                                                .border_1()
                                                                .border_color(if selected {
                                                                    theme.accent
                                                                } else {
                                                                    theme.border_control
                                                                })
                                                                .text_size(px(12.0))
                                                                .font_weight(if selected {
                                                                    FontWeight::SEMIBOLD
                                                                } else {
                                                                    FontWeight::NORMAL
                                                                })
                                                                .text_color(if selected {
                                                                    theme.accent_text
                                                                } else {
                                                                    theme.text_primary
                                                                })
                                                                .child(corner.label())
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    move |_, _, cx| {
                                                                        ent_click.update(
                                                                            cx,
                                                                            |view, cx| {
                                                                                view.focus_zone =
                                                                                    FocusZone::Content;
                                                                                view.focused_control =
                                                                                    idx + 1;
                                                                                view.select_window_corner(
                                                                                    corner, cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    },
                                                                )
                                                                .on_a11y_action(
                                                                    accesskit::Action::Click,
                                                                    move |_, _, cx| {
                                                                        ent_a11y.update(
                                                                            cx,
                                                                            |view, cx| {
                                                                                view.focus_zone =
                                                                                    FocusZone::Content;
                                                                                view.focused_control =
                                                                                    idx + 1;
                                                                                view.select_window_corner(
                                                                                    corner, cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    },
                                                                ),
                                                        )
                                                },
                                            )),
                                    ),
                            ),
                    )
            }
            #[cfg(target_os = "macos")]
            SettingsSection::Permissions => {
                let report = self.integration_report.clone();
                let feedback = self.integration_feedback.clone();
                let cards: Vec<_> = report
                    .items
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let focused =
                            win_focused && focus_zone == FocusZone::Content && focused_ctrl == idx;
                        let (badge_bg, badge_fg, badge_border) = match item.state {
                            IntegrationCheckState::Ready => {
                                (theme.bg, theme.accent, theme.accent)
                            }
                            IntegrationCheckState::Optional => {
                                (theme.bg, theme.text_muted, theme.border_control)
                            }
                            IntegrationCheckState::NeedsAttention => {
                                (theme.bg, theme.error_text, theme.error_text)
                            }
                        };
                        let item_id = item.id;
                        let primary_label = item.primary_action_label;
                        let pane = item.settings_pane;
                        let ent_act = cx.entity().clone();
                        let ent_act_a11y = ent_act.clone();
                        let ent_pane = cx.entity().clone();
                        let ent_pane_a11y = ent_pane.clone();

                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(2.0))
                            .rounded_lg()
                            .border(px(2.0))
                            .border_color(if focused {
                                as_hsla(theme.border_focused)
                            } else {
                                gpui::transparent_black()
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .p(px(14.0))
                                    .rounded_md()
                                    .bg(theme.surface_elevated)
                                    .border(border_w)
                                    .border_color(if item.state == IntegrationCheckState::NeedsAttention {
                                        theme.error_text
                                    } else {
                                        theme.border_idle
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(item.title),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded_full()
                                                    .bg(badge_bg)
                                                    .border_1()
                                                    .border_color(badge_border)
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(badge_fg)
                                                    .child(item.badge.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_muted)
                                            .child(item.detail.clone()),
                                    )
                                    .when(primary_label.is_some() || pane.is_some(), |this| {
                                        this.child(
                                            div()
                                                .pt(px(2.0))
                                                .flex()
                                                .flex_row()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .when_some(primary_label, |row, label| {
                                                    row.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "perm-action-{item_id}"
                                                            )))
                                                            .role(accesskit::Role::Button)
                                                            .aria_label(format!("{label} for {}", item.title))
                                                            .px_3()
                                                            .py(px(5.0))
                                                            .rounded(px(6.0))
                                                            .cursor_pointer()
                                                            .bg(theme.accent)
                                                            .text_size(px(12.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme.accent_text)
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                move |_, _, cx| {
                                                                    ent_act.update(cx, |v, cx| {
                                                                        v.focus_zone = FocusZone::Content;
                                                                        v.focused_control = idx;
                                                                        v.run_integration_action(item_id, cx);
                                                                    });
                                                                },
                                                            )
                                                            .on_a11y_action(
                                                                accesskit::Action::Click,
                                                                move |_, _, cx| {
                                                                    ent_act_a11y.update(cx, |v, cx| {
                                                                        v.focus_zone = FocusZone::Content;
                                                                        v.focused_control = idx;
                                                                        v.run_integration_action(item_id, cx);
                                                                    });
                                                                },
                                                            )
                                                            .child(label),
                                                    )
                                                })
                                                .when_some(pane, |row, target_pane| {
                                                    let btn_label = match target_pane {
                                                        SystemSettingsPane::Accessibility => {
                                                            "Open Privacy & Security…"
                                                        }
                                                        SystemSettingsPane::LoginItems => {
                                                            "Open Login Items…"
                                                        }
                                                        SystemSettingsPane::KeyboardShortcuts => {
                                                            "Open Keyboard Shortcuts…"
                                                        }
                                                    };
                                                    row.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "perm-pane-{item_id}"
                                                            )))
                                                            .role(accesskit::Role::Button)
                                                            .aria_label(btn_label)
                                                            .px_3()
                                                            .py(px(5.0))
                                                            .rounded(px(6.0))
                                                            .cursor_pointer()
                                                            .bg(theme.bg)
                                                            .border_1()
                                                            .border_color(theme.border_control)
                                                            .text_size(px(12.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme.text_primary)
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                move |_, _, cx| {
                                                                    ent_pane.update(cx, |v, cx| {
                                                                        v.focus_zone = FocusZone::Content;
                                                                        v.focused_control = idx;
                                                                        v.open_integration_pane(
                                                                            target_pane,
                                                                            cx,
                                                                        );
                                                                    });
                                                                },
                                                            )
                                                            .on_a11y_action(
                                                                accesskit::Action::Click,
                                                                move |_, _, cx| {
                                                                    ent_pane_a11y.update(
                                                                        cx,
                                                                        |v, cx| {
                                                                            v.focus_zone =
                                                                                FocusZone::Content;
                                                                            v.focused_control = idx;
                                                                            v.open_integration_pane(
                                                                                target_pane,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    );
                                                                },
                                                            )
                                                            .child(btn_label),
                                                    )
                                                }),
                                        )
                                    }),
                            )
                    })
                    .collect();

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .pb_6()
                    .child(section_header("Permissions & macOS", &theme))
                    .child(
                        div()
                            .w_full()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("Scratchpad runs silently in your menu bar with no Dock icon. Permissions refresh automatically when you return from System Settings."),
                    )
                    .when_some(feedback, |this, (msg, is_err)| {
                        this.child(
                            div()
                                .id("perm-feedback-banner")
                                .role(accesskit::Role::Status)
                                .w_full()
                                .min_w_0()
                                .p_3()
                                .rounded_md()
                                .bg(theme.surface_elevated)
                                .border(border_w)
                                .border_color(if is_err {
                                    theme.error_text
                                } else {
                                    theme.accent
                                })
                                .text_size(px(12.0))
                                .text_color(if is_err {
                                    theme.error_text
                                } else {
                                    theme.text_primary
                                })
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .children(cards),
                    )
            }
            SettingsSection::Typography => {
                let s = self.settings.clone();
                let preview_font = Font {
                    family: SharedString::from(s.font_family.clone()),
                    weight: FontWeight(s.font_weight as f32),
                    style: FontStyle::Normal,
                    ..Default::default()
                };
                let mono_font = Font {
                    family: SharedString::from(PREVIEW_MONO_FONT),
                    weight: FontWeight(s.font_weight as f32),
                    style: FontStyle::Normal,
                    ..Default::default()
                };
                let lh = (s.font_size * 1.57).round();
                let h2_sz = (s.font_size * 1.21).round();
                let ff_row = self.render_dropdown_field(
                    "ctrl-font-family",
                    "Font",
                    display_font_name(&s.font_family),
                    OpenDropdown::FontFamily,
                    0,
                    false,
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 0,
                    &theme,
                    cx,
                );
                let sz_row = self.render_dropdown_field(
                    "ctrl-font-size",
                    "Size",
                    &format!("{} px", s.font_size.round() as i32),
                    OpenDropdown::FontSize,
                    1,
                    false,
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 1,
                    &theme,
                    cx,
                );
                let wt_row = self.render_dropdown_field(
                    "ctrl-font-weight",
                    "Weight",
                    Self::weight_label(s.font_weight),
                    OpenDropdown::FontWeight,
                    2,
                    true,
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 2,
                    &theme,
                    cx,
                );
                let cw_row = self.render_dropdown_field(
                    "ctrl-content-width",
                    "Line width",
                    &Self::width_label(s.content_max_width),
                    OpenDropdown::ContentWidth,
                    3,
                    true,
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 3,
                    &theme,
                    cx,
                );

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .pb_4()
                    .child(section_header("Typography", &theme))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(CARD_PAD))
                            .bg(theme.surface_elevated)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(ff_row)
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(sz_row)
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(wt_row)
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(cw_row),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .p(px(CARD_PAD))
                            .bg(theme.bg)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child("Preview"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .font(preview_font.clone())
                                    .text_size(px(h2_sz))
                                    .font_weight(FontWeight((s.font_weight + 200).min(800) as f32))
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child("Quick note"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .font(preview_font)
                                    .text_size(px(s.font_size))
                                    .line_height(px(lh))
                                    .text_color(theme.text_primary)
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .child("Pack my box with five dozen liquor jugs."),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child("0123456789")
                                            .child(
                                                div()
                                                    .px_1()
                                                    .rounded_sm()
                                                    .bg(theme.code_bg)
                                                    .font(mono_font)
                                                    .text_size(px((s.font_size * 0.90).round()))
                                                    .text_color(theme.text_primary)
                                                    .child("code"),
                                            ),
                                    ),
                            ),
                    )
            }
            SettingsSection::Appearance => {
                let stored_theme = self
                    .settings
                    .theme_id
                    .clone()
                    .resolve_known(theme_catalog::is_known_theme_id);
                let all_themes = Self::appearance_themes();
                let total_themes = all_themes.len();
                let swatch_dot = |c: gpui::Rgba, border: gpui::Rgba| {
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(c)
                        .border_1()
                        .border_color(border)
                };
                let theme_card =
                    |idx: usize, entry: &'static CatalogEntry, cx: &mut Context<Self>| {
                        let preview = &entry.theme;
                        let tid = entry.id.clone();
                        let tid_a11y = tid.clone();
                        let selected = stored_theme == tid;
                        let focused =
                            win_focused && focus_zone == FocusZone::Content && focused_ctrl == idx;
                        let ent = cx.entity().clone();
                        let ent_a11y = ent.clone();
                        let label = entry.label.clone();
                        div()
                            .flex_1()
                            .min_w_0()
                            .p(px(2.0))
                            .rounded_lg()
                            .border(px(2.0))
                            .border_color(if focused {
                                as_hsla(theme.border_focused)
                            } else {
                                gpui::transparent_black()
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("theme-card-{idx}")))
                                    .role(accesskit::Role::RadioButton)
                                    .aria_label(label.clone())
                                    .aria_position_in_set(idx + 1)
                                    .aria_size_of_set(total_themes)
                                    .aria_toggled(if selected {
                                        accesskit::Toggled::True
                                    } else {
                                        accesskit::Toggled::False
                                    })
                                    .when(focused, |el| el.aria_active_descendant())
                                    .w_full()
                                    .min_w_0()
                                    .p_3()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(preview.bg)
                                    .border(px(2.0))
                                    .border_color(if selected {
                                        if is_hc { theme.accent } else { preview.accent }
                                    } else {
                                        theme.border_control
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(3.0))
                                                    .child(
                                                        div()
                                                            .h(px(5.0))
                                                            .w_3_5()
                                                            .rounded_sm()
                                                            .bg(preview.text_primary),
                                                    )
                                                    .child(
                                                        div()
                                                            .h(px(3.5))
                                                            .w_4_5()
                                                            .rounded_sm()
                                                            .bg(preview.text_muted),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(3.0))
                                                    .child(swatch_dot(
                                                        preview.accent,
                                                        preview.border_idle,
                                                    ))
                                                    .child(swatch_dot(
                                                        preview.link_color,
                                                        preview.border_idle,
                                                    ))
                                                    .child(swatch_dot(
                                                        preview.error_text,
                                                        preview.border_idle,
                                                    ))
                                                    .child(swatch_dot(
                                                        preview.find_active_bg,
                                                        preview.border_idle,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .pt(px(2.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if entry.id.is_high_contrast() {
                                                        preview.accent
                                                    } else {
                                                        preview.text_primary
                                                    })
                                                    .truncate()
                                                    .child(if selected {
                                                        format!("● {label}")
                                                    } else {
                                                        label
                                                    }),
                                            )
                                            .when(entry.is_custom, |this| {
                                                this.child(
                                                    div()
                                                        .flex_none()
                                                        .px(px(4.0))
                                                        .py(px(1.0))
                                                        .rounded_sm()
                                                        .bg(preview.code_bg)
                                                        .text_size(px(9.5))
                                                        .text_color(preview.text_muted)
                                                        .child("Custom"),
                                                )
                                            }),
                                    )
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        ent.update(cx, |view, cx| {
                                            view.focus_zone = FocusZone::Content;
                                            view.focused_control = idx;
                                            view.select_theme(tid.clone(), cx);
                                        });
                                    })
                                    .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                        ent_a11y.update(cx, |view, cx| {
                                            view.focus_zone = FocusZone::Content;
                                            view.focused_control = idx;
                                            view.select_theme(tid_a11y.clone(), cx);
                                        });
                                    }),
                            )
                    };

                let mut group_sections = Vec::new();
                for pol in ThemePolarity::ALL {
                    let heading = pol.heading();
                    let group: Vec<(usize, &'static CatalogEntry)> = all_themes
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|(_, e)| e.polarity == pol)
                        .collect();
                    if group.is_empty() {
                        continue;
                    }
                    let mut rows = Vec::new();
                    for chunk in group.chunks(2) {
                        let left = theme_card(chunk[0].0, chunk[0].1, cx);
                        let mut row = div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .child(left);
                        if let Some(&(r_idx, r_entry)) = chunk.get(1) {
                            row = row.child(theme_card(r_idx, r_entry, cx));
                        } else {
                            row = row.child(div().flex_1().min_w_0());
                        }
                        rows.push(row);
                    }
                    group_sections.push(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div().flex().items_center().justify_between().child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_muted)
                                        .child(format!("{heading} ({})", group.len())),
                                ),
                            )
                            .children(rows),
                    );
                }

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .pb_6()
                    .child(section_header("Appearance", &theme))
                    .when(self.os_high_contrast, |this| {
                        this.child(
                            div()
                                .id("hc-override-status")
                                .role(accesskit::Role::Status)
                                .w_full()
                                .min_w_0()
                                .p_3()
                                .bg(theme.surface_elevated)
                                .border(border_w)
                                .border_color(theme.accent)
                                .rounded_md()
                                .text_size(px(12.0))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "{} is on. Your saved theme ({}) resumes when turned off.",
                                    if cfg!(target_os = "macos") {
                                        "macOS Increase Contrast"
                                    } else {
                                        "Windows High Contrast"
                                    },
                                    theme_catalog::label_for(&stored_theme)
                                )),
                        )
                    })
                    .child(
                        div()
                            .id("theme-radio-group")
                            .role(accesskit::Role::RadioGroup)
                            .aria_label("Theme")
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .children(group_sections),
                    )
            }
            SettingsSection::Sync => {
                let status = self.sync_status.clone();
                let backend_label = self
                    .sync_controller
                    .as_ref()
                    .map(|c| c.secret_store_backend_label())
                    .unwrap_or("Local Protected Storage");
                let (badge_text, badge_color) = match status.health {
                    SyncHealth::Off => ("Off", theme.text_muted),
                    SyncHealth::Synced => ("Synced", theme.accent),
                    SyncHealth::Syncing => ("Syncing…", theme.accent),
                    SyncHealth::CloudOffline => ("Cloud Offline", theme.error_text),
                    SyncHealth::NeedsAttention => ("Needs Attention", theme.error_text),
                };
                let folder_display = status
                    .sync_folder
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Not connected".to_owned());
                let mode_display = if !status.enabled {
                    "Zero-network local storage only".to_owned()
                } else if status.encrypted {
                    format!(
                        "End-to-End Encrypted (XChaCha20-Poly1305) · Epoch {}",
                        status.epoch
                    )
                } else {
                    "Unencrypted Folder Mode".to_owned()
                };
                let encrypt_new = self.sync_encrypt_new;
                let pending_join = self.sync_pending_join_folder.clone();
                let recovery_input = self.sync_recovery_input.clone();
                let recovery_focused = self.sync_recovery_focused;
                let new_recovery = self.sync_new_recovery_key.clone();
                let feedback = self.sync_feedback.clone();
                let local_dev_id = status.local_device_id;

                div()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .child(section_header("Sync", &theme))
                    .when_some(feedback, |el, (msg, is_err)| {
                        el.child(
                            div()
                                .id("sync-feedback-banner")
                                .role(accesskit::Role::Status)
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(theme.surface_elevated)
                                .border_1()
                                .border_color(if is_err {
                                    theme.error_text
                                } else {
                                    theme.border_focused
                                })
                                .text_size(px(12.0))
                                .text_color(if is_err {
                                    theme.error_text
                                } else {
                                    theme.text_primary
                                })
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .p(px(CARD_PAD))
                            .rounded_lg()
                            .bg(theme.surface_elevated)
                            .border(border_w)
                            .border_color(theme.border_idle)
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child("Accountless Folder Sync"),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_sm()
                                            .bg(theme.bg)
                                            .border_1()
                                            .border_color(badge_color)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(badge_color)
                                            .child(badge_text),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(
                                        "Sync across devices without accounts or logins using any folder synced by iCloud Drive, OneDrive, Dropbox, Google Drive, Syncthing, or Git. Scratchpad keeps its local WAL store private on-device and exchanges only immutable per-device envelopes.",
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .p_2()
                                    .rounded_md()
                                    .bg(theme.bg)
                                    .border_1()
                                    .border_color(theme.border_idle)
                                    .text_size(px(11.5))
                                    .child(
                                        div()
                                            .text_color(theme.text_primary)
                                            .truncate()
                                            .child(format!("Folder: {folder_display}")),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.text_muted)
                                            .child(format!("Mode: {mode_display}")),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.text_muted)
                                            .child(format!("Key storage: {backend_label}")),
                                    ),
                            )
                            .when(!status.enabled, |card| {
                                card.child(
                                    div()
                                        .id("sync-encrypt-toggle")
                                        .role(accesskit::Role::CheckBox)
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .p_2()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .border_1()
                                        .border_color(theme.border_idle)
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.sync_encrypt_new = !view.sync_encrypt_new;
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme.text_primary)
                                                        .child("End-to-End Encryption (Recommended)"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .child(
                                                            "Encrypts envelopes before writing to the folder using a one-time Recovery Key. Disable only for plain inspectable Git/Syncthing folders.",
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded_sm()
                                                .bg(if encrypt_new {
                                                    theme.accent
                                                } else {
                                                    theme.surface_elevated
                                                })
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if encrypt_new {
                                                    theme.accent_text
                                                } else {
                                                    theme.text_muted
                                                })
                                                .child(if encrypt_new { "ON" } else { "OFF" }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("sync-choose-folder-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(6.0))
                                                .rounded_md()
                                                .bg(theme.accent)
                                                .text_color(theme.accent_text)
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_choose_folder(cx);
                                                }))
                                                .child("Choose Sync Folder…"),
                                        ),
                                )
                            })
                            .when(status.enabled, |card| {
                                let reveal_path = status.sync_folder.clone();
                                card.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("sync-now-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.accent)
                                                .text_color(theme.accent_text)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_run_now(cx);
                                                }))
                                                .child("Sync Now"),
                                        )
                                        .child(
                                            div()
                                                .id("sync-reveal-folder-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.bg)
                                                .border_1()
                                                .border_color(theme.border_idle)
                                                .text_color(theme.text_primary)
                                                .text_size(px(12.0))
                                                .on_click(move |_, _, _| {
                                                    if let Some(ref p) = reveal_path {
                                                        let _ = reveal_path_in_file_manager(p);
                                                    }
                                                })
                                                .child("Reveal Folder"),
                                        )
                                        .child(
                                            div()
                                                .id("sync-disconnect-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.bg)
                                                .border_1()
                                                .border_color(theme.border_idle)
                                                .text_color(theme.error_text)
                                                .text_size(px(12.0))
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_disconnect(cx);
                                                }))
                                                .child("Disconnect"),
                                        ),
                                )
                            }),
                    )
                    .when_some(pending_join, |el, join_dir| {
                        let shown = if recovery_input.is_empty() {
                            "Click here and paste SPV1-XXXX-XXXX-...".to_owned()
                        } else {
                            recovery_input.clone()
                        };
                        let is_placeholder = recovery_input.is_empty();
                        el.child(
                            div()
                                .p(px(CARD_PAD))
                                .rounded_lg()
                                .bg(theme.surface_elevated)
                                .border(border_w)
                                .border_color(theme.border_focused)
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child("Join Encrypted Sync Vault"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .truncate()
                                        .child(format!("Folder: {}", join_dir.display())),
                                )
                                .child(
                                    div()
                                        .id("sync-recovery-input")
                                        .cursor_text()
                                        .p_2()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .border_1()
                                        .border_color(if recovery_focused {
                                            theme.border_focused
                                        } else {
                                            theme.border_idle
                                        })
                                        .font_family(PREVIEW_MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(if is_placeholder {
                                            theme.text_muted
                                        } else {
                                            theme.text_primary
                                        })
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.sync_recovery_focused = true;
                                            cx.notify();
                                        }))
                                        .child(shown),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("sync-join-submit-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.accent)
                                                .text_color(theme.accent_text)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_submit_join(cx);
                                                }))
                                                .child("Join & Restore Vault"),
                                        )
                                        .child(
                                            div()
                                                .id("sync-join-cancel-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.bg)
                                                .border_1()
                                                .border_color(theme.border_idle)
                                                .text_color(theme.text_muted)
                                                .text_size(px(12.0))
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_pending_join_folder = None;
                                                    view.sync_recovery_input.clear();
                                                    view.sync_recovery_focused = false;
                                                    cx.notify();
                                                }))
                                                .child("Cancel"),
                                        ),
                                ),
                        )
                    })
                    .when_some(new_recovery, |el, key_str| {
                        let copy_key = key_str.clone();
                        el.child(
                            div()
                                .p(px(CARD_PAD))
                                .rounded_lg()
                                .bg(theme.surface_elevated)
                                .border(border_w)
                                .border_color(theme.border_focused)
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child("Save Your One-Time Recovery Key"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .child(
                                            "Store this key in a password manager or safe place. You will need it to add another device or restore after losing all devices. Scratchpad never stores it on disk.",
                                        ),
                                )
                                .child(
                                    div()
                                        .p_2()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .border_1()
                                        .border_color(theme.border_idle)
                                        .font_family(PREVIEW_MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_primary)
                                        .child(key_str),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("sync-copy-recovery-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.accent)
                                                .text_color(theme.accent_text)
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    let ok = write_clipboard_secret_text(&copy_key);
                                                    view.sync_feedback = Some((
                                                        if ok {
                                                            "Recovery Key copied (excluded from clipboard history)."
                                                                .to_owned()
                                                        } else {
                                                            "Couldn't write Recovery Key to clipboard."
                                                                .to_owned()
                                                        },
                                                        !ok,
                                                    ));
                                                    cx.notify();
                                                }))
                                                .child("Copy Key"),
                                        )
                                        .child(
                                            div()
                                                .id("sync-dismiss-recovery-btn")
                                                .role(accesskit::Role::Button)
                                                .cursor_pointer()
                                                .px_3()
                                                .py(px(5.0))
                                                .rounded_md()
                                                .bg(theme.bg)
                                                .border_1()
                                                .border_color(theme.border_idle)
                                                .text_color(theme.text_primary)
                                                .text_size(px(12.0))
                                                .on_click(cx.listener(|view, _, _, cx| {
                                                    view.sync_new_recovery_key = None;
                                                    cx.notify();
                                                }))
                                                .child("I've Saved It"),
                                        ),
                                ),
                        )
                    })
                    .when(status.enabled && !status.devices.is_empty(), |el| {
                        el.child(
                            div()
                                .p(px(CARD_PAD))
                                .rounded_lg()
                                .bg(theme.surface_elevated)
                                .border(border_w)
                                .border_color(theme.border_idle)
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(format!("Paired Devices ({})", status.devices.len())),
                                )
                                .children(status.devices.into_iter().map(|dev| {
                                    let is_self = local_dev_id == Some(dev.device_id);
                                    let short_id = hex_encode(&dev.device_id[..4]);
                                    let dev_id = dev.device_id;
                                    let row_id = SharedString::from(format!("sync-dev-{short_id}"));
                                    let btn_id =
                                        SharedString::from(format!("sync-revoke-{short_id}"));
                                    div()
                                        .id(row_id)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .p_2()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .border_1()
                                        .border_color(theme.border_idle)
                                        .text_size(px(12.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_color(theme.text_primary)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(if is_self {
                                                            format!("{} (This device)", dev.label)
                                                        } else {
                                                            dev.label
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.text_muted)
                                                        .child(format!("Device ID: {short_id}")),
                                                ),
                                        )
                                        .when(!is_self, |row| {
                                            row.child(
                                                div()
                                                    .id(btn_id)
                                                    .role(accesskit::Role::Button)
                                                    .cursor_pointer()
                                                    .px_2()
                                                    .py(px(3.0))
                                                    .rounded_sm()
                                                    .bg(theme.surface_elevated)
                                                    .border_1()
                                                    .border_color(theme.border_idle)
                                                    .text_size(px(11.5))
                                                    .text_color(theme.error_text)
                                                    .on_click(cx.listener(
                                                        move |view, _, _, cx| {
                                                            view.sync_revoke_device(dev_id, cx);
                                                        },
                                                    ))
                                                    .child("Revoke"),
                                            )
                                        })
                                })),
                        )
                    })
            }
            SettingsSection::ShortcutsPrivacy => div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SECTION_GAP))
                .pb_4()
                .child(section_header("Keybinds", &theme))
                .when_some(self.hotkey_error.clone(), |this, err| {
                    this.child(
                        div()
                            .id("hotkey-error-banner")
                            .role(accesskit::Role::Alert)
                            .w_full()
                            .min_w_0()
                            .p_3()
                            .rounded_md()
                            .bg(theme.surface_elevated)
                            .border(border_w)
                            .border_color(theme.error_text)
                            .text_size(px(12.0))
                            .text_color(theme.error_text)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p(px(CARD_PAD))
                        .bg(theme.surface_elevated)
                        .border(border_w)
                        .border_color(theme.border_idle)
                        .rounded_lg()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(shortcut_row("Show or hide", &self.hotkey_label, &theme))
                        .child(shortcut_row(
                            "Settings",
                            if cfg!(target_os = "macos") {
                                "⌘,"
                            } else {
                                "Ctrl+,"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Always on top",
                            if cfg!(target_os = "macos") {
                                "⌘⇧P"
                            } else {
                                "Ctrl+Shift+P"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "New tab",
                            if cfg!(target_os = "macos") {
                                "⌘T"
                            } else {
                                "Ctrl+T"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Close tab",
                            if cfg!(target_os = "macos") {
                                "⌘⇧W"
                            } else {
                                "Ctrl+Shift+W"
                            },
                            &theme,
                        ))
                        .child(shortcut_row("Rename tab", "F2", &theme))
                        .child(shortcut_row(
                            "Switch tabs",
                            if cfg!(target_os = "macos") {
                                "⌘1–9, ⌃Tab, ⌘⇧[ / ]"
                            } else {
                                "Ctrl/Alt+1–9, Ctrl+Tab"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Find",
                            if cfg!(target_os = "macos") {
                                "⌘F"
                            } else {
                                "Ctrl+F"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Add link",
                            if cfg!(target_os = "macos") {
                                "⌘K"
                            } else {
                                "Ctrl+K"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Inline code",
                            if cfg!(target_os = "macos") {
                                "⌘E / ⌘`"
                            } else {
                                "Ctrl+E / Ctrl+`"
                            },
                            &theme,
                        ))
                        .child(shortcut_row(
                            "Code block",
                            if cfg!(target_os = "macos") {
                                "⌘⇧E, ``` + Return"
                            } else {
                                "Ctrl+Shift+E, ``` + Enter"
                            },
                            &theme,
                        ))
                        .child(shortcut_row("Hide", "Esc", &theme))
                        .child(shortcut_row(
                            "Quit",
                            if cfg!(target_os = "macos") {
                                "⌘Q"
                            } else {
                                "Ctrl+Shift+Q"
                            },
                            &theme,
                        )),
                ),
        };

        div()
            .id("scratchpad-settings-root")
            .aria_label("Scratchpad Settings")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .when(!cfg!(target_os = "macos") || is_hc, |el| {
                el.border(border_w).border_color(theme.border_idle)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    if view.open_dropdown != OpenDropdown::None {
                        view.close_dropdown();
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(Self::on_nav_up))
            .on_action(cx.listener(Self::on_nav_down))
            .on_action(cx.listener(Self::on_nav_prev))
            .on_action(cx.listener(Self::on_nav_next))
            .on_action(cx.listener(Self::on_nav_home))
            .on_action(cx.listener(Self::on_nav_end))
            .on_action(cx.listener(Self::on_focus_next))
            .on_action(cx.listener(Self::on_focus_prev))
            .on_action(cx.listener(Self::on_activate))
            .on_action(cx.listener(Self::on_activate_space))
            .on_action(cx.listener(Self::on_close_settings))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(rail)
            .child(
                div()
                    .id("settings-content-scroll")
                    .role(accesskit::Role::TabPanel)
                    .aria_label(section.label())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_6()
                    .py_5()
                    .overflow_y_scroll()
                    .track_scroll(&self.content_scroll)
                    .child(right_content),
            )
    }
}

fn section_header(title: &str, theme: &Theme) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("section-hdr-{title}")))
        .role(accesskit::Role::Heading)
        .aria_level(2)
        .text_size(px(18.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_primary)
        .child(title.to_owned())
}

fn shortcut_row(label: &str, keys: &str, theme: &Theme) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py(px(1.0))
        .text_size(px(12.5))
        .child(
            div()
                .flex_none()
                .text_color(theme.text_primary)
                .child(label.to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .px_2()
                .py(px(2.0))
                .rounded_sm()
                .bg(theme.bg)
                .border_1()
                .border_color(theme.border_idle)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .truncate()
                .child(keys.to_owned()),
        )
}
