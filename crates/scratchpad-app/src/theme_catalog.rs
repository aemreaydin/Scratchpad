use crate::theme::{SyntaxPalette, Theme};
use crate::theme_color::{
    Oklch, TokenAdjustment, apca_lc, composite_over, contrast_ratio, delta_e_oklab,
    ensure_contrast_against, is_dark_bg, mix_oklab, oklch_to_rgb, opaque, pick_ink_on,
    rgb_to_oklch, simulate_deuteranopia, simulate_protanopia, step_surface, to_hex_rgb, with_alpha,
};
use gpui_kit::{Rgba, rgb};
use parking_lot::RwLock;
use scratchpad_storage::{ThemeId, VAULT_META_DIR, VAULT_THEMES_DIR, is_symlink_or_junction};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const MAX_CUSTOM_THEME_BYTES: u64 = 256 * 1024;
const MAX_CUSTOM_THEMES: usize = 128;
const MAX_THEME_LABEL_CHARS: usize = 64;

fn sanitize_theme_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            !ch.is_control()
                && !matches!(
                    ch,
                    '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
        .take(MAX_THEME_LABEL_CHARS)
        .collect();
    cleaned.trim().to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeFormat {
    Ghostty,
    VsCodeJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePolarity {
    Dark,
    Light,
    HighContrast,
}

impl ThemePolarity {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::HighContrast];

    pub fn heading(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::HighContrast => "Accessibility",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BundledThemeSource {
    pub id: &'static str,
    pub label: &'static str,
    pub format: ThemeFormat,
    pub raw: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/bundled_themes.rs"));

#[derive(Debug, Clone, Default)]
pub struct PaletteSource {
    pub display_name: Option<String>,
    pub background: Option<Rgba>,
    pub foreground: Option<Rgba>,
    pub cursor_color: Option<Rgba>,
    pub selection_bg: Option<Rgba>,
    pub selection_fg: Option<Rgba>,
    pub ansi: [Option<Rgba>; 16],
    // Optional VS Code overrides when present.
    pub surface_elevated: Option<Rgba>,
    pub rail_bg: Option<Rgba>,
    pub code_bg: Option<Rgba>,
    pub text_muted: Option<Rgba>,
    pub accent: Option<Rgba>,
    pub border_focused: Option<Rgba>,
    pub error_text: Option<Rgba>,
    pub link_color: Option<Rgba>,
}

#[derive(Debug, Clone)]
pub struct DerivedTheme {
    pub theme: Theme,
    pub adjustments: Vec<TokenAdjustment>,
}

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub id: ThemeId,
    pub label: String,
    pub polarity: ThemePolarity,
    pub is_custom: bool,
    pub theme: Theme,
    #[cfg_attr(not(test), allow(dead_code))]
    pub adjustments: Vec<TokenAdjustment>,
}

pub fn parse_hex_color(raw: &str) -> Option<Rgba> {
    let s = raw.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b, a) = match s.len() {
        3 => {
            let expand = |i: usize| -> Option<u8> {
                let d = u8::from_str_radix(&s[i..i + 1], 16).ok()?;
                Some(d * 17)
            };
            (expand(0)?, expand(1)?, expand(2)?, 255)
        }
        4 => {
            let expand = |i: usize| -> Option<u8> {
                let d = u8::from_str_radix(&s[i..i + 1], 16).ok()?;
                Some(d * 17)
            };
            (expand(0)?, expand(1)?, expand(2)?, expand(3)?)
        }
        6 => (
            u8::from_str_radix(&s[0..2], 16).ok()?,
            u8::from_str_radix(&s[2..4], 16).ok()?,
            u8::from_str_radix(&s[4..6], 16).ok()?,
            255,
        ),
        8 => (
            u8::from_str_radix(&s[0..2], 16).ok()?,
            u8::from_str_radix(&s[2..4], 16).ok()?,
            u8::from_str_radix(&s[4..6], 16).ok()?,
            u8::from_str_radix(&s[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    Some(Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    })
}

/// Parses Ghostty theme files (`key = value`, `palette = N=#rrggbb`).
/// Never panics on arbitrary or malformed input; returns `None` only when neither
/// valid `background` nor `foreground` hex values are present.
pub fn parse_ghostty(input: &str) -> Option<PaletteSource> {
    let mut src = PaletteSource::default();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key == "palette" {
            let Some((slot_str, hex_str)) = val.split_once('=') else {
                continue;
            };
            if let Ok(slot) = slot_str.trim().parse::<usize>()
                && slot < 16
                && let Some(c) = parse_hex_color(hex_str)
            {
                src.ansi[slot] = Some(c);
            }
            continue;
        }
        let Some(c) = parse_hex_color(val) else {
            continue;
        };
        match key {
            "background" => src.background = Some(c),
            "foreground" => src.foreground = Some(c),
            "cursor-color" => src.cursor_color = Some(c),
            "selection-background" => src.selection_bg = Some(c),
            "selection-foreground" => src.selection_fg = Some(c),
            _ => {}
        }
    }
    if src.background.is_none() && src.foreground.is_none() {
        return None;
    }
    Some(src)
}

/// Strips JSONC `//` line comments, `/* */` block comments, and trailing commas outside strings.
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }

    // Remove trailing commas immediately before `}` or `]` outside strings.
    let mut cleaned = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    in_str = false;
    escaped = false;
    let mut idx = 0;
    while idx < chars.len() {
        let ch = chars[idx];
        if in_str {
            cleaned.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            cleaned.push(ch);
            idx += 1;
            continue;
        }
        if ch == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && (chars[look] == '}' || chars[look] == ']') {
                idx += 1;
                continue;
            }
        }
        cleaned.push(ch);
        idx += 1;
    }
    cleaned
}

/// Parses VS Code theme JSON/JSONC files, mapping `colors.*` overrides and ANSI terminal slots.
pub fn parse_vscode_json(input: &str) -> Option<PaletteSource> {
    let cleaned = strip_jsonc(input);
    let val: Value = serde_json::from_str(&cleaned).ok()?;
    let colors = val.get("colors")?.as_object()?;
    let get = |k: &str| {
        colors
            .get(k)
            .and_then(Value::as_str)
            .and_then(parse_hex_color)
    };

    let mut src = PaletteSource {
        display_name: val
            .get("name")
            .and_then(Value::as_str)
            .map(sanitize_theme_label)
            .filter(|s| !s.is_empty()),
        background: get("editor.background"),
        foreground: get("editor.foreground"),
        cursor_color: get("editorCursor.foreground"),
        selection_bg: get("editor.selectionBackground").or_else(|| get("selection.background")),
        selection_fg: None,
        ansi: [None; 16],
        surface_elevated: get("sideBar.background").or_else(|| get("editorWidget.background")),
        rail_bg: get("activityBar.background").or_else(|| get("titleBar.activeBackground")),
        code_bg: get("editor.lineHighlightBackground"),
        text_muted: get("descriptionForeground"),
        accent: get("button.background").or_else(|| get("focusBorder")),
        border_focused: get("focusBorder"),
        error_text: get("editorError.foreground"),
        link_color: get("textLink.foreground"),
    };

    const ANSI_KEYS: [&str; 16] = [
        "terminal.ansiBlack",
        "terminal.ansiRed",
        "terminal.ansiGreen",
        "terminal.ansiYellow",
        "terminal.ansiBlue",
        "terminal.ansiMagenta",
        "terminal.ansiCyan",
        "terminal.ansiWhite",
        "terminal.ansiBrightBlack",
        "terminal.ansiBrightRed",
        "terminal.ansiBrightGreen",
        "terminal.ansiBrightYellow",
        "terminal.ansiBrightBlue",
        "terminal.ansiBrightMagenta",
        "terminal.ansiBrightCyan",
        "terminal.ansiBrightWhite",
    ];
    for (slot, key) in ANSI_KEYS.iter().enumerate() {
        src.ansi[slot] = get(key);
    }

    if src.background.is_none() && src.foreground.is_none() {
        return None;
    }
    Some(src)
}

pub fn parse_theme_source(format: ThemeFormat, raw: &str) -> Option<PaletteSource> {
    match format {
        ThemeFormat::Ghostty => parse_ghostty(raw),
        ThemeFormat::VsCodeJson => parse_vscode_json(raw),
    }
}

/// Deterministically derives all 25 `Theme` fields from minimal source tokens using OKLCH
/// tonal stepping and minimal lightness shifts to guarantee every readability invariant.
pub fn derive_theme(id: ThemeId, src: &PaletteSource) -> DerivedTheme {
    let mut log = Vec::new();
    let default_bg = rgb(0x18181b);
    let default_fg = rgb(0xf4f4f6);
    let mut bg = opaque(src.background.unwrap_or(default_bg));
    let raw_fg = opaque(src.foreground.unwrap_or(default_fg));

    let dark = is_dark_bg(bg);

    // Extreme mid-gray backgrounds cannot achieve 12:1 against either black or white;
    // nudge bg subtly away from mid-luminance only in that pathological case.
    let black = rgb(0x000000);
    let white = rgb(0xffffff);
    if contrast_ratio(black, bg) < 12.0 && contrast_ratio(white, bg) < 12.0 {
        bg = ensure_contrast_against(
            bg,
            &[if dark { white } else { black }],
            12.0,
            !dark,
            "bg",
            &mut log,
        );
    }
    let dark = is_dark_bg(bg);

    let text_primary = ensure_contrast_against(raw_fg, &[bg], 12.0, dark, "text_primary", &mut log);

    let surface_elevated = src
        .surface_elevated
        .map(opaque)
        .filter(|&c| contrast_ratio(text_primary, c) >= 7.0)
        .unwrap_or_else(|| step_surface(bg, if dark { 0.055 } else { -0.042 }, 0.92));
    let rail_bg = src
        .rail_bg
        .map(opaque)
        .filter(|&c| contrast_ratio(text_primary, c) >= 7.0)
        .unwrap_or_else(|| step_surface(bg, if dark { -0.032 } else { -0.024 }, 0.95));
    let code_bg = src
        .code_bg
        .map(opaque)
        .filter(|&c| contrast_ratio(text_primary, c) >= 7.0)
        .unwrap_or_else(|| step_surface(bg, if dark { 0.072 } else { -0.058 }, 0.90));

    let text_surfaces = [bg, surface_elevated, code_bg];
    let control_surfaces = [bg, surface_elevated];

    let border_idle = derive_composited_border(bg, dark);
    let hr_color = mix_oklab(bg, text_primary, if dark { 0.14 } else { 0.12 });

    let body_cr = contrast_ratio(text_primary, bg);
    let raw_muted = src
        .text_muted
        .map(opaque)
        .or_else(|| {
            src.ansi[8].map(opaque).filter(|&c| {
                let cr = contrast_ratio(c, bg);
                // Reject ANSI 8 slots that are darker than body text (e.g. Solarized Light / One Light).
                cr >= 2.0 && cr < body_cr * 0.85
            })
        })
        .unwrap_or_else(|| mix_oklab(bg, text_primary, 0.64));
    let text_muted =
        ensure_contrast_against(raw_muted, &text_surfaces, 5.0, dark, "text_muted", &mut log);

    let raw_checked = mix_oklab(bg, text_muted, 0.86);
    let text_checked = ensure_contrast_against(
        raw_checked,
        &text_surfaces,
        4.5,
        dark,
        "text_checked",
        &mut log,
    );

    let raw_placeholder = mix_oklab(bg, text_muted, 0.78);
    let text_placeholder = ensure_contrast_against(
        raw_placeholder,
        &control_surfaces,
        4.5,
        dark,
        "text_placeholder",
        &mut log,
    );

    let first_chromatic = |slots: &[usize]| -> Option<Rgba> {
        slots
            .iter()
            .filter_map(|&s| src.ansi[s].map(opaque))
            .find(|&c| rgb_to_oklch(c).c >= 0.05)
    };

    let raw_error = src
        .error_text
        .map(opaque)
        .or_else(|| {
            if dark {
                first_chromatic(&[9, 1])
            } else {
                first_chromatic(&[1, 9])
            }
        })
        .or_else(|| src.ansi[1].map(opaque))
        .unwrap_or_else(|| if dark { rgb(0xfca5a5) } else { rgb(0xb91c1c) });
    let error_text =
        ensure_contrast_against(raw_error, &text_surfaces, 4.5, dark, "error_text", &mut log);

    // Prefer chromatic blue (ANSI 4/12), falling back to cyan (6/14) when blue is gray
    // (Solarized Dark ANSI 12) or too close to error_text under deuteranopia (Monokai orange).
    let link_candidate = src
        .link_color
        .map(opaque)
        .or_else(|| {
            let order = if dark { [12, 4, 14, 6] } else { [4, 12, 6, 14] };
            let err_d = simulate_deuteranopia(error_text);
            order
                .iter()
                .filter_map(|&s| src.ansi[s].map(opaque))
                .find(|&c| {
                    rgb_to_oklch(c).c >= 0.05
                        && delta_e_oklab(simulate_deuteranopia(c), err_d) >= 0.08
                })
                .or_else(|| first_chromatic(&order))
        })
        .unwrap_or_else(|| if dark { rgb(0x8cb4ff) } else { rgb(0x1d4ed8) });
    let link_color = ensure_contrast_against(
        link_candidate,
        &text_surfaces,
        4.5,
        dark,
        "link_color",
        &mut log,
    );

    let raw_accent = src.accent.map(opaque).unwrap_or(link_color);
    let accent =
        ensure_contrast_against(raw_accent, &control_surfaces, 3.0, dark, "accent", &mut log);
    let accent_text = ensure_contrast_against(
        pick_ink_on(accent, black, white),
        &[accent],
        4.5,
        contrast_ratio(white, accent) >= contrast_ratio(black, accent),
        "accent_text",
        &mut log,
    );

    let raw_border_control = mix_oklab(bg, text_primary, 0.44);
    let border_control = ensure_contrast_against(
        raw_border_control,
        &control_surfaces,
        3.0,
        dark,
        "border_control",
        &mut log,
    );

    let raw_focus = src.border_focused.map(opaque).unwrap_or(accent);
    let border_focused = ensure_contrast_against(
        raw_focus,
        &control_surfaces,
        3.0,
        dark,
        "border_focused",
        &mut log,
    );

    // Reject gray ANSI 11 (e.g. Solarized Dark) and overly dark brown ANSI 3 (e.g. GitHub Light).
    let yellow_base = if dark {
        first_chromatic(&[11, 3])
    } else {
        first_chromatic(&[3, 11]).filter(|&c| rgb_to_oklch(c).l >= 0.50)
    }
    .unwrap_or_else(|| if dark { rgb(0xfacc15) } else { rgb(0xf59e0b) });

    // Derive inline highlight tokens BEFORE selection_bg so selection alpha/lightness is
    // jointly constrained against highlight_bg + highlight_text as well as body surfaces.
    let highlight_bg = if dark {
        mix_oklab(bg, yellow_base, 0.28)
    } else {
        let mut lch = rgb_to_oklch(yellow_base);
        lch.l = 0.92;
        lch.c = lch.c.clamp(0.06, 0.12);
        oklch_to_rgb(lch)
    };
    let highlight_text = ensure_contrast_against(
        pick_ink_on(highlight_bg, text_primary, white),
        &[highlight_bg],
        4.5,
        contrast_ratio(white, highlight_bg) >= contrast_ratio(black, highlight_bg),
        "highlight_text",
        &mut log,
    );

    let selection_surface_inks = [
        (bg, text_primary),
        (surface_elevated, text_primary),
        (code_bg, text_primary),
        (highlight_bg, highlight_text),
    ];
    let selection_bg = derive_safe_selection_bg(
        src.selection_bg.unwrap_or(accent),
        accent,
        &selection_surface_inks,
        dark,
        &mut log,
    );

    let find_active_bg =
        ensure_contrast_against(yellow_base, &[bg], 3.0, !dark, "find_active_bg", &mut log);
    let find_active_text = ensure_contrast_against(
        pick_ink_on(find_active_bg, black, white),
        &[find_active_bg],
        4.5,
        contrast_ratio(white, find_active_bg) >= contrast_ratio(black, find_active_bg),
        "find_active_text",
        &mut log,
    );

    // Distinct muted amber/yellow tint for inactive matches so active vs match stays clear.
    let match_raw = if dark {
        mix_oklab(bg, find_active_bg, 0.34)
    } else {
        let mut lch = rgb_to_oklch(find_active_bg);
        lch.l = (lch.l + 0.14).clamp(0.84, 0.94);
        lch.c = lch.c.clamp(0.06, 0.14);
        oklch_to_rgb(lch)
    };
    let find_match_bg = match_raw;
    let find_match_text = ensure_contrast_against(
        pick_ink_on(find_match_bg, text_primary, white),
        &[find_match_bg],
        4.5,
        contrast_ratio(white, find_match_bg) >= contrast_ratio(black, find_match_bg),
        "find_match_text",
        &mut log,
    );

    let quote_bar = ensure_contrast_against(
        mix_oklab(bg, text_primary, 0.38),
        &[bg],
        3.0,
        dark,
        "quote_bar",
        &mut log,
    );
    let dot_empty = ensure_contrast_against(
        mix_oklab(bg, text_primary, 0.38),
        &[bg],
        3.0,
        dark,
        "dot_empty",
        &mut log,
    );
    let dot_filled = ensure_contrast_against(
        mix_oklab(bg, text_primary, 0.62),
        &[bg],
        4.5,
        dark,
        "dot_filled",
        &mut log,
    );
    let caret = ensure_contrast_against(
        src.cursor_color.map(opaque).unwrap_or(accent),
        &text_surfaces,
        3.0,
        dark,
        "caret",
        &mut log,
    );

    let syntax = derive_syntax_palette(src, code_bg, text_primary, text_muted, dark, &mut log);

    DerivedTheme {
        theme: Theme {
            id,
            bg,
            surface_elevated,
            rail_bg,
            border_idle,
            border_control,
            border_focused,
            text_primary,
            text_muted,
            text_checked,
            text_placeholder,
            accent,
            accent_text,
            error_text,
            selection_bg,
            code_bg,
            highlight_bg,
            highlight_text,
            find_match_bg,
            find_match_text,
            find_active_bg,
            find_active_text,
            link_color,
            quote_bar,
            hr_color,
            dot_empty,
            dot_filled,
            caret,
            syntax,
        },
        adjustments: log,
    }
}

fn cvd_pair_dist(a: Rgba, b: Rgba) -> f32 {
    let d_deut = delta_e_oklab(simulate_deuteranopia(a), simulate_deuteranopia(b));
    let d_prot = delta_e_oklab(simulate_protanopia(a), simulate_protanopia(b));
    d_deut.min(d_prot)
}

fn ensure_syntax_contrast(
    raw: Rgba,
    code_bg: Rgba,
    dark: bool,
    token: &'static str,
    log: &mut Vec<TokenAdjustment>,
) -> Rgba {
    let c = ensure_contrast_against(raw, &[code_bg], 4.5, dark, token, log);
    if apca_lc(c, code_bg).abs() >= 45.0 {
        return c;
    }
    let lch = rgb_to_oklch(c);
    for go_lighter in [dark, !dark] {
        let step = if go_lighter { 0.015 } else { -0.015 };
        for chroma_scale in [1.0f32, 0.6, 0.2, 0.0] {
            for k in 1..=35 {
                let cand = oklch_to_rgb(Oklch {
                    l: (lch.l + step * k as f32).clamp(0.0, 1.0),
                    c: lch.c * chroma_scale,
                    h: lch.h,
                });
                if contrast_ratio(cand, code_bg) >= 4.5 && apca_lc(cand, code_bg).abs() >= 45.0 {
                    return cand;
                }
            }
        }
    }
    c
}

fn separate_for_cvd(
    raw: Rgba,
    anchors: &[Rgba],
    code_bg: Rgba,
    dark: bool,
    token: &'static str,
    log: &mut Vec<TokenAdjustment>,
) -> Rgba {
    const MIN_CVD_DIST: f32 = 0.065;
    let base = ensure_syntax_contrast(raw, code_bg, dark, token, log);
    if anchors
        .iter()
        .all(|&a| cvd_pair_dist(base, a) >= MIN_CVD_DIST)
    {
        return base;
    }

    // Preserve neutral/monochrome palettes instead of injecting arbitrary chromatic hue.
    let lch = rgb_to_oklch(base);
    if lch.c < 0.02 {
        return base;
    }
    let mut best = base;
    let mut best_dist = anchors
        .iter()
        .map(|&a| cvd_pair_dist(base, a))
        .fold(f32::INFINITY, f32::min);
    let mut scratch_log = Vec::new();
    for dh in [0.0f32, 0.35, -0.35, 0.7, -0.7, 1.1, -1.1] {
        for dl in [0.0f32, 0.08, -0.08, 0.14, -0.14] {
            if dh == 0.0 && dl == 0.0 {
                continue;
            }
            let cand_raw = oklch_to_rgb(Oklch {
                l: (lch.l + dl).clamp(0.12, 0.92),
                c: lch.c.clamp(0.06, 0.22),
                h: lch.h + dh,
            });
            scratch_log.clear();
            let cand = ensure_syntax_contrast(cand_raw, code_bg, dark, token, &mut scratch_log);
            let min_d = anchors
                .iter()
                .map(|&a| cvd_pair_dist(cand, a))
                .fold(f32::INFINITY, f32::min);
            if min_d >= MIN_CVD_DIST {
                return cand;
            }
            if min_d > best_dist {
                best_dist = min_d;
                best = cand;
            }
        }
    }
    best
}

fn derive_syntax_palette(
    src: &PaletteSource,
    code_bg: Rgba,
    text_primary: Rgba,
    text_muted: Rgba,
    dark: bool,
    log: &mut Vec<TokenAdjustment>,
) -> SyntaxPalette {
    let pick_chromatic = |slots: &[usize], fallback: Rgba| -> Rgba {
        slots
            .iter()
            .filter_map(|&s| src.ansi[s].map(opaque))
            .find(|&c| rgb_to_oklch(c).c >= 0.045)
            .or_else(|| slots.iter().find_map(|&s| src.ansi[s].map(opaque)))
            .unwrap_or(fallback)
    };

    let comment = ensure_syntax_contrast(
        mix_oklab(text_muted, code_bg, 0.05),
        code_bg,
        dark,
        "syntax.comment",
        log,
    );

    let raw_keyword = if dark {
        pick_chromatic(&[13, 5, 12, 4], rgb(0xc4a7ff))
    } else {
        pick_chromatic(&[5, 13, 4, 12], rgb(0x6d28d9))
    };
    let keyword = ensure_syntax_contrast(raw_keyword, code_bg, dark, "syntax.keyword", log);

    let raw_string = if dark {
        pick_chromatic(&[10, 2], rgb(0x86e1a8))
    } else {
        pick_chromatic(&[2, 10], rgb(0x166534))
    };
    let string = separate_for_cvd(raw_string, &[keyword], code_bg, dark, "syntax.string", log);

    let raw_number = if dark {
        pick_chromatic(&[11, 3, 9, 1], rgb(0xfbbf72))
    } else {
        pick_chromatic(&[3, 11, 1, 9], rgb(0x9a3412))
    };
    let number = separate_for_cvd(raw_number, &[string], code_bg, dark, "syntax.number", log);

    let raw_type = if dark {
        pick_chromatic(&[14, 6, 11, 3], rgb(0x67e8f9))
    } else {
        pick_chromatic(&[6, 14, 4, 12], rgb(0x0f766e))
    };
    let type_name = ensure_syntax_contrast(raw_type, code_bg, dark, "syntax.type_name", log);

    let raw_function = if dark {
        pick_chromatic(&[12, 4, 14, 6], rgb(0x8cb4ff))
    } else {
        pick_chromatic(&[4, 12, 6, 14], rgb(0x1d4ed8))
    };
    let function = ensure_syntax_contrast(raw_function, code_bg, dark, "syntax.function", log);

    let raw_macro = if dark {
        pick_chromatic(&[9, 1, 13, 5], rgb(0xffa4a4))
    } else {
        pick_chromatic(&[1, 9, 5, 13], rgb(0xb91c1c))
    };
    let macro_attr = ensure_syntax_contrast(raw_macro, code_bg, dark, "syntax.macro_attr", log);

    let operator = ensure_syntax_contrast(
        mix_oklab(text_primary, type_name, 0.20),
        code_bg,
        dark,
        "syntax.operator",
        log,
    );
    let punctuation = ensure_syntax_contrast(
        mix_oklab(text_muted, text_primary, 0.35),
        code_bg,
        dark,
        "syntax.punctuation",
        log,
    );

    SyntaxPalette {
        comment,
        keyword,
        string,
        number,
        type_name,
        function,
        macro_attr,
        operator,
        punctuation,
    }
}

fn derive_composited_border(bg: Rgba, dark: bool) -> Rgba {
    if dark {
        Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.14,
        }
    } else {
        let mut lch = rgb_to_oklch(bg);
        lch.l = 0.16;
        lch.c = (lch.c * 0.5).min(0.03);
        with_alpha(oklch_to_rgb(lch), 0.15)
    }
}

