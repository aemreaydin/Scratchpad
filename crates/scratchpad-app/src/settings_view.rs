use crate::theme::{Theme, as_hsla};
use gpui::{
    App, Context, FocusHandle, Focusable, Font, FontStyle, FontWeight, KeyBinding, KeyDownEvent,
    MouseButton, ScrollDelta, ScrollEvent, SharedString, Window, accesskit, actions, div,
    prelude::*, px,
};
use scratchpad_platform::StartupRegistrar;
use scratchpad_storage::{AppSettings, ThemeId, WindowCorner};

const WINDOW_CORNER_OPTIONS: [WindowCorner; 5] = [
    WindowCorner::BottomLeft,
    WindowCorner::BottomRight,
    WindowCorner::TopLeft,
    WindowCorner::TopRight,
    WindowCorner::Center,
];
use std::sync::Arc;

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
        KeyBinding::new("ctrl-w", CloseSettings, Some("Settings")),
        KeyBinding::new("tab", FocusNext, Some("Settings")),
        KeyBinding::new("shift-tab", FocusPrev, Some("Settings")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Typography,
    Appearance,
    ShortcutsPrivacy,
}

impl SettingsSection {
    pub const ALL: [Self; 4] = [
        Self::General,
        Self::Typography,
        Self::Appearance,
        Self::ShortcutsPrivacy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Typography => "Typography",
            Self::Appearance => "Appearance",
            Self::ShortcutsPrivacy => "Shortcuts & Privacy",
        }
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
    (300, "Light (300)"),
    (400, "Regular (400)"),
    (500, "Medium (500)"),
    (600, "Semibold (600)"),
    (700, "Bold (700)"),
];
const CONTENT_WIDTH_OPTIONS: [(f32, &str); 6] = [
    (0.0, "Auto (Full)"),
    (360.0, "Compact (360 px)"),
    (420.0, "Narrow (420 px)"),
    (480.0, "Medium (480 px)"),
    (540.0, "Comfort (540 px)"),
    (680.0, "Wide (680 px)"),
];

const FALLBACK_FONTS: [&str; 6] = [
    "Segoe UI Variable Text",
    "Segoe UI",
    "Calibri",
    "Georgia",
    "Cascadia Mono",
    "Consolas",
];

const THEME_OPTIONS: [ThemeId; 4] = [
    ThemeId::Dark,
    ThemeId::Light,
    ThemeId::Paper,
    ThemeId::HighContrast,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Rail,
    Content,
}

pub type ApplySettingsFn = Arc<dyn Fn(AppSettings, &mut App) + Send + Sync>;
pub type CloseSettingsFn = Arc<dyn Fn() + Send + Sync>;

pub struct SettingsView {
    pub focus_handle: FocusHandle,
    pub section: SettingsSection,
    focus_zone: FocusZone,
    pub settings: AppSettings,
    pub os_high_contrast: bool,
    pub reduced_motion: bool,
    pub font_families: Vec<String>,
    pub open_dropdown: OpenDropdown,
    pub focused_control: usize,
    pub dropdown_cursor: usize,
    pub typeahead: String,
    pub startup_error: Option<String>,
    pub tray_active: bool,
    pub hotkey_label: String,
    pub startup_registrar: Arc<dyn StartupRegistrar>,
    pub on_apply: ApplySettingsFn,
    pub on_close: CloseSettingsFn,
}

