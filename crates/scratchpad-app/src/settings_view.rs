use crate::theme::Theme;
use crate::theme_catalog::{self, CatalogEntry, ThemePolarity};
use crate::update_service::{
    DEFAULT_RELEASES_PAGE_URL, InstallMode, UpdateController, UpdateErrorKind, UpdateEvent,
    UpdateState, UpdateUiMessage, VerifiedUpdateOffer,
};
use crate::view::{alt_mod_label, primary_mod_label};
use async_channel::Sender;
use gpui_kit::component::alert::{Alert, AlertVariant};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{
    RenderOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
    SettingsState,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, Axis, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window, accesskit, actions, div, prelude::FluentBuilder as _, px, rems,
};
#[cfg(target_os = "macos")]
use scratchpad_platform::IntegrationCheckState;
use scratchpad_platform::{StartupRegistrar, SystemIntegrationReport, SystemSettingsPane};
use scratchpad_storage::{AppSettings, ThemeId, WindowCorner};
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

#[cfg(windows)]
const FALLBACK_FONTS: [&str; 6] = [
    "Segoe UI Variable Text",
    "Segoe UI",
    "Calibri",
    "Georgia",
    "Cascadia Mono",
    "Consolas",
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
#[cfg(not(any(windows, target_os = "macos")))]
const FALLBACK_FONTS: [&str; 4] = [".SystemUIFont", "Sans", "Serif", "DejaVu Sans Mono"];

fn display_font_name(raw: &str) -> &str {
    if raw == ".SystemUIFont" {
        "System UI"
    } else {
        raw
    }
}

actions!(scratchpad_settings, [CloseSettings]);

pub fn bind_settings_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let close_key = "cmd-w";
    #[cfg(not(target_os = "macos"))]
    let close_key = "ctrl-w";
    cx.bind_keys([
        KeyBinding::new("escape", CloseSettings, Some("Settings")),
        KeyBinding::new(close_key, CloseSettings, Some("Settings")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    #[cfg(target_os = "macos")]
    Permissions,
    Typography,
    Appearance,
    ShortcutsPrivacy,
    Updates,
}

impl SettingsSection {
    #[cfg(target_os = "macos")]
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Permissions,
        Self::Typography,
        Self::Appearance,
        Self::ShortcutsPrivacy,
        Self::Updates,
    ];

    #[cfg(not(target_os = "macos"))]
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Typography,
        Self::Appearance,
        Self::ShortcutsPrivacy,
        Self::Updates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            #[cfg(target_os = "macos")]
            Self::Permissions => "Permissions",
            Self::Typography => "Typography",
            Self::Appearance => "Appearance",
            Self::ShortcutsPrivacy => "Keybinds",
            Self::Updates => "Updates",
        }
    }

    pub fn window_title(self) -> String {
        format!("Scratchpad Settings — {}", self.label())
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    pub fn from_index(ix: usize) -> Self {
        Self::ALL[ix.min(Self::ALL.len() - 1)]
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            #[cfg(target_os = "macos")]
            Self::Permissions => "permissions",
            Self::Typography => "typography",
            Self::Appearance => "appearance",
            Self::ShortcutsPrivacy => "shortcuts_privacy",
            Self::Updates => "updates",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "general" => Some(Self::General),
            #[cfg(target_os = "macos")]
            "permissions" => Some(Self::Permissions),
            "typography" => Some(Self::Typography),
            "appearance" => Some(Self::Appearance),
            "shortcuts_privacy" => Some(Self::ShortcutsPrivacy),
            "updates" => Some(Self::Updates),
            _ => None,
        }
    }
}

fn corner_slug(corner: WindowCorner) -> &'static str {
    match corner {
        WindowCorner::BottomLeft => "bottom-left",
        WindowCorner::BottomRight => "bottom-right",
        WindowCorner::TopLeft => "top-left",
        WindowCorner::TopRight => "top-right",
        WindowCorner::Center => "center",
        WindowCorner::Free => "free",
        WindowCorner::Unknown => "unknown",
    }
}

pub type ApplySettingsFn = Arc<dyn Fn(AppSettings, &mut App) + Send + Sync>;
pub type CloseSettingsFn = Arc<dyn Fn() + Send + Sync>;