/// Ensures translucent `selection_bg`, when alpha-composited over every `(surface, ink)` pair
/// in `surface_inks`, preserves `>= 4.5:1` contrast with `ink` and remains visible over `bg`.
fn derive_safe_selection_bg(
    raw: Rgba,
    fallback_accent: Rgba,
    surface_inks: &[(Rgba, Rgba)],
    dark: bool,
    log: &mut Vec<TokenAdjustment>,
) -> Rgba {
    let initial_alpha = if raw.a < 0.92 && raw.a >= 0.12 {
        raw.a.clamp(0.18, 0.55)
    } else if dark {
        0.38
    } else {
        0.28
    };
    let mut candidate = with_alpha(raw, initial_alpha);
    if let Some(&(bg, _)) = surface_inks.first()
        && delta_e_oklab(composite_over(candidate, bg), bg) < 0.06
    {
        candidate = with_alpha(fallback_accent, if dark { 0.30 } else { 0.22 });
    }
    let min_cr = |sel: Rgba| -> f32 {
        surface_inks
            .iter()
            .map(|&(s, ink)| contrast_ratio(ink, composite_over(sel, s)))
            .fold(f32::INFINITY, f32::min)
    };
    let raw_cr = min_cr(candidate);
    if raw_cr >= 4.5 {
        return candidate;
    }

    // First try stepping lightness toward background polarity at the same alpha.
    let base_lch = rgb_to_oklch(opaque(candidate));
    for step in 1..=20 {
        let t = step as f32 / 20.0;
        let target_l = if dark {
            base_lch.l * (1.0 - t)
        } else {
            base_lch.l + (1.0 - base_lch.l) * t
        };
        let shifted = with_alpha(
            oklch_to_rgb(Oklch {
                l: target_l,
                c: base_lch.c * (1.0 - 0.35 * t),
                h: base_lch.h,
            }),
            candidate.a,
        );
        let cr = min_cr(shifted);
        if cr >= 4.5 {
            log.push(TokenAdjustment {
                token: "selection_bg",
                raw_hex: to_hex_rgb(candidate),
                final_hex: to_hex_rgb(shifted),
                raw_contrast: raw_cr,
                final_contrast: cr,
                delta_l: rgb_to_oklch(opaque(shifted)).l - base_lch.l,
                delta_e_ok: delta_e_oklab(opaque(candidate), opaque(shifted)),
                target: 4.5,
            });
            return shifted;
        }
    }

    // Final guarantee: dial alpha down until composited surfaces satisfy >= 4.5:1.
    let mut alpha = candidate.a;
    while alpha > 0.0 {
        alpha = (alpha - 0.04).max(0.0);
        let faded = with_alpha(candidate, alpha);
        let cr = min_cr(faded);
        if cr >= 4.5 {
            log.push(TokenAdjustment {
                token: "selection_bg",
                raw_hex: to_hex_rgb(candidate),
                final_hex: to_hex_rgb(faded),
                raw_contrast: raw_cr,
                final_contrast: cr,
                delta_l: 0.0,
                delta_e_ok: 0.0,
                target: 4.5,
            });
            return faded;
        }
    }
    with_alpha(candidate, 0.0)
}