impl SettingsView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        initial_settings: AppSettings,
        os_high_contrast: bool,
        reduced_motion: bool,
        tray_active: bool,
        hotkey_label: String,
        startup_registrar: Arc<dyn StartupRegistrar>,
        on_apply: ApplySettingsFn,
        on_close: CloseSettingsFn,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut settings = initial_settings.sanitized();
        let mut startup_error = None;
        if let Ok(exe) = std::env::current_exe() {
            match startup_registrar.is_enabled(&exe) {
                Ok(enabled) => settings.launch_at_login = enabled,
                Err(err) => startup_error = Some(format!("Startup check unavailable: {err}")),
            }
        }

        let font_families = enumerate_fonts(cx);

        Self {
            focus_handle: cx.focus_handle(),
            section: SettingsSection::Typography,
            focus_zone: FocusZone::Rail,
            settings,
            os_high_contrast,
            reduced_motion,
            font_families,
            open_dropdown: OpenDropdown::None,
            focused_control: 0,
            dropdown_cursor: 0,
            typeahead: String::new(),
            startup_error,
            tray_active,
            hotkey_label,
            startup_registrar,
            on_apply,
            on_close,
        }
    }

    pub fn effective_theme(&self) -> Theme {
        Theme::effective(self.settings.theme_id, self.os_high_contrast)
    }

    fn control_count(&self) -> usize {
        match self.section {
            SettingsSection::General => 1 + WINDOW_CORNER_OPTIONS.len(),
            SettingsSection::Typography => 4,
            SettingsSection::Appearance => THEME_OPTIONS.len(),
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
                    self.settings.launch_at_login = desired;
                    self.startup_error = None;
                    self.emit_change(cx);
                }
                Err(err) => {
                    self.startup_error = Some(format!("Could not update startup key: {err}"));
                }
            },
            Err(err) => {
                self.startup_error = Some(format!("Could not locate executable: {err}"));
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
        self.settings.theme_id = id.normalized();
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
            SettingsSection::Typography => match self.focused_control {
                0 => self.open_dd(OpenDropdown::FontFamily, cx),
                1 => self.open_dd(OpenDropdown::FontSize, cx),
                2 => self.open_dd(OpenDropdown::FontWeight, cx),
                3 => self.open_dd(OpenDropdown::ContentWidth, cx),
                _ => {}
            },
            SettingsSection::Appearance => {
                if let Some(&id) = THEME_OPTIONS.get(self.focused_control) {
                    self.select_theme(id, cx);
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
        }
    }

    fn on_nav_up(&mut self, _: &NavUp, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            if self.dropdown_cursor > 0 {
                self.dropdown_cursor -= 1;
            }
            cx.notify();
            return;
        }
        match self.focus_zone {
            FocusZone::Rail => {
                let idx = self.section.index();
                if idx > 0 {
                    self.section = SettingsSection::from_index(idx - 1);
                    self.focused_control = 0;
                    self.close_dropdown();
                }
            }
            FocusZone::Content => {
                if self.focused_control > 0 {
                    self.focused_control -= 1;
                }
            }
        }
        cx.notify();
    }

    fn on_nav_down(&mut self, _: &NavDown, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            let len = self.dropdown_len(self.open_dropdown);
            if len > 0 && self.dropdown_cursor + 1 < len {
                self.dropdown_cursor += 1;
            }
            cx.notify();
            return;
        }
        match self.focus_zone {
            FocusZone::Rail => {
                let idx = self.section.index();
                if idx + 1 < SettingsSection::ALL.len() {
                    self.section = SettingsSection::from_index(idx + 1);
                    self.focused_control = 0;
                    self.close_dropdown();
                }
            }
            FocusZone::Content => {
                let max = self.control_count();
                if max > 0 && self.focused_control + 1 < max {
                    self.focused_control += 1;
                }
            }
        }
        cx.notify();
    }

    fn on_nav_home(&mut self, _: &NavHome, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.dropdown_cursor = 0;
            cx.notify();
        } else if self.section == SettingsSection::General
            && self.focus_zone == FocusZone::Content
            && self.focused_control >= 1
        {
            self.focused_control = 1;
            cx.notify();
        }
    }

    fn on_nav_end(&mut self, _: &NavEnd, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            let len = self.dropdown_len(self.open_dropdown);
            self.dropdown_cursor = len.saturating_sub(1);
            cx.notify();
        } else if self.section == SettingsSection::General
            && self.focus_zone == FocusZone::Content
            && self.focused_control >= 1
        {
            self.focused_control = WINDOW_CORNER_OPTIONS.len();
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
        } else {
            self.focus_zone = FocusZone::Rail;
        }
        cx.notify();
    }

    fn on_nav_next(&mut self, _: &NavNextSection, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            return;
        }
        if self.focus_zone == FocusZone::Rail && self.control_count() > 0 {
            self.focus_zone = FocusZone::Content;
            self.focused_control = 0;
        } else if (self.section == SettingsSection::Appearance
            && self.focused_control + 1 < THEME_OPTIONS.len())
            || (self.section == SettingsSection::General
                && self.focused_control >= 1
                && self.focused_control < WINDOW_CORNER_OPTIONS.len())
        {
            self.focused_control += 1;
        }
        cx.notify();
    }

    fn on_focus_next(&mut self, _: &FocusNext, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
        }
        let count = self.control_count();
        match self.focus_zone {
            FocusZone::Rail if count > 0 => {
                self.focus_zone = FocusZone::Content;
                self.focused_control = 0;
            }
            FocusZone::Content if self.focused_control + 1 < count => {
                self.focused_control += 1;
            }
            _ => {
                let next = (self.section.index() + 1) % SettingsSection::ALL.len();
                self.section = SettingsSection::from_index(next);
                self.focus_zone = FocusZone::Rail;
                self.focused_control = 0;
            }
        }
        cx.notify();
    }

    fn on_focus_prev(&mut self, _: &FocusPrev, _w: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
        }
        match self.focus_zone {
            FocusZone::Content if self.focused_control > 0 => {
                self.focused_control -= 1;
            }
            FocusZone::Content => {
                self.focus_zone = FocusZone::Rail;
            }
            FocusZone::Rail => {
                let prev = (self.section.index() + SettingsSection::ALL.len() - 1)
                    % SettingsSection::ALL.len();
                self.section = SettingsSection::from_index(prev);
                self.focused_control = 0;
            }
        }
        cx.notify();
    }

    fn on_activate(&mut self, _: &ActivateControl, _w: &mut Window, cx: &mut Context<Self>) {
        self.run_activate(cx);
    }

    fn on_activate_space(&mut self, _: &ActivateSpace, _w: &mut Window, cx: &mut Context<Self>) {
        // Space appends to font family search instead of committing/closing the dropdown.
        if self.open_dropdown == OpenDropdown::FontFamily {
            self.typeahead.push(' ');
            self.apply_typeahead_match();
            cx.notify();
            return;
        }
        self.run_activate(cx);
    }

    fn on_close_settings(&mut self, _: &CloseSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            self.close_dropdown();
            cx.notify();
            return;
        }
        // Run shared close cleanup before remove_window() (which bypasses on_window_should_close).
        (self.on_close)();
        window.remove_window();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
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

    fn on_dropdown_scroll(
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
            ScrollDelta::Pixels(p) => (-f32::from(p.y) / 22.0).round() as isize,
        };
        if step != 0 {
            let next = (self.dropdown_cursor as isize + step).clamp(0, (len - 1) as isize);
            self.dropdown_cursor = next as usize;
            cx.notify();
        }
    }

    fn weight_label(w: u16) -> &'static str {
        FONT_WEIGHT_OPTIONS
            .iter()
            .find(|&&(val, _)| val == w)
            .map(|&(_, label)| label)
            .unwrap_or("Regular (400)")
    }

    fn width_label(w: f32) -> String {
        CONTENT_WIDTH_OPTIONS
            .iter()
            .find(|&&(val, _)| (val - w).abs() < 1.0)
            .map(|&(_, label)| label.to_owned())
            .unwrap_or_else(|| {
                if w <= 0.0 {
                    "Auto (Full)".to_owned()
                } else {
                    format!("{} px", w.round() as i32)
                }
            })
    }

    fn render_dropdown_list(
        &self,
        dd: OpenDropdown,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let items: Vec<String> = match dd {
            OpenDropdown::FontFamily => self.font_families.clone(),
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
        let window_size = 7usize;
        let start = cursor
            .saturating_sub(window_size / 2)
            .min(total.saturating_sub(window_size));
        let end = (start + window_size).min(total);
        let typeahead_label = if dd == OpenDropdown::FontFamily && !self.typeahead.is_empty() {
            format!("Filter: \"{}\" · {}/{}", self.typeahead, cursor + 1, total)
        } else {
            format!("{}/{}", cursor + 1, total)
        };

        div()
            .id("settings-dropdown-list")
            .role(accesskit::Role::ListBox)
            .mt_1()
            .p_1()
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_focused)
            .rounded_md()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_scroll(cx.listener(Self::on_dropdown_scroll))
            .child(
                div()
                    .px_2()
                    .pb(px(2.0))
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(typeahead_label),
            )
            .children((start..end).map(|idx| {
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
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(12.0))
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
                    .child(label)
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        ent.update(cx, |view, cx| view.commit_dropdown(dd, idx, cx));
                    })
                    .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                        ent_a11y.update(cx, |view, cx| view.commit_dropdown(dd, idx, cx));
                    })
            }))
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
    list.sort_by_key(|a| a.to_lowercase());
    list.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    list
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.effective_theme();
        let is_hc = self.os_high_contrast || theme.id == ThemeId::HighContrast;
        let win_focused = self.focus_handle.is_focused(window);
        let border_w = if is_hc { px(2.0) } else { px(1.0) };
        let section = self.section;
        let focus_zone = self.focus_zone;
        let focused_ctrl = self.focused_control;
        let open_dd = self.open_dropdown;

        let rail = div()
            .id("settings-rail-tabs")
            .role(accesskit::Role::TabList)
            .aria_orientation(accesskit::Orientation::Vertical)
            .w(px(192.0))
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
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("SCRATCHPAD"),
                    )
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
                            .px_3()
                            .py(px(6.0))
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
                                theme.border_focused
                            } else if active {
                                theme.border_idle
                            } else {
                                theme.rail_bg
                            })
                            .text_color(if active {
                                theme.text_primary
                            } else {
                                theme.text_muted
                            })
                            .child(sec.label())
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                ent.update(cx, |view, cx| {
                                    view.section = sec;
                                    view.focus_zone = FocusZone::Rail;
                                    view.focused_control = 0;
                                    view.close_dropdown();
                                    cx.notify();
                                });
                            })
                            .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                ent_a11y.update(cx, |view, cx| {
                                    view.section = sec;
                                    view.focus_zone = FocusZone::Rail;
                                    view.focused_control = 0;
                                    view.close_dropdown();
                                    cx.notify();
                                });
                            })
                    })),
            )
            .child(
                div()
                    .px_2()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child("Esc closes · Live apply"),
            );

        let right_content = match section {
            SettingsSection::General => {
                let launch = self.settings.launch_at_login;
                let ctrl_focused =
                    win_focused && focus_zone == FocusZone::Content && focused_ctrl == 0;
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(section_header(
                        "General",
                        "Resident tray presence and Windows startup behavior.",
                        theme,
                    ))
                    .child(
                        div()
                            .p_4()
                            .bg(theme.surface_elevated)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child("Launch at login"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(theme.text_muted)
                                                    .child("Registers HKCU Run with --start-hidden"),
                                            ),
                                    )
                                    .child({
                                        let ent_tog = cx.entity().clone();
                                        let ent_tog_a11y = ent_tog.clone();
                                        // Outer wrapper creates a 2px gap so focus ring stays distinct when ON.
                                        div()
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
                                                    .aria_description("Registers HKCU Run with --start-hidden")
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
                                        .text_size(px(11.5))
                                        .text_color(theme.error_text)
                                        .child(err),
                                )
                            })
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(
                                div()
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
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child("Opening position"),
                                            )
                                            .when(
                                                self.settings.window_corner == WindowCorner::Free,
                                                |this| {
                                                    this.child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(theme.text_muted)
                                                            .child("Manually placed (dragged)"),
                                                    )
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_muted)
                                            .child(
                                                "Monitor corner where the popup appears when summoned. Independent of Always on top (Ctrl+Shift+P).",
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("window-corner-group")
                                            .role(accesskit::Role::RadioGroup)
                                            .aria_label("Opening position")
                                            .flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .children(WINDOW_CORNER_OPTIONS.iter().enumerate().map(
                                                |(idx, &corner)| {
                                                    let selected =
                                                        self.settings.window_corner == corner;
                                                    let item_focused =
                                                        self.focus_zone == FocusZone::Content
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
                                                                .aria_toggled(if selected {
                                                                    accesskit::Toggled::True
                                                                } else {
                                                                    accesskit::Toggled::False
                                                                })
                                                                .when(item_focused, |el| {
                                                                    el.aria_active_descendant()
                                                                })
                                                                .px_3()
                                                                .py_1p5()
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
                            )
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(info_row(
                                "Background tray icon",
                                if self.tray_active {
                                    "Active in notification area (Shell_NotifyIconW v4)"
                                } else {
                                    "Unavailable"
                                },
                                theme,
                            ))
                            .child(info_row(
                                "Reduced motion",
                                if self.reduced_motion {
                                    "System reduced motion active (static transitions)"
                                } else {
                                    "Static zero-wakeup UI (0.00 ms idle CPU)"
                                },
                                theme,
                            )),
                    )
            }
            SettingsSection::Typography => {
                let s = &self.settings;
                let preview_font = Font {
                    family: SharedString::from(s.font_family.clone()),
                    weight: FontWeight(s.font_weight as f32),
                    style: FontStyle::Normal,
                    ..Default::default()
                };
                let mono_font = Font {
                    family: SharedString::from("Cascadia Mono"),
                    weight: FontWeight(s.font_weight as f32),
                    style: FontStyle::Normal,
                    ..Default::default()
                };
                let lh = (s.font_size * 1.57).round();
                let h2_sz = (s.font_size * 1.21).round();
                let body_ratio = theme.body_contrast();
                let muted_ratio = theme.muted_contrast();

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .pb_4()
                    .child(section_header(
                        "Typography",
                        "Applies live to the editor and persists atomically.",
                        theme,
                    ))
                    .child(
                        div()
                            .p_4()
                            .bg(theme.surface_elevated)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(dropdown_row(
                                "ctrl-font-family",
                                "Font family",
                                "Installed DirectWrite families (typeahead when open)",
                                &s.font_family,
                                open_dd == OpenDropdown::FontFamily,
                                win_focused && focus_zone == FocusZone::Content && focused_ctrl == 0,
                                theme,
                                cx.entity().clone(),
                                0,
                                OpenDropdown::FontFamily,
                            ))
                            .when(open_dd == OpenDropdown::FontFamily, |this| {
                                this.child(self.render_dropdown_list(
                                    OpenDropdown::FontFamily,
                                    theme,
                                    cx,
                                ))
                            })
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(dropdown_row(
                                "ctrl-font-size",
                                "Font size",
                                "Clamped 11–24 px",
                                &format!("{} px", s.font_size.round() as i32),
                                open_dd == OpenDropdown::FontSize,
                                win_focused && focus_zone == FocusZone::Content && focused_ctrl == 1,
                                theme,
                                cx.entity().clone(),
                                1,
                                OpenDropdown::FontSize,
                            ))
                            .when(open_dd == OpenDropdown::FontSize, |this| {
                                this.child(self.render_dropdown_list(
                                    OpenDropdown::FontSize,
                                    theme,
                                    cx,
                                ))
                            })
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(dropdown_row(
                                "ctrl-font-weight",
                                "Font weight",
                                "Clamped 300–700",
                                Self::weight_label(s.font_weight),
                                open_dd == OpenDropdown::FontWeight,
                                win_focused && focus_zone == FocusZone::Content && focused_ctrl == 2,
                                theme,
                                cx.entity().clone(),
                                2,
                                OpenDropdown::FontWeight,
                            ))
                            .when(open_dd == OpenDropdown::FontWeight, |this| {
                                this.child(self.render_dropdown_list(
                                    OpenDropdown::FontWeight,
                                    theme,
                                    cx,
                                ))
                            })
                            .child(div().h(px(1.0)).bg(theme.border_idle))
                            .child(dropdown_row(
                                "ctrl-content-width",
                                "Editor measure",
                                "Maximum text line width inside editor canvas",
                                &Self::width_label(s.content_max_width),
                                open_dd == OpenDropdown::ContentWidth,
                                win_focused && focus_zone == FocusZone::Content && focused_ctrl == 3,
                                theme,
                                cx.entity().clone(),
                                3,
                                OpenDropdown::ContentWidth,
                            ))
                            .when(open_dd == OpenDropdown::ContentWidth, |this| {
                                this.child(self.render_dropdown_list(
                                    OpenDropdown::ContentWidth,
                                    theme,
                                    cx,
                                ))
                            }),
                    )
                    // Inline live-rendered specimen preview
                    .child(
                        div()
                            .p_4()
                            .bg(theme.bg)
                            .border_1()
                            .border_color(theme.border_idle)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child("LIVE SPECIMEN"),
                            )
                            .child(
                                div()
                                    .font(preview_font.clone())
                                    .text_size(px(h2_sz))
                                    .font_weight(FontWeight((s.font_weight + 200).min(800) as f32))
                                    .text_color(theme.text_primary)
                                    .child("Quick note specimen"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .font(preview_font)
                                    .text_size(px(s.font_size))
                                    .line_height(px(lh))
                                    .text_color(theme.text_primary)
                                    .child("Pack my box with five dozen liquor jugs. 0123456789")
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
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(format!(
                                        "Contrast: {body_ratio:.1}:1 body · {muted_ratio:.1}:1 muted · {:.2}× leading ({} / {} px)",
                                        lh / s.font_size,
                                        s.font_size.round() as i32,
                                        lh.round() as i32
                                    )),
                            ),
                    )
            }
            SettingsSection::Appearance => {
                let stored_theme = self.settings.theme_id.normalized();
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(section_header(
                        "Appearance",
                        "Choose a WCAG-verified theme preset. OS High Contrast overrides without altering your preference.",
                        theme,
                    ))
                    .child(
                        div()
                            .id("theme-radio-group")
                            .role(accesskit::Role::RadioGroup)
                            .aria_label("Theme presets")
                            .flex()
                            .flex_row()
                            .gap_3()
                            .children(THEME_OPTIONS.iter().enumerate().map(|(idx, &tid)| {
                                let preview = Theme::from_id(tid);
                                let selected = stored_theme == tid;
                                let focused = win_focused
                                    && focus_zone == FocusZone::Content
                                    && focused_ctrl == idx;
                                let ent = cx.entity().clone();
                                let ent_a11y = ent.clone();
                                // Outer ring marks keyboard focus; card accent/label marks selection.
                                div()
                                    .p(px(2.0))
                                    .flex_1()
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
                                            .aria_label(format!("{} theme", tid.label()))
                                            .aria_toggled(if selected {
                                                accesskit::Toggled::True
                                            } else {
                                                accesskit::Toggled::False
                                            })
                                            .when(focused, |el| el.aria_active_descendant())
                                            .p_3()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(preview.bg)
                                            .border(px(2.0))
                                            .border_color(if selected {
                                                preview.accent
                                            } else {
                                                theme.border_control
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .h(px(6.0))
                                                            .w(px(52.0))
                                                            .rounded_sm()
                                                            .bg(preview.text_primary),
                                                    )
                                                    .child(
                                                        div()
                                                            .h(px(4.0))
                                                            .w(px(74.0))
                                                            .rounded_sm()
                                                            .bg(preview.text_muted),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .pt_2()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(if tid == ThemeId::HighContrast {
                                                        preview.accent
                                                    } else {
                                                        preview.text_primary
                                                    })
                                                    .child(if selected {
                                                        format!("● {}", tid.label())
                                                    } else {
                                                        tid.label().to_owned()
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(preview.text_muted)
                                                    .child(format!("{:.1}:1", preview.body_contrast())),
                                            )
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                ent.update(cx, |view, cx| {
                                                    view.focus_zone = FocusZone::Content;
                                                    view.focused_control = idx;
                                                    view.select_theme(tid, cx);
                                                });
                                            })
                                            .on_a11y_action(
                                                accesskit::Action::Click,
                                                move |_, _, cx| {
                                                    ent_a11y.update(cx, |view, cx| {
                                                        view.focus_zone = FocusZone::Content;
                                                        view.focused_control = idx;
                                                        view.select_theme(tid, cx);
                                                    });
                                                },
                                            ),
                                    )
                            })),
                    )
                    .when(self.os_high_contrast, |this| {
                        this.child(
                            div()
                                .p_3()
                                .bg(theme.surface_elevated)
                                .border_1()
                                .border_color(theme.accent)
                                .rounded_md()
                                .text_size(px(12.0))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Windows High Contrast is active. Stored theme ({}) is preserved and will resume when High Contrast turns off.",
                                    stored_theme.label()
                                )),
                        )
                    })
            }
            SettingsSection::ShortcutsPrivacy => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_header(
                    "Shortcuts & Privacy",
                    "Local-only storage with zero network access or telemetry.",
                    theme,
                ))
                .child(
                    div()
                        .p_4()
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_idle)
                        .rounded_lg()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(info_row("Global summon / dismiss", &self.hotkey_label, theme))
                        .child(info_row("Open Settings", "Ctrl+,", theme))
                        .child(info_row("Always on top (keep visible)", "Ctrl+Shift+P", theme))
                        .child(info_row("Switch slots 1–5", "Ctrl+1..5 / Ctrl+Tab", theme))
                        .child(info_row("Find in slot / Link", "Ctrl+F / Ctrl+K", theme))
                        .child(info_row("Dismiss / Close dialog", "Escape", theme))
                        .child(info_row("Quit Scratchpad", "Ctrl+Shift+Q (or tray Quit)", theme))
                        .child(div().my_1().h(px(1.0)).bg(theme.border_idle))
                        .child(info_row(
                            "Data storage",
                            "Local %LOCALAPPDATA%\\Scratchpad (CRC32C WAL)",
                            theme,
                        )),
                ),
        };

        div()
            .id("scratchpad-settings-root")
            .role(accesskit::Role::Dialog)
            .aria_label("Scratchpad Settings")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .border(border_w)
            .border_color(theme.border_idle)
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
                    .flex_1()
                    .h_full()
                    .px_6()
                    .py_5()
                    .overflow_y_scroll()
                    .child(right_content),
            )
    }
}