pub struct SettingsView {
    pub focus_handle: FocusHandle,
    pub section: SettingsSection,
    settings_state: Entity<SettingsState>,
    font_family_select: Entity<SelectState<SearchableVec<String>>>,
    font_size_select: Entity<SelectState<SearchableVec<String>>>,
    font_weight_select: Entity<SelectState<SearchableVec<String>>>,
    content_width_select: Entity<SelectState<SearchableVec<String>>>,
    _subscriptions: Vec<Subscription>,
    pub settings: AppSettings,
    pub os_high_contrast: bool,
    startup_error: Option<String>,
    pub hotkey_error: Option<String>,
    hotkey_label: String,
    pub integration_report: SystemIntegrationReport,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    integration_feedback: Option<(String, bool)>,
    integration_controller: Arc<dyn SystemIntegrationController>,
    startup_registrar: Arc<dyn StartupRegistrar>,
    update_controller: Arc<dyn UpdateController>,
    update_tx: Sender<UpdateUiMessage>,
    pub update_state: UpdateState,
    last_verified_offer: Option<VerifiedUpdateOffer>,
    on_apply: ApplySettingsFn,
    on_close: CloseSettingsFn,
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
        update_controller: Arc<dyn UpdateController>,
        update_tx: Sender<UpdateUiMessage>,
        initial_update_state: UpdateState,
        initial_update_offer: Option<VerifiedUpdateOffer>,
        on_apply: ApplySettingsFn,
        on_close: CloseSettingsFn,
        window: &mut Window,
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
        let font_display_labels: Vec<String> = font_families
            .iter()
            .map(|f| display_font_name(f).to_owned())
            .collect();
        let initial_family_ix = font_families
            .iter()
            .position(|f| f.eq_ignore_ascii_case(&settings.font_family))
            .unwrap_or(0);
        let font_family_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(font_display_labels),
                Some(IndexPath::default().row(initial_family_ix)),
                window,
                cx,
            )
            .searchable(true)
        });

        let size_labels: Vec<String> = FONT_SIZE_OPTIONS
            .iter()
            .map(|s| format!("{} px", s.round() as i32))
            .collect();
        let initial_size_ix = FONT_SIZE_OPTIONS
            .iter()
            .position(|&s| (s - settings.font_size).abs() < 0.1)
            .unwrap_or(3);
        let font_size_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(size_labels),
                Some(IndexPath::default().row(initial_size_ix)),
                window,
                cx,
            )
        });

        let weight_labels: Vec<String> = FONT_WEIGHT_OPTIONS
            .iter()
            .map(|&(_, l)| l.to_owned())
            .collect();
        let initial_weight_ix = FONT_WEIGHT_OPTIONS
            .iter()
            .position(|&(w, _)| w == settings.font_weight)
            .unwrap_or(1);
        let font_weight_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(weight_labels),
                Some(IndexPath::default().row(initial_weight_ix)),
                window,
                cx,
            )
        });

        let width_labels: Vec<String> = CONTENT_WIDTH_OPTIONS
            .iter()
            .map(|&(_, l)| l.to_owned())
            .collect();
        let initial_width_ix = CONTENT_WIDTH_OPTIONS
            .iter()
            .position(|&(w, _)| (w - settings.content_max_width).abs() < 1.0)
            .unwrap_or(4);
        let content_width_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(width_labels),
                Some(IndexPath::default().row(initial_width_ix)),
                window,
                cx,
            )
        });

        let settings_state = cx.new(|cx| {
            let mut state = SettingsState::new(window, cx);
            state.set_selected_index(
                SelectIndex {
                    page_ix: initial_section.index(),
                    group_ix: None,
                },
                cx,
            );
            state
        });

        let integration_report = integration_controller.query_report(settings.launch_at_login);

        let mut subs = Vec::new();
        let families_for_sub = font_families;
        subs.push(cx.subscribe(
            &font_family_select,
            move |this, state, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(_)) = event else {
                    return;
                };
                if let Some(ix) = state.read(cx).selected_index(cx)
                    && let Some(family) = families_for_sub.get(ix.row)
                {
                    this.settings.font_family = family.clone();
                    this.emit_change(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe(
            &font_size_select,
            |this, state, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(_)) = event else {
                    return;
                };
                if let Some(ix) = state.read(cx).selected_index(cx)
                    && let Some(&sz) = FONT_SIZE_OPTIONS.get(ix.row)
                {
                    this.settings.font_size = sz;
                    this.emit_change(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe(
            &font_weight_select,
            |this, state, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(_)) = event else {
                    return;
                };
                if let Some(ix) = state.read(cx).selected_index(cx)
                    && let Some(&(w, _)) = FONT_WEIGHT_OPTIONS.get(ix.row)
                {
                    this.settings.font_weight = w;
                    this.emit_change(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe(
            &content_width_select,
            |this, state, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(_)) = event else {
                    return;
                };
                if let Some(ix) = state.read(cx).selected_index(cx)
                    && let Some(&(w, _)) = CONTENT_WIDTH_OPTIONS.get(ix.row)
                {
                    this.settings.content_max_width = w;
                    this.emit_change(cx);
                    cx.notify();
                }
            },
        ));
        subs.push(
            cx.observe_in(&settings_state, window, |this, state, window, cx| {
                let sec = SettingsSection::from_index(state.read(cx).selected_index().page_ix);
                this.section = sec;
                window.set_window_title(&sec.window_title());
            }),
        );

        let eff = Theme::effective(&settings.theme_id, os_high_contrast);
        let a11y = scratchpad_platform::current::query_accessibility_settings();
        eff.sync_component_theme(
            os_high_contrast || eff.id.is_high_contrast(),
            a11y.reduced_motion,
            cx,
        );

        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            section: initial_section,
            settings_state,
            font_family_select,
            font_size_select,
            font_weight_select,
            content_width_select,
            _subscriptions: subs,
            settings,
            os_high_contrast,
            startup_error,
            hotkey_error,
            hotkey_label,
            integration_report,
            integration_feedback: None,
            integration_controller,
            startup_registrar,
            update_controller,
            update_tx,
            update_state: initial_update_state,
            last_verified_offer: initial_update_offer,
            on_apply,
            on_close,
        }
    }

    pub fn sync_external_settings(&mut self, settings: AppSettings, cx: &mut Context<Self>) {
        if self.settings != settings {
            self.settings = settings;
            cx.notify();
        }
    }

    pub fn set_update_state(&mut self, next: UpdateState, cx: &mut Context<Self>) {
        if let UpdateState::UpdateAvailable { ref offer } = next {
            self.last_verified_offer = Some((**offer).clone());
        } else if matches!(
            next,
            UpdateState::Idle | UpdateState::UpToDate { .. } | UpdateState::JustUpdated { .. }
        ) {
            self.last_verified_offer = None;
        }
        if self.update_state != next {
            self.update_state = next;
            cx.notify();
        }
    }

    fn run_update_primary_action(&mut self, cx: &mut Context<Self>) {
        let mode = self.update_controller.install_mode();
        match self.update_state.clone() {
            UpdateState::Idle | UpdateState::UpToDate { .. } | UpdateState::JustUpdated { .. } => {
                self.update_controller
                    .start_check(&self.settings, true, self.update_tx.clone());
            }
            UpdateState::Checking | UpdateState::Downloading { .. } => {
                self.update_controller.cancel();
            }
            UpdateState::UpdateAvailable { offer } => {
                if mode.supports_in_app_install() {
                    self.update_controller
                        .start_download(*offer, self.update_tx.clone());
                } else {
                    self.update_controller.open_external_url(&offer.release_url);
                }
            }
            UpdateState::ReadyToInstall {
                staged_path,
                release_url,
                ..
            } => {
                if mode.supports_in_app_install()
                    && let Some(offer) = self.last_verified_offer.clone()
                {
                    let _ = self.update_tx.try_send(UpdateUiMessage::PrepareAndInstall {
                        staged_path,
                        offer: Box::new(offer),
                    });
                } else {
                    self.update_controller.open_external_url(&release_url);
                }
            }
            UpdateState::Error {
                retryable,
                fallback_url,
                ..
            } => {
                if retryable {
                    self.update_controller.start_check(
                        &self.settings,
                        true,
                        self.update_tx.clone(),
                    );
                } else {
                    self.update_controller.open_external_url(&fallback_url);
                }
            }
            UpdateState::Verifying { .. } | UpdateState::Installing { .. } => {}
        }
        cx.notify();
    }

    fn run_update_secondary_action(&mut self, cx: &mut Context<Self>) {
        match self.update_state.clone() {
            UpdateState::UpdateAvailable { offer } => {
                #[cfg(any(windows, target_os = "macos"))]
                {
                    self.settings.skipped_update_version = Some(offer.version.to_string());
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                {
                    self.settings.skipped_update_version = Some(offer.version);
                }
                self.last_verified_offer = None;
                self.update_state = UpdateState::Idle;
                let _ = self
                    .update_tx
                    .try_send(UpdateUiMessage::Event(UpdateEvent::Reset));
                self.emit_change(cx);
            }
            UpdateState::ReadyToInstall { release_url, .. }
            | UpdateState::Error {
                fallback_url: release_url,
                ..
            } => {
                self.update_controller.open_external_url(&release_url);
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn effective_theme(&self) -> Theme {
        Theme::effective(&self.settings.theme_id, self.os_high_contrast)
    }

    pub fn startup_error(&self) -> Option<&str> {
        self.startup_error.as_deref()
    }

    pub fn active_section(&self, cx: &App) -> SettingsSection {
        SettingsSection::from_index(self.settings_state.read(cx).selected_index().page_ix)
    }

    pub fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.section = section;
        self.settings_state.update(cx, |state, cx| {
            state.set_selected_index(
                SelectIndex {
                    page_ix: section.index(),
                    group_ix: None,
                },
                cx,
            );
        });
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

    pub fn select_theme(&mut self, id: ThemeId, cx: &mut Context<Self>) {
        self.settings.theme_id = id.resolve_known(theme_catalog::is_known_theme_id);
        let eff = self.effective_theme();
        let a11y = scratchpad_platform::current::query_accessibility_settings();
        eff.sync_component_theme(
            self.os_high_contrast || eff.id.is_high_contrast(),
            a11y.reduced_motion,
            cx,
        );
        self.emit_change(cx);
        cx.notify();
    }

    pub fn select_window_corner(&mut self, corner: WindowCorner, cx: &mut Context<Self>) {
        self.settings.window_corner = corner.normalized();
        self.emit_change(cx);
        cx.notify();
    }

    pub fn toggle_launch_at_login(&mut self, desired: bool, cx: &mut Context<Self>) {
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

    fn emit_change(&self, cx: &mut Context<Self>) {
        let clean = self.settings.clone().sanitized();
        let cb = self.on_apply.clone();
        cb(clean, cx);
    }

    fn on_close_settings(
        &mut self,
        _: &CloseSettings,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        (self.on_close)();
        window.remove_window();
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

fn swatch_dot(
    color: impl Into<gpui_kit::Hsla>,
    border: impl Into<gpui_kit::Hsla>,
) -> impl IntoElement {
    div()
        .size_2()
        .rounded_full()
        .bg(color.into())
        .border_1()
        .border_color(border.into())
}

fn shortcut_row(label: &'static str, keys: String) -> impl IntoElement {
    h_flex()
        .w_full()
        .min_w_0()
        .justify_between()
        .gap_3()
        .py_1()
        .text_sm()
        .child(div().flex_none().child(label))
        .child(Kbd::label(keys))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let eff_theme = self.effective_theme();
        let is_hc = self.os_high_contrast || eff_theme.id.is_high_contrast();
        let stored_theme = self.settings.theme_id.clone();
        let launch_at_login = self.settings.launch_at_login;
        let current_corner = self.settings.window_corner;
        let startup_error = self.startup_error.clone();
        let hotkey_error = self.hotkey_error.clone();
        let hotkey_label = self.hotkey_label.clone();
        let os_hc = self.os_high_contrast;
        let mod_lbl = primary_mod_label();
        let alt_lbl = alt_mod_label();
        let ent = cx.entity().clone();

        // --- Page 1: General ---
        let ent_corner = ent.clone();
        let ent_switch = ent.clone();

        let mut general_group = SettingGroup::new().item(SettingItem::new(
            "Launch at login",
            SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                let ent_sw = ent_switch.clone();
                Switch::new("toggle-launch-login")
                    .checked(launch_at_login)
                    .accessibility_label("Launch at login")
                    .on_change(move |next: &bool, _, cx| {
                        let desired = *next;
                        ent_sw.update(cx, |this, cx| {
                            this.toggle_launch_at_login(desired, cx);
                        });
                    })
            }),
        ));

        if let Some(err) = startup_error {
            general_group = general_group.item(SettingItem::render(move |_, _, _| {
                div()
                    .id("startup-error-banner")
                    .test_support()
                    .w_full()
                    .child(
                        Alert::new("startup-error-alert", err.clone())
                            .with_variant(AlertVariant::Error)
                            .w_full(),
                    )
            }));
        }

        general_group = general_group.item(
            SettingItem::new(
                "Opening position",
                SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                    let selected_corner_ix = WINDOW_CORNER_OPTIONS
                        .iter()
                        .position(|&c| c == current_corner);
                    let ent_c = ent_corner.clone();
                    RadioGroup::horizontal("window-corner-group")
                        .selected_index(selected_corner_ix)
                        .on_change(move |ix: &usize, _, cx| {
                            if let Some(&corner) = WINDOW_CORNER_OPTIONS.get(*ix) {
                                ent_c.update(cx, |this, cx| {
                                    this.select_window_corner(corner, cx);
                                });
                            }
                        })
                        .children(WINDOW_CORNER_OPTIONS.iter().map(|&corner| {
                            Radio::new(SharedString::from(format!(
                                "corner-option-{}",
                                corner_slug(corner)
                            )))
                            .label(corner.label())
                        }))
                }),
            )
            .layout(Axis::Vertical)
            .description("Monitor corner where Scratchpad appears when summoned."),
        );

        let general_page = SettingPage::new(SettingsSection::General.label()).group(general_group);

        // --- Optional Page: Permissions (macOS) ---
        #[cfg(target_os = "macos")]
        let permissions_page = {
            let report = self.integration_report.clone();
            let feedback = self.integration_feedback.clone();
            let mut perm_group = SettingGroup::new();
            if let Some((msg, is_err)) = feedback {
                let variant = if is_err {
                    AlertVariant::Error
                } else {
                    AlertVariant::Info
                };
                perm_group = perm_group.item(SettingItem::render(move |_, _, _| {
                    Alert::new("perm-feedback-alert", msg.clone())
                        .with_variant(variant)
                        .w_full()
                }));
            }
            for item in report.items {
                let item_id = item.id;
                let primary_label = item.primary_action_label;
                let pane = item.settings_pane;
                let title = item.title;
                let badge = item.badge;
                let detail = item.detail;
                let state = item.state;
                let ent_act = ent.clone();
                let ent_pane = ent.clone();
                perm_group = perm_group.item(SettingItem::render(move |_, _, cx| {
                    let (badge_fg, badge_border) = match state {
                        IntegrationCheckState::Ready => (cx.theme().primary, cx.theme().primary),
                        IntegrationCheckState::Optional => {
                            (cx.theme().muted_foreground, cx.theme().input)
                        }
                        IntegrationCheckState::NeedsAttention => {
                            (cx.theme().danger, cx.theme().danger)
                        }
                    };
                    let mut actions = h_flex().flex_wrap().items_center().gap_2();
                    if let Some(label) = primary_label {
                        let ea = ent_act.clone();
                        actions = actions.child(
                            Button::new(SharedString::from(format!("perm-action-{item_id}")))
                                .primary()
                                .small()
                                .label(label)
                                .on_click(move |_, _, cx| {
                                    ea.update(cx, |v, cx| v.run_integration_action(item_id, cx));
                                }),
                        );
                    }
                    if let Some(target_pane) = pane {
                        let btn_label = match target_pane {
                            SystemSettingsPane::Accessibility => "Open Accessibility…",
                            SystemSettingsPane::LoginItems => "Open Login Items…",
                            SystemSettingsPane::KeyboardShortcuts => "Open Keyboard Shortcuts…",
                        };
                        let ep = ent_pane.clone();
                        actions = actions.child(
                            Button::new(SharedString::from(format!("perm-pane-{item_id}")))
                                .outline()
                                .small()
                                .label(btn_label)
                                .on_click(move |_, _, cx| {
                                    ep.update(cx, |v, cx| v.open_integration_pane(target_pane, cx));
                                }),
                        );
                    }
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .p_3()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(cx.theme().foreground)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(badge_border)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_fg)
                                        .child(badge.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail.clone()),
                        )
                        .when(primary_label.is_some() || pane.is_some(), |el| {
                            el.child(actions)
                        })
                }));
            }
            SettingPage::new(SettingsSection::Permissions.label()).group(perm_group)
        };

        // --- Page: Typography ---
        let ff_sel = self.font_family_select.clone();
        let sz_sel = self.font_size_select.clone();
        let wt_sel = self.font_weight_select.clone();
        let cw_sel = self.content_width_select.clone();

        let typography_page = SettingPage::new(SettingsSection::Typography.label()).group(
            SettingGroup::new()
                .item(SettingItem::new(
                    "Font",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        Select::new(&ff_sel).small().w(rems(13.75))
                    }),
                ))
                .item(SettingItem::new(
                    "Size",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        Select::new(&sz_sel).small().w(rems(13.75))
                    }),
                ))
                .item(SettingItem::new(
                    "Weight",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        Select::new(&wt_sel).small().w(rems(13.75))
                    }),
                ))
                .item(SettingItem::new(
                    "Line width",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        Select::new(&cw_sel).small().w(rems(13.75))
                    }),
                )),
        );

        // --- Page: Appearance ---
        let all_themes = theme_catalog::grouped_entries();
        let mut appearance_page = SettingPage::new(SettingsSection::Appearance.label());

        if os_hc {
            let saved_label = theme_catalog::label_for(&stored_theme);
            let msg = format!(
                "High Contrast is on. Your saved theme ({saved_label}) resumes when turned off."
            );
            appearance_page = appearance_page.group(SettingGroup::new().item(SettingItem::render(
                move |_, _, _| {
                    div()
                        .id("hc-override-status")
                        .test_support()
                        .w_full()
                        .child(
                            Alert::new("hc-override-alert", msg.clone())
                                .with_variant(AlertVariant::Info)
                                .w_full(),
                        )
                },
            )));
        }

        for pol in ThemePolarity::ALL {
            let group_entries: Vec<&'static CatalogEntry> = all_themes
                .iter()
                .copied()
                .filter(|e| e.polarity == pol)
                .collect();
            if group_entries.is_empty() {
                continue;
            }
            let heading = format!("{} ({})", pol.heading(), group_entries.len());
            let stored_for_group = stored_theme.clone();
            let ent_for_group = ent.clone();
            appearance_page = appearance_page.group(SettingGroup::new().title(heading).item(
                SettingItem::render(move |_, _, cx| {
                    let mut rows = Vec::new();
                    for chunk in group_entries.chunks(2) {
                        let mut row = h_flex().w_full().min_w_0().gap_3();
                        for entry in chunk {
                            let preview = &entry.theme;
                            let tid = entry.id.clone();
                            let tid_a11y = tid.clone();
                            let selected = stored_for_group == tid;
                            let label = entry.label.clone();
                            let ent_click = ent_for_group.clone();
                            let ent_a11y = ent_for_group.clone();
                            let card_id =
                                SharedString::from(format!("theme-card-{}", entry.id.as_str()));

                            row = row.child(
                                v_flex()
                                    .id(card_id)
                                    .test_support()
                                    .role(accesskit::Role::RadioButton)
                                    .aria_label(label.clone())
                                    .aria_toggled(if selected {
                                        accesskit::Toggled::True
                                    } else {
                                        accesskit::Toggled::False
                                    })
                                    .flex_1()
                                    .min_w_0()
                                    .p_3()
                                    .gap_1()
                                    .rounded(cx.theme().radius)
                                    .bg(preview.bg)
                                    .border(if selected || is_hc { px(2.0) } else { px(1.0) })
                                    .border_color(if selected {
                                        if is_hc {
                                            cx.theme().ring
                                        } else {
                                            preview.accent.into()
                                        }
                                    } else {
                                        cx.theme().border
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .h_1()
                                                            .w_3_5()
                                                            .rounded(cx.theme().radius_tokens().sm)
                                                            .bg(preview.text_primary),
                                                    )
                                                    .child(
                                                        div()
                                                            .h_1()
                                                            .w_4_5()
                                                            .rounded(cx.theme().radius_tokens().sm)
                                                            .bg(preview.text_muted),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .flex_none()
                                                    .gap_1()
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
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .justify_between()
                                            .gap_1()
                                            .pt_1()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .text_xs()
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
                                                        .px_1()
                                                        .rounded(cx.theme().radius_tokens().sm)
                                                        .bg(preview.code_bg)
                                                        .text_xs()
                                                        .text_color(preview.text_muted)
                                                        .child("Custom"),
                                                )
                                            }),
                                    )
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        ent_click.update(cx, |view, cx| {
                                            view.select_theme(tid.clone(), cx);
                                        });
                                    })
                                    .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                        ent_a11y.update(cx, |view, cx| {
                                            view.select_theme(tid_a11y.clone(), cx);
                                        });
                                    }),
                            );
                        }
                        if chunk.len() == 1 {
                            row = row.child(div().flex_1().min_w_0());
                        }
                        rows.push(row);
                    }
                    v_flex().w_full().min_w_0().gap_2().children(rows)
                }),
            ));
        }

        // --- Page: Keybinds ---
        let mut keybinds_group = SettingGroup::new();
        if let Some(err) = hotkey_error {
            keybinds_group = keybinds_group.item(SettingItem::render(move |_, _, _| {
                div()
                    .id("hotkey-error-banner")
                    .test_support()
                    .w_full()
                    .child(
                        Alert::new("hotkey-error-alert", err.clone())
                            .with_variant(AlertVariant::Error)
                            .w_full(),
                    )
            }));
        }
        let keybind_rows = [
            ("Show or hide", hotkey_label),
            ("Settings", format!("{mod_lbl}+,")),
            ("Always on top", format!("{mod_lbl}+Shift+P")),
            ("New tab", format!("{mod_lbl}+T")),
            ("Close tab", format!("{mod_lbl}+Shift+W")),
            ("Rename tab", "F2".to_owned()),
            (
                "Switch tabs",
                if cfg!(target_os = "macos") {
                    "⌘1–9, ⌃Tab, ⌘⇧[ / ]".to_owned()
                } else {
                    format!("{mod_lbl}/{alt_lbl}+1–9, Ctrl+Tab")
                },
            ),
            ("Find", format!("{mod_lbl}+F")),
            ("Add link", format!("{mod_lbl}+K")),
            ("Inline code", format!("{mod_lbl}+E / {mod_lbl}+`")),
            (
                "Code block",
                if cfg!(target_os = "macos") {
                    "⌘⇧E, ``` + Return".to_owned()
                } else {
                    format!("{mod_lbl}+Shift+E, ``` + Enter")
                },
            ),
            ("Hide", "Esc".to_owned()),
            (
                "Quit",
                if cfg!(target_os = "macos") {
                    "⌘Q".to_owned()
                } else {
                    format!("{mod_lbl}+Shift+Q")
                },
            ),
        ];
        keybinds_group = keybinds_group.item(SettingItem::render(move |_, _, _| {
            v_flex().w_full().min_w_0().gap_1().children(
                keybind_rows
                    .iter()
                    .map(|(label, keys)| shortcut_row(label, keys.clone())),
            )
        }));
        let keybinds_page =
            SettingPage::new(SettingsSection::ShortcutsPrivacy.label()).group(keybinds_group);

        // --- Page: Updates ---
        let upd_mode = self.update_controller.install_mode();
        let upd_ver = self.update_controller.current_version().to_owned();
        let upd_state = self.update_state.clone();
        let upd_auto = self.settings.auto_check_updates;
        let upd_pre = self.settings.prerelease_updates;
        let upd_last_checked = self
            .settings
            .last_update_check_unix
            .map(format_relative_time)
            .unwrap_or_else(|| "Never checked".to_owned());
        let ent_upd = ent.clone();
        let ent_upd_sec = ent.clone();
        let ent_upd_link = ent.clone();
        let ent_upd_auto = ent.clone();
        let ent_upd_pre = ent.clone();

        let upd_status_item = SettingItem::render(move |_, _, cx| {
            let has_secondary = matches!(upd_state, UpdateState::UpdateAvailable { .. })
                || matches!(
                    upd_state,
                    UpdateState::ReadyToInstall { .. } if upd_mode.supports_in_app_install()
                )
                || matches!(
                    upd_state,
                    UpdateState::Error {
                        retryable: true,
                        ..
                    }
                );
            let is_busy = matches!(
                upd_state,
                UpdateState::Verifying { .. } | UpdateState::Installing { .. }
            );
            let (title, detail, primary_lbl, secondary_lbl, is_err, progress, progress_lbl) =
                match &upd_state {
                    UpdateState::Idle => (
                        "Ready to check".to_owned(),
                        if upd_auto {
                            format!("{upd_last_checked}. Automatic checks are enabled (daily).")
                        } else {
                            format!(
                                "{upd_last_checked}. No requests leave your device unless you check or enable auto-check."
                            )
                        },
                        "Check for updates",
                        None,
                        false,
                        None,
                        "Update progress",
                    ),
                    UpdateState::Checking => (
                        "Checking for updates…".to_owned(),
                        "Fetching signed release manifest over HTTPS.".to_owned(),
                        "Cancel",
                        None,
                        false,
                        None,
                        "Checking for updates",
                    ),
                    UpdateState::UpToDate { .. } => (
                        format!("Scratchpad {upd_ver} is up to date"),
                        upd_last_checked.clone(),
                        "Check again",
                        None,
                        false,
                        None,
                        "Update progress",
                    ),
                    UpdateState::UpdateAvailable { offer } => {
                        #[cfg(any(windows, target_os = "macos"))]
                        let sz = offer.asset.size_bytes;
                        #[cfg(not(any(windows, target_os = "macos")))]
                        let sz = offer.size_bytes;
                        let size_txt = format_bytes(sz);
                        let action = if upd_mode.supports_in_app_install() {
                            "Download & verify"
                        } else {
                            "Open release page"
                        };
                        let detail = if upd_mode.supports_in_app_install() {
                            format!("Signed manifest verified ({size_txt}).")
                        } else {
                            format!(
                                "Signed manifest verified ({size_txt}). Updates are installed manually from GitHub Releases."
                            )
                        };
                        (
                            format!("Version {} available", offer.version),
                            detail,
                            action,
                            Some("Skip version"),
                            false,
                            None,
                            "Update progress",
                        )
                    }
                    UpdateState::Downloading {
                        version,
                        bytes_received,
                        total_bytes,
                    } => {
                        let pct = if *total_bytes > 0 {
                            ((*bytes_received as f64 / *total_bytes as f64) * 100.0)
                                .clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        (
                            format!("Downloading {version}… ({pct:.0}%)"),
                            format!(
                                "{} / {}",
                                format_bytes(*bytes_received),
                                format_bytes(*total_bytes)
                            ),
                            "Cancel",
                            None,
                            false,
                            Some(pct as f32),
                            "Update download progress",
                        )
                    }
                    UpdateState::Verifying { version } => (
                        format!("Verifying {version}…"),
                        "Checking exact size, SHA-256 digest, and OS signature.".to_owned(),
                        "Verifying…",
                        None,
                        false,
                        Some(100.0),
                        "Verifying update",
                    ),
                    UpdateState::ReadyToInstall {
                        version,
                        authenticode_verified,
                        ..
                    } => {
                        let sig = if *authenticode_verified {
                            "Manifest signature, SHA-256, and Authenticode verified."
                        } else {
                            "Manifest signature and SHA-256 verified (installer is Authenticode-unsigned; SmartScreen may warn)."
                        };
                        (
                            format!("Version {version} verified and ready"),
                            sig.to_owned(),
                            if upd_mode.supports_in_app_install() {
                                "Install & restart"
                            } else {
                                "Open release page"
                            },
                            has_secondary.then_some("Open releases"),
                            false,
                            None,
                            "Update progress",
                        )
                    }
                    UpdateState::Installing { version } => (
                        format!("Installing {version}…"),
                        "Scratchpad will close cleanly, upgrade, and preserve your notes."
                            .to_owned(),
                        "Installing…",
                        None,
                        false,
                        None,
                        "Installing update",
                    ),
                    UpdateState::JustUpdated {
                        from_version,
                        version,
                    } => {
                        let detail = match from_version {
                            Some(prev) => format!(
                                "Upgraded from {prev} to {version}. Your notes and settings were preserved."
                            ),
                            None => format!(
                                "Now running version {version}. Your notes and settings were preserved."
                            ),
                        };
                        (
                            format!("Updated to Scratchpad {version}"),
                            detail,
                            "Check for updates",
                            None,
                            false,
                            None,
                            "Update complete",
                        )
                    }
                    UpdateState::Error {
                        kind,
                        message,
                        retryable,
                        ..
                    } => {
                        let heading = match kind {
                            UpdateErrorKind::Verification
                            | UpdateErrorKind::HashMismatch
                            | UpdateErrorKind::CodeSignature
                            | UpdateErrorKind::ReparsePoint => "Update verification failed",
                            UpdateErrorKind::RateLimited => "Update check rate limited",
                            _ => "Update error",
                        };
                        (
                            heading.to_owned(),
                            message.clone(),
                            if *retryable { "Retry" } else { "Open releases" },
                            has_secondary.then_some("Open releases"),
                            true,
                            None,
                            "Update progress",
                        )
                    }
                };

            let ep = ent_upd.clone();
            let es = ent_upd_sec.clone();
            let el = ent_upd_link.clone();
            let mut action_row = h_flex().flex_wrap().items_center().gap_2();
            action_row = action_row.child(
                Button::new("updates-primary-btn")
                    .primary()
                    .small()
                    .disabled(is_busy)
                    .label(primary_lbl)
                    .on_click(move |_, _, cx| {
                        ep.update(cx, |v, cx| v.run_update_primary_action(cx));
                    }),
            );
            if let Some(sec_lbl) = secondary_lbl {
                action_row = action_row.child(
                    Button::new("updates-secondary-btn")
                        .outline()
                        .small()
                        .label(sec_lbl)
                        .on_click(move |_, _, cx| {
                            es.update(cx, |v, cx| v.run_update_secondary_action(cx));
                        }),
                );
            }
            action_row = action_row.child(
                Button::new("updates-releases-link")
                    .ghost()
                    .small()
                    .label("GitHub Releases ↗")
                    .on_click(move |_, _, cx| {
                        el.update(cx, |v, _| {
                            v.update_controller
                                .open_external_url(DEFAULT_RELEASES_PAGE_URL);
                        });
                    }),
            );

            v_flex()
                .id("updates-status-card")
                .test_support()
                .w_full()
                .min_w_0()
                .gap_3()
                .p_3()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(if is_err {
                    cx.theme().danger
                } else {
                    cx.theme().border
                })
                .child(
                    v_flex()
                        .id("updates-live-summary")
                        .role(if is_err {
                            accesskit::Role::Alert
                        } else {
                            accesskit::Role::Status
                        })
                        .w_full()
                        .gap_1()
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_err {
                                            cx.theme().danger
                                        } else {
                                            cx.theme().foreground
                                        })
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("{upd_ver} · {}", upd_mode.label())),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        ),
                )
                .when_some(progress, |this, pct| {
                    this.child(
                        div()
                            .id("updates-progress-bar")
                            .role(accesskit::Role::ProgressIndicator)
                            .aria_label(progress_lbl)
                            .aria_numeric_value(pct as f64)
                            .aria_min_numeric_value(0.0)
                            .aria_max_numeric_value(100.0)
                            .aria_value(format!("{pct:.0}%"))
                            .w_full()
                            .h(px(6.0))
                            .rounded_full()
                            .bg(cx.theme().muted)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(pct / 100.0))
                                    .bg(cx.theme().primary),
                            ),
                    )
                })
                .child(action_row)
        });

        let mut updates_group = SettingGroup::new()
            .item(upd_status_item)
            .item(
                SettingItem::new(
                    "Check for updates automatically",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        let e = ent_upd_auto.clone();
                        Switch::new("toggle-auto-check-updates")
                            .checked(upd_auto)
                            .on_click(move |checked, _, cx| {
                                let desired = *checked;
                                e.update(cx, |v, cx| {
                                    v.settings.auto_check_updates = desired;
                                    v.emit_change(cx);
                                    cx.notify();
                                });
                            })
                    }),
                )
                .description("Off by default. Zero startup or background traffic unless enabled."),
            )
            .item(
                SettingItem::new(
                    "Include prerelease versions",
                    SettingField::element(move |_: &RenderOptions, _: &mut Window, _: &mut App| {
                        let e = ent_upd_pre.clone();
                        Switch::new("toggle-prerelease-updates")
                            .checked(upd_pre)
                            .on_click(move |checked, _, cx| {
                                let desired = *checked;
                                e.update(cx, |v, cx| {
                                    v.settings.prerelease_updates = desired;
                                    v.emit_change(cx);
                                    cx.notify();
                                });
                            })
                    }),
                )
                .description("Opt in to alpha, beta, or release-candidate builds."),
            );
        if !upd_mode.supports_in_app_install() {
            let note = match upd_mode {
                InstallMode::WindowsPortable => {
                    "Portable builds verify release manifests locally and open GitHub Releases for manual download so your portable folder is never overwritten."
                }
                InstallMode::MacOsBundle => {
                    "macOS builds verify release manifests locally and open GitHub Releases for manual download until notarized Developer ID auto-updates ship."
                }
                InstallMode::DevBuild => {
                    "Development build detected — in-app installation is disabled."
                }
                _ => "In-app installation is unavailable for this installation layout.",
            };
            updates_group = updates_group.item(SettingItem::render(move |_, _, _| {
                Alert::new("updates-mode-note", note)
                    .with_variant(AlertVariant::Info)
                    .w_full()
            }));
        }
        let updates_page = SettingPage::new(SettingsSection::Updates.label()).group(updates_group);

        let mut settings_widget = Settings::new("scratchpad-settings")
            .searchable(false)
            .sidebar_width(rems(11.5).to_pixels(rem))
            .state(&self.settings_state)
            .page(general_page);
        #[cfg(target_os = "macos")]
        {
            settings_widget = settings_widget.page(permissions_page);
        }
        settings_widget = settings_widget
            .page(typography_page)
            .page(appearance_page)
            .page(keybinds_page)
            .page(updates_page);

        div()
            .id("scratchpad-settings-root")
            .test_support()
            .aria_label("Scratchpad Settings")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .bg(cx.theme().background)
            .on_action(cx.listener(Self::on_close_settings))
            .child(settings_widget)
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else if bytes as f64 >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_relative_time(ts_unix: i64) -> String {
    let now = crate::update_service::now_unix_secs();
    let delta = now.saturating_sub(ts_unix).max(0);
    if delta < 60 {
        "Last checked just now".to_owned()
    } else if delta < 3600 {
        format!("Last checked {} min ago", delta / 60)
    } else if delta < 86_400 {
        format!("Last checked {} hr ago", delta / 3600)
    } else {
        let days = delta / 86_400;
        if days == 1 {
            "Last checked 1 day ago".to_owned()
        } else {
            format!("Last checked {days} days ago")
        }
    }
}