fn builtin_entries() -> Vec<CatalogEntry> {
    vec![
        CatalogEntry {
            id: ThemeId::dark(),
            label: "Dark".to_owned(),
            polarity: ThemePolarity::Dark,
            is_custom: false,
            theme: Theme::dark(),
            adjustments: Vec::new(),
        },
        CatalogEntry {
            id: ThemeId::light(),
            label: "Light".to_owned(),
            polarity: ThemePolarity::Light,
            is_custom: false,
            theme: Theme::light(),
            adjustments: Vec::new(),
        },
        CatalogEntry {
            id: ThemeId::paper(),
            label: "Paper".to_owned(),
            polarity: ThemePolarity::Light,
            is_custom: false,
            theme: Theme::paper(),
            adjustments: Vec::new(),
        },
        CatalogEntry {
            id: ThemeId::high_contrast(),
            label: "High Contrast".to_owned(),
            polarity: ThemePolarity::HighContrast,
            is_custom: false,
            theme: Theme::high_contrast(),
            adjustments: Vec::new(),
        },
    ]
}

fn bundled_entries() -> Vec<CatalogEntry> {
    let mut entries = builtin_entries();
    let mut imported = Vec::new();
    for src in BUNDLED_THEME_SOURCES {
        let Some(parsed) = parse_theme_source(src.format, src.raw) else {
            continue;
        };
        let tid = ThemeId::from_raw(src.id);
        let label = parsed
            .display_name
            .clone()
            .unwrap_or_else(|| src.label.to_owned());
        let derived = derive_theme(tid.clone(), &parsed);
        let polarity = if is_dark_bg(derived.theme.bg) {
            ThemePolarity::Dark
        } else {
            ThemePolarity::Light
        };
        imported.push(CatalogEntry {
            id: tid,
            label,
            polarity,
            is_custom: false,
            theme: derived.theme,
            adjustments: derived.adjustments,
        });
    }
    imported.sort_by_key(|a| a.label.to_lowercase());
    entries.extend(imported);
    entries
}