fn section_header(title: &str, desc: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .id(SharedString::from(format!("section-hdr-{title}")))
                .role(accesskit::Role::Heading)
                .aria_level(2)
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(title.to_owned()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(desc.to_owned()),
        )
}

fn info_row(label: &str, value: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .text_size(px(12.0))
        .child(div().text_color(theme.text_primary).child(label.to_owned()))
        .child(div().text_color(theme.text_muted).child(value.to_owned()))
}

#[allow(clippy::too_many_arguments)]
fn dropdown_row(
    id: &'static str,
    title: &str,
    desc: &str,
    value: &str,
    expanded: bool,
    focused: bool,
    theme: Theme,
    entity: gpui::Entity<SettingsView>,
    ctrl_idx: usize,
    dd: OpenDropdown,
) -> impl IntoElement {
    let chevron = if expanded { "▴" } else { "▾" };
    let ent_click = entity.clone();
    let ent_a11y = entity;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(desc.to_owned()),
                ),
        )
        .child(
            div()
                .id(SharedString::from(id))
                .role(accesskit::Role::ComboBox)
                .aria_label(title.to_owned())
                .aria_description(desc.to_owned())
                .aria_value(value.to_owned())
                .aria_expanded(expanded)
                .when(focused, |el| el.aria_active_descendant())
                .px_3()
                .py(px(4.0))
                .rounded_md()
                .cursor_pointer()
                .bg(theme.bg)
                .border(px(2.0))
                .border_color(if focused || expanded {
                    theme.border_focused
                } else {
                    theme.border_control
                })
                .text_size(px(12.0))
                .text_color(theme.text_primary)
                .child(format!("{value}  {chevron}"))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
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
        )
}
