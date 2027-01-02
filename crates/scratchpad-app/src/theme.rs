use crate::theme_catalog;
#[cfg(test)]
pub use crate::theme_color::contrast_ratio;
use gpui_kit::component::{SpacingTokens, Theme as ComponentTheme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, px, rgb, rgba};
use scratchpad_storage::ThemeId;

#[derive(Debug, Clone, Copy)]
pub struct SyntaxPalette {
    pub comment: Rgba,
    pub keyword: Rgba,
    pub string: Rgba,
    pub number: Rgba,
    pub type_name: Rgba,
    pub function: Rgba,
    pub macro_attr: Rgba,
    pub operator: Rgba,
    pub punctuation: Rgba,
}

#[cfg(test)]
impl SyntaxPalette {
    pub fn all_colors(&self) -> [(&'static str, Rgba); 9] {
        [
            ("syntax.comment", self.comment),
            ("syntax.keyword", self.keyword),
            ("syntax.string", self.string),
            ("syntax.number", self.number),
            ("syntax.type_name", self.type_name),
            ("syntax.function", self.function),
            ("syntax.macro_attr", self.macro_attr),
            ("syntax.operator", self.operator),
            ("syntax.punctuation", self.punctuation),
        ]
    }
}

/// App-owned spacing scale snapshot (since `ComponentTheme::apply_semantic_tokens`
/// does not persist custom spacing scales).
#[derive(Debug, Clone, Copy)]
pub struct ScratchpadSpacing {
    pub tokens: SpacingTokens,
    pub editor_pad_x: f32,
    pub app_bar_pad_x: f32,
    pub footer_pad_x: f32,
}

impl Default for ScratchpadSpacing {
    fn default() -> Self {
        Self {
            tokens: SpacingTokens::default(),
            editor_pad_x: 20.0,
            app_bar_pad_x: scratchpad_platform::APP_BAR_PAD_X_LOGICAL,
            footer_pad_x: scratchpad_platform::APP_BAR_PAD_X_LOGICAL,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub id: ThemeId,
    pub bg: Rgba,
    pub surface_elevated: Rgba,
    pub rail_bg: Rgba,
    pub border_idle: Rgba,
    pub border_control: Rgba,
    pub border_focused: Rgba,
    pub text_primary: Rgba,
    pub text_muted: Rgba,
    pub text_checked: Rgba,
    pub text_placeholder: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub error_text: Rgba,
    pub selection_bg: Rgba,
    pub code_bg: Rgba,
    pub highlight_bg: Rgba,
    pub highlight_text: Rgba,
    pub find_match_bg: Rgba,
    pub find_match_text: Rgba,
    pub find_active_bg: Rgba,
    pub find_active_text: Rgba,
    pub link_color: Rgba,
    pub quote_bar: Rgba,
    pub hr_color: Rgba,
    pub dot_empty: Rgba,
    pub dot_filled: Rgba,
    pub caret: Rgba,
    pub syntax: SyntaxPalette,
}

impl Theme {
    pub fn is_dark(&self) -> bool {
        // Use WCAG linearized relative luminance (threshold matches standard sRGB midpoint).
        crate::theme_color::relative_luminance(self.bg) < 0.179
    }

    /// Computes contrast-verified `(warning, success, button_warning_bg, button_warning_fg)`
    /// meeting WCAG AA (>= 4.5:1; >= 7.0:1 for High Contrast) across all 28 themes.
    pub fn sync_ui_semantic_colors(&self, is_hc: bool) -> (Rgba, Rgba, Rgba, Rgba) {
        let dark = self.is_dark();
        let min_ratio = if is_hc || self.id.is_high_contrast() {
            7.0
        } else {
            4.5
        };
        let mut log = Vec::new();
        let bgs = [self.bg, self.surface_elevated];
        let warning_seed = self.find_active_bg;
        let warning_fg = crate::theme_color::ensure_contrast_against(
            warning_seed,
            &bgs,
            min_ratio,
            dark,
            "warning",
            &mut log,
        );
        let success_seed = if dark {
            Rgba {
                r: 0.29,
                g: 0.87,
                b: 0.50,
                a: 1.0,
            }
        } else {
            Rgba {
                r: 0.08,
                g: 0.50,
                b: 0.24,
                a: 1.0,
            }
        };
        let success_fg = crate::theme_color::ensure_contrast_against(
            success_seed,
            &bgs,
            min_ratio,
            dark,
            "success",
            &mut log,
        );
        let btn_warn_bg = warning_fg;
        let btn_warn_fg = crate::theme_color::ensure_contrast_against(
            self.bg,
            &[btn_warn_bg],
            min_ratio,
            !dark,
            "button_warning_foreground",
            &mut log,
        );
        (warning_fg, success_fg, btn_warn_bg, btn_warn_fg)
    }

    /// Synchronizes Scratchpad's active semantic palette into `gpui_kit::component::Theme`
    /// so all component primitives (`Button`, `Switch`, `Select`, `Input`, `TabBar`, `Settings`,
    /// `Alert`, `Kbd`, `Tooltip`, `Scrollbar`, `Dialog`) render cohesively in all 28 themes
    /// and Windows High Contrast.
    pub fn sync_component_theme(&self, is_hc: bool, reduced_motion: bool, cx: &mut App) {
        let bg = as_hsla(self.bg);
        let fg = as_hsla(self.text_primary);
        let surface = as_hsla(self.surface_elevated);
        let rail = as_hsla(self.rail_bg);
        let muted = as_hsla(self.code_bg);
        let muted_fg = as_hsla(self.text_muted);
        let accent = as_hsla(self.accent);
        let accent_fg = as_hsla(self.accent_text);
        let danger = as_hsla(self.error_text);
        let border = as_hsla(if is_hc {
            self.border_control
        } else {
            self.border_idle
        });
        let input = as_hsla(self.border_control);
        let ring = as_hsla(self.border_focused);
        let selection = as_hsla(self.selection_bg);
        let link = as_hsla(self.link_color);
        let caret = as_hsla(self.caret);
        let (warn_rgba, succ_rgba, btn_warn_bg_rgba, btn_warn_fg_rgba) =
            self.sync_ui_semantic_colors(is_hc);
        let warning = as_hsla(warn_rgba);
        let success = as_hsla(succ_rgba);
        let btn_warn_bg = as_hsla(btn_warn_bg_rgba);
        let btn_warn_fg = as_hsla(btn_warn_fg_rgba);
        let mode = if self.is_dark() {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let motion_dur = if reduced_motion {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(120)
        };
        let motion_normal = if reduced_motion {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(180)
        };
        let motion_slow = if reduced_motion {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(280)
        };

        // Flip mode in its own update first: gpui-component reloads its default dark/light
        // ThemeConfig whenever `mode` changes inside `Theme::update`, which would otherwise
        // overwrite every custom color written in the same closure.
        if ComponentTheme::global(cx).mode != mode {
            ComponentTheme::update(cx, |t| {
                t.mode = mode;
            });
        }

        ComponentTheme::update(cx, |t| {
            t.colors.background = bg;
            t.colors.foreground = fg;
            t.colors.popover = surface;
            t.colors.popover_foreground = fg;
            t.colors.primary = accent;
            t.colors.primary_foreground = accent_fg;
            t.colors.primary_hover = accent;
            t.colors.primary_active = accent;
            t.colors.secondary = surface;
            t.colors.secondary_foreground = fg;
            t.colors.secondary_hover = muted;
            t.colors.secondary_active = muted;
            t.colors.muted = muted;
            t.colors.muted_foreground = muted_fg;
            t.colors.accent = surface;
            t.colors.accent_foreground = fg;
            t.colors.danger = danger;
            t.colors.danger_foreground = bg;
            t.colors.danger_hover = danger;
            t.colors.danger_active = danger;
            t.colors.info = link;
            t.colors.info_foreground = bg;
            t.colors.warning = warning;
            t.colors.warning_foreground = btn_warn_fg;
            t.colors.success = success;
            t.colors.success_foreground = bg;
            t.colors.border = border;
            t.colors.input = input;
            t.colors.ring = ring;
            t.colors.selection = selection;
            t.colors.link = link;
            t.colors.link_hover = link;
            t.colors.link_active = link;
            t.colors.caret = caret;
            t.colors.sidebar = rail;
            t.colors.sidebar_foreground = fg;
            t.colors.sidebar_border = border;
            t.colors.sidebar_accent = surface;
            t.colors.sidebar_accent_foreground = fg;
            t.colors.sidebar_primary = accent;
            t.colors.sidebar_primary_foreground = accent_fg;
            t.colors.group_box = surface;
            t.colors.group_box_foreground = fg;
            t.colors.switch = input;
            t.colors.switch_thumb = bg;
            t.colors.tab = bg;
            t.colors.tab_bar = bg;
            t.colors.tab_bar_segmented = surface;
            t.colors.tab_active = surface;
            t.colors.tab_active_foreground = fg;
            t.colors.tab_foreground = muted_fg;
            t.colors.list = surface;
            t.colors.list_active = accent;
            t.colors.list_active_border = ring;
            t.colors.list_hover = muted;
            t.colors.button = surface;
            t.colors.button_foreground = fg;
            t.colors.button_hover = muted;
            t.colors.button_active = muted;
            t.colors.button_primary = accent;
            t.colors.button_primary_foreground = accent_fg;
            t.colors.button_primary_hover = accent;
            t.colors.button_primary_active = accent;
            t.colors.button_warning = btn_warn_bg;
            t.colors.button_warning_foreground = btn_warn_fg;
            t.colors.button_warning_hover = btn_warn_bg;
            t.colors.button_warning_active = btn_warn_bg;
            t.colors.scrollbar = bg;
            t.colors.scrollbar_thumb = muted_fg;
            t.colors.scrollbar_thumb_hover = fg;
            t.colors.title_bar = bg;
            t.colors.title_bar_border = border;
            t.colors.status_bar = bg;
            t.colors.status_bar_border = border;
            t.colors.window_border = if is_hc { ring } else { border };
            t.radius = px(6.0);
            t.radius_lg = px(8.0);
            t.shadow = !is_hc;
            t.focus_ring = true;
            t.motion.duration_fast = motion_dur;
            t.motion.duration_normal = motion_normal;
            t.motion.duration_slow = motion_slow;
        });
    }

    pub fn from_id(id: &ThemeId) -> Self {
        if let Some(entry) = theme_catalog::find_entry(id) {
            return entry.theme.clone();
        }
        Self::dark()
    }

    /// Resolves effective theme while keeping OS High Contrast override non-destructive.
    pub fn effective(preferred: &ThemeId, os_high_contrast: bool) -> Self {
        if os_high_contrast {
            Self::high_contrast()
        } else {
            Self::from_id(preferred)
        }
    }

    /// Calm charcoal dark theme targeting WCAG AAA (>= 12:1 body contrast).
    pub fn dark() -> Self {
        Self {
            id: ThemeId::dark(),
            bg: rgb(0x18181b),
            surface_elevated: rgb(0x232329),
            rail_bg: rgb(0x141417),
            border_idle: rgba(0xffffff1f),
            border_control: rgb(0x717182),
            border_focused: rgb(0x7c9eff),
            text_primary: rgb(0xf4f4f6),
            text_muted: rgb(0xa1a1ad),
            text_checked: rgb(0x9696a4),
            text_placeholder: rgb(0x888896),
            accent: rgb(0x7c9eff),
            accent_text: rgb(0x11131a),
            error_text: rgb(0xfca5a5),
            selection_bg: rgba(0x7c9eff48),
            code_bg: rgb(0x272730),
            highlight_bg: rgb(0x4f4112),
            highlight_text: rgb(0xfef9c3),
            find_match_bg: rgb(0x5c4a14),
            find_match_text: rgb(0xfef3c7),
            find_active_bg: rgb(0xfacc15),
            find_active_text: rgb(0x11131a),
            link_color: rgb(0x8cb4ff),
            quote_bar: rgb(0x69697a),
            hr_color: rgb(0x2e2e38),
            dot_empty: rgb(0x6a6a7a),
            dot_filled: rgb(0x9a9aaa),
            caret: rgb(0x8cb4ff),
            syntax: SyntaxPalette {
                comment: rgb(0xa1a1b4),
                keyword: rgb(0xc4a7ff),
                string: rgb(0x86e1a8),
                number: rgb(0xfbbf72),
                type_name: rgb(0x67e8f9),
                function: rgb(0x8cb4ff),
                macro_attr: rgb(0xffa4a4),
                operator: rgb(0xd4d4e0),
                punctuation: rgb(0xb8b8c8),
            },
        }
    }

    /// Crisp daylight neutral theme (>= 12:1 body, >= 4.5:1 muted chrome).
    pub fn light() -> Self {
        Self {
            id: ThemeId::light(),
            bg: rgb(0xfafafa),
            surface_elevated: rgb(0xededf2),
            rail_bg: rgb(0xf2f2f5),
            border_idle: rgba(0x11111424),
            border_control: rgb(0x7c7c8c),
            border_focused: rgb(0x1d4ed8),
            text_primary: rgb(0x111114),
            text_muted: rgb(0x52525e),
            text_checked: rgb(0x61616e),
            text_placeholder: rgb(0x646472),
            accent: rgb(0x2563eb),
            accent_text: rgb(0xffffff),
            error_text: rgb(0xb91c1c),
            selection_bg: rgba(0x2563eb33),
            code_bg: rgb(0xe8e8ee),
            highlight_bg: rgb(0xfef3a8),
            highlight_text: rgb(0x111114),
            find_match_bg: rgb(0xfef08a),
            find_match_text: rgb(0x111114),
            find_active_bg: rgb(0xf59e0b),
            find_active_text: rgb(0x111114),
            link_color: rgb(0x1d4ed8),
            quote_bar: rgb(0x7e7e8f),
            hr_color: rgb(0xdcdce4),
            dot_empty: rgb(0x7a7a8a),
            dot_filled: rgb(0x52525e),
            caret: rgb(0x1d4ed8),
            syntax: SyntaxPalette {
                comment: rgb(0x52525e),
                keyword: rgb(0x6d28d9),
                string: rgb(0x166534),
                number: rgb(0x9a3412),
                type_name: rgb(0x0b5f58),
                function: rgb(0x1d4ed8),
                macro_attr: rgb(0xb91c1c),
                operator: rgb(0x334155),
                punctuation: rgb(0x4b5563),
            },
        }
    }

    /// Warm archival paper theme (>= 12:1 body, >= 4.5:1 muted chrome).
    pub fn paper() -> Self {
        Self {
            id: ThemeId::paper(),
            bg: rgb(0xf6f1e7),
            surface_elevated: rgb(0xece5d7),
            rail_bg: rgb(0xefe9dc),
            border_idle: rgba(0x2c241b29),
            border_control: rgb(0x7c7060),
            border_focused: rgb(0x1d4ed8),
            text_primary: rgb(0x1f1b16),
            text_muted: rgb(0x5a5043),
            text_checked: rgb(0x645849),
            text_placeholder: rgb(0x685c4e),
            accent: rgb(0x2f54eb),
            accent_text: rgb(0xffffff),
            error_text: rgb(0x991b1b),
            selection_bg: rgba(0x2f54eb30),
            code_bg: rgb(0xe5ddd0),
            highlight_bg: rgb(0xf8e8a0),
            highlight_text: rgb(0x1f1b16),
            find_match_bg: rgb(0xfde68a),
            find_match_text: rgb(0x1f1b16),
            find_active_bg: rgb(0xf59e0b),
            find_active_text: rgb(0x1f1b16),
            link_color: rgb(0x1d4ed8),
            quote_bar: rgb(0x827565),
            hr_color: rgb(0xd8cfbe),
            dot_empty: rgb(0x7e7162),
            dot_filled: rgb(0x5a5043),
            caret: rgb(0x1d4ed8),
            syntax: SyntaxPalette {
                comment: rgb(0x584f43),
                keyword: rgb(0x6b21a8),
                string: rgb(0x1e5c31),
                number: rgb(0x92400e),
                type_name: rgb(0x0f5f66),
                function: rgb(0x1e40af),
                macro_attr: rgb(0x991b1b),
                operator: rgb(0x3f382f),
                punctuation: rgb(0x52493d),
            },
        }
    }

    /// Windows High Contrast / Forced Colors fallback (>= 15:1 contrast, solid 2px borders).
    pub fn high_contrast() -> Self {
        Self {
            id: ThemeId::high_contrast(),
            bg: rgb(0x000000),
            surface_elevated: rgb(0x000000),
            rail_bg: rgb(0x000000),
            border_idle: rgb(0xffffff),
            border_control: rgb(0xffffff),
            border_focused: rgb(0xffff00),
            text_primary: rgb(0xffffff),
            text_muted: rgb(0xd4d4d4),
            text_checked: rgb(0xb8b8b8),
            text_placeholder: rgb(0xc0c0c0),
            accent: rgb(0xffff00),
            accent_text: rgb(0x000000),
            error_text: rgb(0xff8080),
            selection_bg: rgba(0x1aebff66),
            code_bg: rgb(0x1c1c1c),
            highlight_bg: rgb(0xffff80),
            highlight_text: rgb(0x000000),
            find_match_bg: rgb(0x1aebff),
            find_match_text: rgb(0x000000),
            find_active_bg: rgb(0xffff00),
            find_active_text: rgb(0x000000),
            link_color: rgb(0x1aebff),
            quote_bar: rgb(0xffffff),
            hr_color: rgb(0xffffff),
            dot_empty: rgb(0x9a9a9a),
            dot_filled: rgb(0xffffff),
            caret: rgb(0xffff00),
            syntax: SyntaxPalette {
                comment: rgb(0xc4c4c4),
                keyword: rgb(0xe9a3ff),
                string: rgb(0x80ff80),
                number: rgb(0xffff66),
                type_name: rgb(0x66ffff),
                function: rgb(0x99ccff),
                macro_attr: rgb(0xff9999),
                operator: rgb(0xffffff),
                punctuation: rgb(0xdcdcdc),
            },
        }
    }

    #[cfg(test)]
    pub fn all_colors(&self) -> [(&'static str, Rgba); 27] {
        [
            ("bg", self.bg),
            ("surface_elevated", self.surface_elevated),
            ("rail_bg", self.rail_bg),
            ("border_idle", self.border_idle),
            ("border_control", self.border_control),
            ("border_focused", self.border_focused),
            ("text_primary", self.text_primary),
            ("text_muted", self.text_muted),
            ("text_checked", self.text_checked),
            ("text_placeholder", self.text_placeholder),
            ("accent", self.accent),
            ("accent_text", self.accent_text),
            ("error_text", self.error_text),
            ("selection_bg", self.selection_bg),
            ("code_bg", self.code_bg),
            ("highlight_bg", self.highlight_bg),
            ("highlight_text", self.highlight_text),
            ("find_match_bg", self.find_match_bg),
            ("find_match_text", self.find_match_text),
            ("find_active_bg", self.find_active_bg),
            ("find_active_text", self.find_active_text),
            ("link_color", self.link_color),
            ("quote_bar", self.quote_bar),
            ("hr_color", self.hr_color),
            ("dot_empty", self.dot_empty),
            ("dot_filled", self.dot_filled),
            ("caret", self.caret),
        ]
    }

    #[cfg(test)]
    pub fn body_contrast(&self) -> f32 {
        contrast_ratio(self.text_primary, self.bg)
    }

    #[cfg(test)]
    pub fn muted_contrast(&self) -> f32 {
        contrast_ratio(self.text_muted, self.bg)
    }

    #[cfg(test)]
    pub fn surface_muted_contrast(&self) -> f32 {
        contrast_ratio(self.text_muted, self.surface_elevated)
    }

    #[cfg(test)]
    pub fn link_contrast(&self) -> f32 {
        contrast_ratio(self.link_color, self.bg)
    }
}

pub fn as_hsla(c: Rgba) -> Hsla {
    c.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_catalog::{
        derive_theme, load_custom_themes_from_dir, parse_ghostty, parse_vscode_json,
    };
    use crate::theme_color::{
        apca_lc, composite_over, delta_e_oklab, simulate_deuteranopia, simulate_protanopia,
    };
    use proptest::prelude::*;

    fn assert_valid_rgba(name: &str, token: &str, c: Rgba) {
        assert!(
            c.r.is_finite()
                && c.g.is_finite()
                && c.b.is_finite()
                && c.a.is_finite()
                && (0.0..=1.0).contains(&c.r)
                && (0.0..=1.0).contains(&c.g)
                && (0.0..=1.0).contains(&c.b)
                && (0.0..=1.0).contains(&c.a),
            "{name}.{token} invalid rgba: {c:?}"
        );
    }

    #[test]
    fn all_themes_meet_wcag_contrast_invariants() {
        let entries = theme_catalog::bundled_catalog();
        assert!(
            entries.len() >= 20,
            "expected >= 20 bundled themes, got {}",
            entries.len()
        );
        for entry in &entries {
            let name = entry.id.as_str();
            let t = &entry.theme;
            for (tok, c) in t.all_colors() {
                assert_valid_rgba(name, tok, c);
            }
            assert!(
                t.body_contrast() >= 12.0,
                "{name} body < 12.0: {:.2}",
                t.body_contrast()
            );
            assert!(
                t.muted_contrast() >= 4.5,
                "{name} muted < 4.5: {:.2}",
                t.muted_contrast()
            );
            assert!(
                t.surface_muted_contrast() >= 4.5,
                "{name} surface muted < 4.5: {:.2}",
                t.surface_muted_contrast()
            );
            assert!(
                t.link_contrast() >= 4.5,
                "{name} link < 4.5: {:.2}",
                t.link_contrast()
            );
            assert!(
                contrast_ratio(t.text_placeholder, t.bg) >= 4.5,
                "{name} placeholder < 4.5: {:.2}",
                contrast_ratio(t.text_placeholder, t.bg)
            );
            assert!(
                contrast_ratio(t.text_checked, t.bg) >= 4.5,
                "{name} checked/bg < 4.5: {:.2}",
                contrast_ratio(t.text_checked, t.bg)
            );
            assert!(
                contrast_ratio(t.text_checked, t.code_bg) >= 4.5,
                "{name} checked/code_bg < 4.5: {:.2}",
                contrast_ratio(t.text_checked, t.code_bg)
            );
            assert!(
                contrast_ratio(t.accent_text, t.accent) >= 4.5,
                "{name} accent_text/accent < 4.5: {:.2}",
                contrast_ratio(t.accent_text, t.accent)
            );
            assert!(
                contrast_ratio(t.error_text, t.surface_elevated) >= 4.5,
                "{name} error_text/surface < 4.5: {:.2}",
                contrast_ratio(t.error_text, t.surface_elevated)
            );
            assert!(
                contrast_ratio(t.find_match_text, t.find_match_bg) >= 4.5,
                "{name} find_match < 4.5: {:.2}",
                contrast_ratio(t.find_match_text, t.find_match_bg)
            );
            assert!(
                contrast_ratio(t.find_active_text, t.find_active_bg) >= 4.5,
                "{name} find_active < 4.5: {:.2}",
                contrast_ratio(t.find_active_text, t.find_active_bg)
            );
            assert!(
                contrast_ratio(t.highlight_text, t.highlight_bg) >= 4.5,
                "{name} highlight_text/highlight_bg < 4.5: {:.2}",
                contrast_ratio(t.highlight_text, t.highlight_bg)
            );
            let comp_sel_hl = composite_over(t.selection_bg, t.highlight_bg);
            assert!(
                contrast_ratio(t.highlight_text, comp_sel_hl) >= 4.5,
                "{name} highlight_text vs selection_bg@highlight_bg < 4.5: {:.2}",
                contrast_ratio(t.highlight_text, comp_sel_hl)
            );
            assert!(
                contrast_ratio(t.border_focused, t.bg) >= 3.0,
                "{name} border_focused < 3.0: {:.2}",
                contrast_ratio(t.border_focused, t.bg)
            );
            assert!(
                contrast_ratio(t.border_control, t.surface_elevated) >= 3.0,
                "{name} border_control < 3.0: {:.2}",
                contrast_ratio(t.border_control, t.surface_elevated)
            );
            assert!(
                contrast_ratio(t.dot_empty, t.bg) >= 3.0,
                "{name} dot_empty < 3.0: {:.2}",
                contrast_ratio(t.dot_empty, t.bg)
            );
            assert!(
                contrast_ratio(t.quote_bar, t.bg) >= 3.0,
                "{name} quote_bar < 3.0: {:.2}",
                contrast_ratio(t.quote_bar, t.bg)
            );
            for (sname, surface) in [
                ("bg", t.bg),
                ("surface_elevated", t.surface_elevated),
                ("code_bg", t.code_bg),
            ] {
                let comp_sel = composite_over(t.selection_bg, surface);
                assert!(
                    contrast_ratio(t.text_primary, comp_sel) >= 4.5,
                    "{name} composited selection_bg/{sname} < 4.5: {:.2}",
                    contrast_ratio(t.text_primary, comp_sel)
                );
                let comp_border = composite_over(t.border_idle, surface);
                assert_valid_rgba(name, "border_idle_composited", comp_border);
            }
        }
        assert!(
            Theme::high_contrast().body_contrast() >= 15.0,
            "high contrast must be >= 15:1"
        );
        // Hierarchy & CVD regressions caught by audit.
        for id in ["one_light", "solarized_light"] {
            let e = entries.iter().find(|e| e.id.as_str() == id).unwrap();
            assert!(
                e.theme.muted_contrast() < e.theme.body_contrast(),
                "{id} muted ({:.2}) must stay softer than body ({:.2})",
                e.theme.muted_contrast(),
                e.theme.body_contrast()
            );
        }
        let monokai = entries.iter().find(|e| e.id.as_str() == "monokai").unwrap();
        assert!(
            delta_e_oklab(
                simulate_deuteranopia(monokai.theme.error_text),
                simulate_deuteranopia(monokai.theme.link_color)
            ) >= 0.08,
            "monokai error/link too close under deuteranopia"
        );
        let sol_dark = entries
            .iter()
            .find(|e| e.id.as_str() == "solarized_dark")
            .unwrap();
        assert!(
            crate::theme_color::rgb_to_oklch(sol_dark.theme.find_active_bg).c >= 0.05,
            "solarized_dark find_active_bg must stay chromatic"
        );
    }

    #[test]
    fn syntax_palette_meets_contrast_apca_and_cvd_invariants_across_all_28_themes() {
        let entries = theme_catalog::bundled_catalog();
        assert_eq!(
            entries.len(),
            28,
            "expected 4 built-ins + 24 Ghostty themes"
        );
        let mut failures = Vec::new();
        for entry in &entries {
            let name = entry.id.as_str();
            let t = &entry.theme;
            let is_hc = entry.id == ThemeId::high_contrast();
            let min_cr = if is_hc { 7.0 } else { 4.5 };
            let comp_sel_code = composite_over(t.selection_bg, t.code_bg);

            for (tok, c) in t.syntax.all_colors() {
                assert_valid_rgba(name, tok, c);
                let cr = contrast_ratio(c, t.code_bg);
                if cr < min_cr {
                    failures.push(format!("{name}.{tok} vs code_bg < {min_cr:.1}: {cr:.2}"));
                }
                let lc = apca_lc(c, t.code_bg).abs();
                if lc < 45.0 {
                    failures.push(format!("{name}.{tok} APCA |Lc| vs code_bg < 45: {lc:.1}"));
                }
            }

            // Selection legibility over code_bg for body text stays >= 4.5:1.
            let sel_cr = contrast_ratio(t.text_primary, comp_sel_code);
            if sel_cr < 4.5 {
                failures.push(format!(
                    "{name} text_primary vs selection_bg@code_bg < 4.5: {sel_cr:.2}"
                ));
            }

            // Section 5 surfaces: Table header & Callout text on surface_elevated, Math/HTML on code_bg.
            let elev_body = contrast_ratio(t.text_primary, t.surface_elevated);
            let elev_body_lc = apca_lc(t.text_primary, t.surface_elevated).abs();
            if elev_body < min_cr || elev_body_lc < 45.0 {
                failures.push(format!(
                    "{name} text_primary vs surface_elevated: cr={elev_body:.2} (min {min_cr}), Lc={elev_body_lc:.1}"
                ));
            }
            let code_body = contrast_ratio(t.text_primary, t.code_bg);
            let code_body_lc = apca_lc(t.text_primary, t.code_bg).abs();
            if code_body < min_cr || code_body_lc < 45.0 {
                failures.push(format!(
                    "{name} text_primary vs code_bg: cr={code_body:.2} (min {min_cr}), Lc={code_body_lc:.1}"
                ));
            }
            for (sname, surf) in [
                ("surface_elevated", t.surface_elevated),
                ("code_bg", t.code_bg),
            ] {
                let muted_cr = contrast_ratio(t.text_muted, surf);
                let muted_min = if is_hc { 7.0 } else { 4.0 };
                if muted_cr < muted_min {
                    failures.push(format!(
                        "{name} text_muted vs {sname} < {muted_min}: {muted_cr:.2}"
                    ));
                }
            }
            let min_bar_cr = if is_hc { 7.0 } else { 4.0 };
            for (cname, ccol) in [
                ("callout.note", t.link_color),
                ("callout.tip", t.accent),
                ("callout.important", t.syntax.keyword),
                ("callout.warning", t.syntax.number),
                ("callout.caution", t.error_text),
            ] {
                let c_cr = contrast_ratio(ccol, t.surface_elevated);
                if c_cr < min_bar_cr {
                    failures.push(format!(
                        "{name} {cname} vs surface_elevated < {min_bar_cr}: {c_cr:.2}"
                    ));
                }
            }

            // Adjacent token distinguishability under deuteranopia & protanopia.
            for (pair_name, a, b, min_d) in [
                ("keyword/string", t.syntax.keyword, t.syntax.string, 0.05),
                ("string/number", t.syntax.string, t.syntax.number, 0.05),
                (
                    "comment/text_primary",
                    t.syntax.comment,
                    t.text_primary,
                    0.08,
                ),
            ] {
                let d_deut = delta_e_oklab(simulate_deuteranopia(a), simulate_deuteranopia(b));
                let d_prot = delta_e_oklab(simulate_protanopia(a), simulate_protanopia(b));
                if d_deut < min_d || d_prot < min_d {
                    failures.push(format!(
                        "{name} {pair_name} CVD too close: deut={d_deut:.3} prot={d_prot:.3} (min {min_d:.3})"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "syntax palette violations ({}):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn os_high_contrast_override_does_not_mutate_preference() {
        let pref = ThemeId::paper();
        let eff = Theme::effective(&pref, true);
        assert_eq!(eff.id, ThemeId::high_contrast());
        assert_eq!(pref, ThemeId::paper());
        assert_eq!(Theme::effective(&pref, false).id, ThemeId::paper());
    }

    #[test]
    fn unknown_and_missing_custom_themes_fall_back_to_dark() {
        let unknown = ThemeId::from_raw("neon_vaporwave");
        assert_eq!(Theme::from_id(&unknown).id, ThemeId::dark());
        let missing_custom = ThemeId::custom("does-not-exist").unwrap();
        assert_eq!(Theme::from_id(&missing_custom).id, ThemeId::dark());
    }

    #[test]
    fn vscode_jsonc_parser_handles_comments_trailing_commas_and_overrides() {
        let raw = r##"
        {
            "name": "Sample JSONC",
            /* block comment */
            "colors": {
                "editor.background": "#1e1e2e", // line comment
                "editor.foreground": "#cdd6f4",
                "editor.selectionBackground": "#585b7088",
                "editorError.foreground": "#f38ba8",
                "textLink.foreground": "#89b4fa",
                "terminal.ansiYellow": "#f9e2af",
            },
        }
        "##;
        let parsed = parse_vscode_json(raw).expect("valid jsonc");
        assert_eq!(parsed.display_name.as_deref(), Some("Sample JSONC"));
        let derived = derive_theme(ThemeId::from_raw("sample_jsonc"), &parsed);
        assert!(derived.theme.body_contrast() >= 12.0);
        for surf in [
            derived.theme.bg,
            derived.theme.surface_elevated,
            derived.theme.code_bg,
        ] {
            let sel = composite_over(derived.theme.selection_bg, surf);
            assert!(contrast_ratio(derived.theme.text_primary, sel) >= 4.5);
        }
    }

    #[test]
    fn custom_theme_loader_skips_corrupt_and_loads_valid_ghostty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("My Custom.ghostty"),
            "background = #1a1b26\nforeground = #c0caf5\npalette = 1=#f7768e\npalette = 4=#7aa2f7\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("broken.ghostty"), "not a theme at all\n").unwrap();
        std::fs::write(dir.path().join("CON.ghostty"), "background = #000000\n").unwrap();
        let loaded = load_custom_themes_from_dir(dir.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id.as_str(), "custom:my_custom");
        assert!(loaded[0].theme.body_contrast() >= 12.0);
    }

    #[test]
    fn reload_custom_themes_picks_up_vault_themes_dynamically() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Vault Ocean.ghostty"),
            "background = #0f172a\nforeground = #e2e8f0\n",
        )
        .unwrap();
        theme_catalog::reload_custom_themes(dir.path());
        let id = ThemeId::custom("vault_ocean").unwrap();
        assert!(theme_catalog::is_known_theme_id(id.as_str()));
        assert_eq!(Theme::from_id(&id).id, id);

        // Reloading against an empty directory drops the previous vault's custom theme cleanly.
        let empty = tempfile::tempdir().unwrap();
        theme_catalog::reload_custom_themes(empty.path());
        assert!(!theme_catalog::is_known_theme_id(id.as_str()));
    }

    #[test]
    fn catalog_audit_report() {
        for entry in theme_catalog::bundled_catalog() {
            let t = &entry.theme;
            let sel_bg = composite_over(t.selection_bg, t.bg);
            let sel_elev = composite_over(t.selection_bg, t.surface_elevated);
            let sel_code = composite_over(t.selection_bg, t.code_bg);
            let min_sel = [sel_bg, sel_elev, sel_code]
                .into_iter()
                .map(|s| contrast_ratio(t.text_primary, s))
                .fold(f32::INFINITY, f32::min);
            let lc = apca_lc(t.text_primary, t.bg);
            let d_err_link = delta_e_oklab(
                simulate_deuteranopia(t.error_text),
                simulate_deuteranopia(t.link_color),
            );
            let p_err_link = delta_e_oklab(
                simulate_protanopia(t.error_text),
                simulate_protanopia(t.link_color),
            );
            let d_match_active = delta_e_oklab(
                simulate_deuteranopia(t.find_match_bg),
                simulate_deuteranopia(t.find_active_bg),
            );
            let p_match_active = delta_e_oklab(
                simulate_protanopia(t.find_match_bg),
                simulate_protanopia(t.find_active_bg),
            );
            println!(
                "AUDIT | {:22} | body={:5.2} | muted={:4.2} | sel_min={:4.2} | Lc={:6.1} | dE_d(err,lnk)={:.3} | dE_p(err,lnk)={:.3} | dE_d(m,a)={:.3} | dE_p(m,a)={:.3} | adj={}",
                entry.id.as_str(),
                t.body_contrast(),
                t.muted_contrast(),
                min_sel,
                lc,
                d_err_link,
                p_err_link,
                d_match_active,
                p_match_active,
                entry.adjustments.len()
            );
            for adj in &entry.adjustments {
                println!(
                    "  ADJ | {:18} | {} -> {} | {:5.2} -> {:5.2} (tgt {:4.1}) | dL={:+.3} | dE_OK={:.3}",
                    adj.token,
                    adj.raw_hex,
                    adj.final_hex,
                    adj.raw_contrast,
                    adj.final_contrast,
                    adj.target,
                    adj.delta_l,
                    adj.delta_e_ok
                );
            }
        }
    }

    proptest! {
        #[test]
        fn fuzz_ghostty_parser_and_derivation(raw in ".*") {
            if let Some(parsed) = parse_ghostty(&raw) {
                let derived = derive_theme(ThemeId::from_raw("fuzz_theme"), &parsed);
                for (tok, c) in derived.theme.all_colors() {
                    prop_assert!(
                        c.r.is_finite() && c.g.is_finite() && c.b.is_finite() && c.a.is_finite()
                            && (0.0..=1.0).contains(&c.r)
                            && (0.0..=1.0).contains(&c.g)
                            && (0.0..=1.0).contains(&c.b)
                            && (0.0..=1.0).contains(&c.a),
                        "invalid channel in {}: {:?}", tok, c
                    );
                }
            }
        }

        #[test]
        fn fuzz_arbitrary_hex_palettes_derive_valid_contrasts(
            bg in 0u32..=0xFFFFFF,
            fg in 0u32..=0xFFFFFF,
            sel in 0u32..=0xFFFFFF,
            cur in 0u32..=0xFFFFFF,
            a1 in 0u32..=0xFFFFFF,
            a3 in 0u32..=0xFFFFFF,
            a4 in 0u32..=0xFFFFFF,
            a8 in 0u32..=0xFFFFFF,
        ) {
            let input = format!(
                "background = #{bg:06x}\nforeground = #{fg:06x}\nselection-background = #{sel:06x}\ncursor-color = #{cur:06x}\npalette = 1=#{a1:06x}\npalette = 3=#{a3:06x}\npalette = 4=#{a4:06x}\npalette = 8=#{a8:06x}\n"
            );
            let parsed = parse_ghostty(&input).expect("valid palette");
            let derived = derive_theme(ThemeId::from_raw("fuzz_hex"), &parsed);
            let t = &derived.theme;
            for (tok, c) in t.all_colors() {
                prop_assert!(
                    c.r.is_finite() && c.g.is_finite() && c.b.is_finite() && c.a.is_finite()
                        && (0.0..=1.0).contains(&c.r)
                        && (0.0..=1.0).contains(&c.g)
                        && (0.0..=1.0).contains(&c.b)
                        && (0.0..=1.0).contains(&c.a),
                    "invalid channel in {}: {:?}", tok, c
                );
            }
            prop_assert!(t.body_contrast() >= 12.0, "body {} < 12", t.body_contrast());
            for surf in [t.bg, t.surface_elevated, t.code_bg] {
                let comp = composite_over(t.selection_bg, surf);
                prop_assert!(contrast_ratio(t.text_primary, comp) >= 4.5);
            }
            prop_assert!(
                contrast_ratio(t.highlight_text, t.highlight_bg) >= 4.5,
                "highlight_text/highlight_bg {} < 4.5",
                contrast_ratio(t.highlight_text, t.highlight_bg)
            );
            let comp_sel_hl = composite_over(t.selection_bg, t.highlight_bg);
            prop_assert!(
                contrast_ratio(t.highlight_text, comp_sel_hl) >= 4.5,
                "highlight_text vs selection_bg@highlight_bg {} < 4.5",
                contrast_ratio(t.highlight_text, comp_sel_hl)
            );
        }
    }

    #[test]
    fn sync_ui_semantic_tokens_meet_wcag_contrast_across_all_28_themes() {
        for entry in crate::theme_catalog::bundled_catalog() {
            let t = &entry.theme;
            let is_hc = t.id.is_high_contrast();
            let min = if is_hc { 7.0 } else { 4.5 };
            let (warning, success, btn_bg, btn_fg) = t.sync_ui_semantic_colors(is_hc);
            for surf in [t.bg, t.surface_elevated] {
                assert!(
                    contrast_ratio(warning, surf) >= min,
                    "theme {} warning contrast {:.2} < {min}",
                    t.id.as_str(),
                    contrast_ratio(warning, surf)
                );
                assert!(
                    contrast_ratio(success, surf) >= min,
                    "theme {} success contrast {:.2} < {min}",
                    t.id.as_str(),
                    contrast_ratio(success, surf)
                );
            }
            assert!(
                contrast_ratio(btn_fg, btn_bg) >= min,
                "theme {} button_warning contrast {:.2} < {min}",
                t.id.as_str(),
                contrast_ratio(btn_fg, btn_bg)
            );
        }
    }
}
