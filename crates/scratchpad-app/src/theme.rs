use gpui::{Hsla, Rgba, rgb, rgba};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Rgba,
    pub surface_elevated: Rgba,
    pub border_idle: Rgba,
    pub border_focused: Rgba,
    pub text_primary: Rgba,
    pub text_muted: Rgba,
    pub text_checked: Rgba,
    pub text_placeholder: Rgba,
    pub accent: Rgba,
    pub selection_bg: Rgba,
    pub code_bg: Rgba,
    pub find_match_bg: Rgba,
    pub find_active_bg: Rgba,
    pub link_color: Rgba,
    pub quote_bar: Rgba,
    pub hr_color: Rgba,
    pub dot_empty: Rgba,
    pub dot_filled: Rgba,
    pub dot_active: Rgba,
    pub caret: Rgba,
}

impl Theme {
    /// Calm charcoal dark theme targeting WCAG AAA (>= 12:1 body contrast).
    pub fn dark() -> Self {
        Self {
            bg: rgb(0x18181b),
            surface_elevated: rgb(0x232329),
            border_idle: rgba(0xffffff16),
            border_focused: rgba(0x7c9eff78),
            text_primary: rgb(0xf4f4f6),
            text_muted: rgb(0x9a9aa6),
            text_checked: rgb(0x767684),
            text_placeholder: rgb(0x5d5d6b),
            accent: rgb(0x7c9eff),
            selection_bg: rgba(0x7c9eff48),
            code_bg: rgb(0x272730),
            find_match_bg: rgba(0xeab30840),
            find_active_bg: rgba(0xeab30890),
            link_color: rgb(0x8cb4ff),
            quote_bar: rgb(0x525263),
            hr_color: rgb(0x2e2e38),
            dot_empty: rgb(0x4b4b57),
            dot_filled: rgb(0x8c8c9c),
            dot_active: rgb(0x7c9eff),
            caret: rgb(0x8cb4ff),
        }
    }

    /// Windows High Contrast / Forced Colors fallback (>= 15:1 contrast, solid 2px borders).
    pub fn high_contrast() -> Self {
        Self {
            bg: rgb(0x000000),
            surface_elevated: rgb(0x000000),
            border_idle: rgb(0xffffff),
            border_focused: rgb(0xffff00),
            text_primary: rgb(0xffffff),
            text_muted: rgb(0xd4d4d4),
            text_checked: rgb(0xa0a0a0),
            text_placeholder: rgb(0x9a9a9a),
            accent: rgb(0xffff00),
            selection_bg: rgba(0x1aebff66),
            code_bg: rgb(0x1c1c1c),
            find_match_bg: rgba(0xffff0066),
            find_active_bg: rgba(0xffff00bb),
            link_color: rgb(0x1aebff),
            quote_bar: rgb(0xffffff),
            hr_color: rgb(0xffffff),
            dot_empty: rgb(0x9a9a9a),
            dot_filled: rgb(0xffffff),
            dot_active: rgb(0xffff00),
            caret: rgb(0xffff00),
        }
    }
}

pub fn as_hsla(c: Rgba) -> Hsla {
    c.into()
}
