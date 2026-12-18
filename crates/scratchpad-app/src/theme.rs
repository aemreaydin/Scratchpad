use gpui::{Hsla, Rgba, rgb, rgba};
use scratchpad_storage::ThemeId;

#[derive(Debug, Clone, Copy)]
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
    pub find_match_bg: Rgba,
    pub find_match_text: Rgba,
    pub find_active_bg: Rgba,
    pub find_active_text: Rgba,
    pub link_color: Rgba,
    pub quote_bar: Rgba,
    pub hr_color: Rgba,
    pub dot_empty: Rgba,
    pub dot_filled: Rgba,
    pub dot_active: Rgba,
    pub caret: Rgba,
}

impl Theme {
    pub fn from_id(id: ThemeId) -> Self {
        match id.normalized() {
            ThemeId::Dark | ThemeId::Unknown => Self::dark(),
            ThemeId::Light => Self::light(),
            ThemeId::Paper => Self::paper(),
            ThemeId::HighContrast => Self::high_contrast(),
        }
    }

    /// Resolves effective theme while keeping OS High Contrast override non-destructive.
    pub fn effective(preferred: ThemeId, os_high_contrast: bool) -> Self {
        if os_high_contrast {
            Self::high_contrast()
        } else {
            Self::from_id(preferred)
        }
    }

    /// Calm charcoal dark theme targeting WCAG AAA (>= 12:1 body contrast).
    pub fn dark() -> Self {
        Self {
            id: ThemeId::Dark,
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
            find_match_bg: rgb(0x5c4a14),
            find_match_text: rgb(0xfef3c7),
            find_active_bg: rgb(0xfacc15),
            find_active_text: rgb(0x11131a),
            link_color: rgb(0x8cb4ff),
            quote_bar: rgb(0x69697a),
            hr_color: rgb(0x2e2e38),
            dot_empty: rgb(0x6a6a7a),
            dot_filled: rgb(0x9a9aaa),
            dot_active: rgb(0x7c9eff),
            caret: rgb(0x8cb4ff),
        }
    }

    /// Crisp daylight neutral theme (>= 12:1 body, >= 4.5:1 muted chrome).
    pub fn light() -> Self {
        Self {
            id: ThemeId::Light,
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
            find_match_bg: rgb(0xfef08a),
            find_match_text: rgb(0x111114),
            find_active_bg: rgb(0xf59e0b),
            find_active_text: rgb(0x111114),
            link_color: rgb(0x1d4ed8),
            quote_bar: rgb(0x7e7e8f),
            hr_color: rgb(0xdcdcE4),
            dot_empty: rgb(0x7a7a8a),
            dot_filled: rgb(0x52525e),
            dot_active: rgb(0x2563eb),
            caret: rgb(0x1d4ed8),
        }
    }

    /// Warm archival paper theme (>= 12:1 body, >= 4.5:1 muted chrome).
    pub fn paper() -> Self {
        Self {
            id: ThemeId::Paper,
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
            find_match_bg: rgb(0xfde68a),
            find_match_text: rgb(0x1f1b16),
            find_active_bg: rgb(0xf59e0b),
            find_active_text: rgb(0x1f1b16),
            link_color: rgb(0x1d4ed8),
            quote_bar: rgb(0x827565),
            hr_color: rgb(0xd8cfbe),
            dot_empty: rgb(0x7e7162),
            dot_filled: rgb(0x5a5043),
            dot_active: rgb(0x2f54eb),
            caret: rgb(0x1d4ed8),
        }
    }

    /// Windows High Contrast / Forced Colors fallback (>= 15:1 contrast, solid 2px borders).
    pub fn high_contrast() -> Self {
        Self {
            id: ThemeId::HighContrast,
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
            find_match_bg: rgb(0x1aebff),
            find_match_text: rgb(0x000000),
            find_active_bg: rgb(0xffff00),
            find_active_text: rgb(0x000000),
            link_color: rgb(0x1aebff),
            quote_bar: rgb(0xffffff),
            hr_color: rgb(0xffffff),
            dot_empty: rgb(0x9a9a9a),
            dot_filled: rgb(0xffffff),
            dot_active: rgb(0xffff00),
            caret: rgb(0xffff00),
        }
    }

    pub fn body_contrast(self) -> f32 {
        contrast_ratio(self.text_primary, self.bg)
    }

    pub fn muted_contrast(self) -> f32 {
        contrast_ratio(self.text_muted, self.bg)
    }

    #[cfg(test)]
    pub fn surface_muted_contrast(self) -> f32 {
        contrast_ratio(self.text_muted, self.surface_elevated)
    }

    #[cfg(test)]
    pub fn link_contrast(self) -> f32 {
        contrast_ratio(self.link_color, self.bg)
    }
}

pub fn as_hsla(c: Rgba) -> Hsla {
    c.into()
}

pub fn relative_luminance(c: Rgba) -> f32 {
    fn channel(v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

pub fn contrast_ratio(fg: Rgba, bg: Rgba) -> f32 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_themes_meet_wcag_contrast_invariants() {
        let presets = [
            ("dark", Theme::dark()),
            ("light", Theme::light()),
            ("paper", Theme::paper()),
            ("high_contrast", Theme::high_contrast()),
        ];
        for (name, t) in presets {
            assert!(t.body_contrast() >= 12.0, "{name} body < 12.0");
            assert!(t.muted_contrast() >= 4.5, "{name} muted < 4.5");
            assert!(t.surface_muted_contrast() >= 4.5, "{name} surface muted < 4.5");
            assert!(t.link_contrast() >= 4.5, "{name} link < 4.5");
            assert!(
                contrast_ratio(t.text_placeholder, t.bg) >= 4.5,
                "{name} placeholder < 4.5"
            );
            assert!(
                contrast_ratio(t.text_checked, t.bg) >= 4.5,
                "{name} checked/bg < 4.5"
            );
            assert!(
                contrast_ratio(t.text_checked, t.code_bg) >= 4.5,
                "{name} checked/code_bg < 4.5: {:.2}",
                contrast_ratio(t.text_checked, t.code_bg)
            );
            assert!(
                contrast_ratio(t.accent_text, t.accent) >= 4.5,
                "{name} accent_text/accent < 4.5"
            );
            assert!(
                contrast_ratio(t.error_text, t.surface_elevated) >= 4.5,
                "{name} error_text/surface < 4.5"
            );
            assert!(
                contrast_ratio(t.find_match_text, t.find_match_bg) >= 4.5,
                "{name} find_match < 4.5"
            );
            assert!(
                contrast_ratio(t.find_active_text, t.find_active_bg) >= 4.5,
                "{name} find_active < 4.5"
            );
            assert!(
                contrast_ratio(t.border_focused, t.bg) >= 3.0,
                "{name} border_focused < 3.0"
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
        }
        assert!(
            Theme::high_contrast().body_contrast() >= 15.0,
            "high contrast must be >= 15:1"
        );
    }

    #[test]
    fn os_high_contrast_override_does_not_mutate_preference() {
        let pref = ThemeId::Paper;
        let eff = Theme::effective(pref, true);
        assert_eq!(eff.id, ThemeId::HighContrast);
        assert_eq!(pref, ThemeId::Paper);
        assert_eq!(Theme::effective(pref, false).id, ThemeId::Paper);
    }
}