pub fn default_user_themes_dir() -> PathBuf {
    scratchpad_storage::default_storage_dir()
        .join("vault")
        .join(VAULT_META_DIR)
        .join(VAULT_THEMES_DIR)
}

fn slugify_stem(stem: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if ch == '-' {
            out.push('-');
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '-');
    if trimmed.is_empty() {
        "theme".to_owned()
    } else if trimmed.len() > 64 {
        trimmed[..64].trim_end_matches(['_', '-']).to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_rejected_theme_path(path: &Path) -> bool {
    is_symlink_or_junction(path, true).unwrap_or(true)
}

/// Loads optional user-supplied Ghostty or VS Code JSON theme files from `dir`.
/// Silently skips unreadable, oversized (>256 KB), symlink/junction, unsafe-named, or corrupt files.
pub fn load_custom_themes_from_dir(dir: &Path) -> Vec<CatalogEntry> {
    if is_rejected_theme_path(dir) {
        return Vec::new();
    }
    let Ok(dir_meta) = std::fs::metadata(dir) else {
        return Vec::new();
    };
    if !dir_meta.is_dir() {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    for item in rd.flatten() {
        if out.len() >= MAX_CUSTOM_THEMES {
            break;
        }
        let path = item.path();
        if is_rejected_theme_path(&path) {
            continue;
        }
        let Ok(entry_meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !entry_meta.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let format = match ext.to_ascii_lowercase().as_str() {
            "ghostty" | "theme" => ThemeFormat::Ghostty,
            "json" | "jsonc" => ThemeFormat::VsCodeJson,
            _ => continue,
        };
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let first_seg = stem.split('.').next().unwrap_or(stem);
        let first_slug = slugify_stem(first_seg);
        if ThemeId::custom(&first_slug).is_none() {
            continue;
        }
        let slug = slugify_stem(stem);
        let Some(id) = ThemeId::custom(&slug) else {
            continue;
        };
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(file_meta) = file.metadata() else {
            continue;
        };
        if !file_meta.is_file()
            || is_rejected_theme_path(&path)
            || file_meta.len() > MAX_CUSTOM_THEME_BYTES
        {
            continue;
        }
        let mut buf = Vec::new();
        if file
            .take(MAX_CUSTOM_THEME_BYTES + 1)
            .read_to_end(&mut buf)
            .is_err()
            || buf.len() as u64 > MAX_CUSTOM_THEME_BYTES
        {
            continue;
        }
        let Ok(raw) = String::from_utf8(buf) else {
            continue;
        };
        let Some(parsed) = parse_theme_source(format, &raw) else {
            continue;
        };
        let label = parsed.display_name.clone().unwrap_or_else(|| {
            let fallback = sanitize_theme_label(&stem.replace('_', " "));
            if fallback.is_empty() {
                "Custom theme".to_owned()
            } else {
                fallback
            }
        });
        let derived = derive_theme(id.clone(), &parsed);
        let polarity = if is_dark_bg(derived.theme.bg) {
            ThemePolarity::Dark
        } else {
            ThemePolarity::Light
        };
        out.push(CatalogEntry {
            id,
            label,
            polarity,
            is_custom: true,
            theme: derived.theme,
            adjustments: derived.adjustments,
        });
    }
    out.sort_by_key(|a| a.label.to_lowercase());
    out
}

fn build_catalog_for_dir(themes_dir: &Path) -> Arc<Vec<CatalogEntry>> {
    let mut all = bundled_entries();
    all.extend(load_custom_themes_from_dir(themes_dir));
    Arc::new(all)
}

fn catalog_store() -> &'static RwLock<Arc<Vec<CatalogEntry>>> {
    static CATALOG: OnceLock<RwLock<Arc<Vec<CatalogEntry>>>> = OnceLock::new();
    CATALOG.get_or_init(|| RwLock::new(build_catalog_for_dir(&default_user_themes_dir())))
}

/// Reloads the process-wide custom theme catalog from the active vault's `.scratchpad/themes/` directory.
pub fn reload_custom_themes(themes_dir: &Path) {
    let updated = build_catalog_for_dir(themes_dir);
    *catalog_store().write() = updated;
}

/// Process-wide catalog combining built-ins, build-time bundled themes, and active vault disk themes.
pub fn catalog() -> Arc<Vec<CatalogEntry>> {
    catalog_store().read().clone()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn bundled_catalog() -> Vec<CatalogEntry> {
    bundled_entries()
}

pub fn find_entry(id: &ThemeId) -> Option<CatalogEntry> {
    let norm = id.as_str();
    catalog().iter().find(|e| e.id.as_str() == norm).cloned()
}

pub fn is_known_theme_id(id: &str) -> bool {
    catalog().iter().any(|e| e.id.as_str() == id)
}

pub fn label_for(id: &ThemeId) -> String {
    find_entry(id).map_or_else(|| "Dark".to_owned(), |e| e.label)
}

/// Canonical display ordering for Settings UI (Dark, Light, High Contrast) with zero drift.
pub fn grouped_entries() -> Vec<CatalogEntry> {
    let all = catalog();
    let mut out = Vec::with_capacity(all.len());
    for pol in ThemePolarity::ALL {
        out.extend(all.iter().filter(|e| e.polarity == pol).cloned());
    }
    out
}
