//! Pure-Rust, zero-dependency LaTeX math parser and 2D GPUI box renderer.
//!
//! Supports display `MathBlock` (`$$...$$`) 2D layout (stacked fractions, raised
//! superscripts, lowered subscripts, big-operator limits, radicals with overbars,
//! Greek & math symbols) and inline `$...$` Unicode math typography.

use crate::theme::as_hsla;
use gpui_kit::{
    Bounds, Font, FontStyle, FontWeight, Hsla, PaintQuad, Pixels, Point, ShapedLine, SharedString,
    TextRun, Window, fill, point, px, size,
};

const MAX_MATH_DEPTH: usize = 16;
const MAX_DISPLAY_MATH_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
enum MathNode {
    /// Text run: `(content, italic)`.
    Text(String, bool),
    /// Big operator (`∫`, `∑`, `∏`, etc.) rendered larger.
    BigOp(String),
    Row(Vec<MathNode>),
    Frac {
        num: Box<MathNode>,
        den: Box<MathNode>,
    },
    Script {
        base: Box<MathNode>,
        sup: Option<Box<MathNode>>,
        sub: Option<Box<MathNode>>,
        big_op: bool,
    },
    Sqrt {
        inner: Box<MathNode>,
    },
}

/// Renders an inline LaTeX expression to clean Unicode math typography.
pub fn render_inline_latex(src: &str) -> String {
    let node = parse_latex(src);
    let mut out = String::with_capacity(src.len());
    render_node_unicode(&node, &mut out, 0);
    if out.trim().is_empty() {
        src.to_owned()
    } else {
        out
    }
}

/// Output of 2D display math layout, positioned relative to `(0, 0)`.
pub struct MathRenderOutput {
    pub width: f32,
    pub height: f32,
    pub lines: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    pub quads: Vec<PaintQuad>,
}

/// Lays out a LaTeX display math expression into positioned GPUI lines and bar quads.
pub fn layout_display_math(
    src: &str,
    base_font: &Font,
    font_size: f32,
    color: Hsla,
    window: &mut Window,
) -> MathRenderOutput {
    let mut box_out = if src.len() > MAX_DISPLAY_MATH_BYTES {
        shape_run(src, base_font, false, font_size, color, window)
    } else {
        let ast = parse_latex(src);
        layout_node(&ast, base_font, font_size, color, window, 0)
    };
    let height = (box_out.ascent + box_out.descent).max(font_size * 1.2);
    let baseline_y = box_out.ascent;
    let lines = box_out
        .lines
        .drain(..)
        .map(|(x, y_rel, shaped, lh)| (point(px(x), px(baseline_y + y_rel)), shaped, px(lh)))
        .collect();
    let quads = box_out
        .quads
        .drain(..)
        .map(|(x, y_rel, w, h)| {
            fill(
                Bounds::new(point(px(x), px(baseline_y + y_rel)), size(px(w), px(h))),
                color,
            )
        })
        .collect();
    MathRenderOutput {
        width: box_out.width,
        height,
        lines,
        quads,
    }
}

struct LayoutBox {
    width: f32,
    ascent: f32,
    descent: f32,
    /// `(x, y_relative_to_baseline, shaped_line, line_height)`
    lines: Vec<(f32, f32, ShapedLine, f32)>,
    /// `(x, y_relative_to_baseline, width, height)`
    quads: Vec<(f32, f32, f32, f32)>,
}

impl LayoutBox {
    fn empty(font_size: f32) -> Self {
        Self {
            width: 0.0,
            ascent: font_size * 0.8,
            descent: font_size * 0.25,
            lines: Vec::new(),
            quads: Vec::new(),
        }
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        for (x, y, _, _) in &mut self.lines {
            *x += dx;
            *y += dy;
        }
        for (x, y, _, _) in &mut self.quads {
            *x += dx;
            *y += dy;
        }
    }

    fn merge(&mut self, mut other: LayoutBox, dx: f32, dy: f32) {
        other.shift(dx, dy);
        self.lines.extend(other.lines);
        self.quads.extend(other.quads);
    }
}

fn shape_run(
    text: &str,
    base_font: &Font,
    italic: bool,
    font_size: f32,
    color: Hsla,
    window: &mut Window,
) -> LayoutBox {
    if text.is_empty() {
        return LayoutBox::empty(font_size);
    }
    let font = Font {
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
        weight: FontWeight::NORMAL,
        ..base_font.clone()
    };
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        px(font_size),
        &[run],
        None,
    );
    let w = f32::from(shaped.width);
    let ascent = f32::from(shaped.ascent).max(font_size * 0.78);
    let descent = f32::from(shaped.descent).max(font_size * 0.22);
    let lh = (ascent + descent).max(font_size * 1.15);
    LayoutBox {
        width: w,
        ascent,
        descent,
        lines: vec![(0.0, -ascent, shaped, lh)],
        quads: Vec::new(),
    }
}

fn layout_node(
    node: &MathNode,
    base_font: &Font,
    font_size: f32,
    color: Hsla,
    window: &mut Window,
    depth: usize,
) -> LayoutBox {
    if depth >= MAX_MATH_DEPTH {
        let mut fallback = String::new();
        render_node_unicode(node, &mut fallback, depth);
        return shape_run(&fallback, base_font, false, font_size, color, window);
    }
    match node {
        MathNode::Text(s, italic) => shape_run(s, base_font, *italic, font_size, color, window),
        MathNode::BigOp(op) => {
            let op_sz = (font_size * 1.48).round();
            let mut b = shape_run(op, base_font, false, op_sz, color, window);
            // Vertically center big operator around math axis (~0.32 * font_size above baseline).
            let mid = (b.ascent - b.descent) * 0.5;
            let axis = font_size * 0.32;
            let dy = mid - axis;
            b.shift(0.0, dy);
            b.ascent = (b.ascent - dy).max(font_size * 0.85);
            b.descent = (b.descent + dy).max(font_size * 0.3);
            b.width += 2.0;
            b
        }
        MathNode::Row(items) => {
            let mut out = LayoutBox::empty(font_size);
            out.ascent = 0.0;
            out.descent = 0.0;
            let mut x = 0.0f32;
            for item in items {
                let child = layout_node(item, base_font, font_size, color, window, depth + 1);
                out.ascent = out.ascent.max(child.ascent);
                out.descent = out.descent.max(child.descent);
                let cw = child.width;
                out.merge(child, x, 0.0);
                x += cw;
            }
            out.width = x;
            if out.ascent == 0.0 {
                out.ascent = font_size * 0.8;
            }
            if out.descent == 0.0 {
                out.descent = font_size * 0.22;
            }
            out
        }
        MathNode::Script {
            base,
            sup,
            sub,
            big_op,
        } => {
            let base_box = layout_node(base, base_font, font_size, color, window, depth + 1);
            let script_sz = (font_size * 0.70).max(9.5);
            let sup_box = sup
                .as_ref()
                .map(|n| layout_node(n, base_font, script_sz, color, window, depth + 1));
            let sub_box = sub
                .as_ref()
                .map(|n| layout_node(n, base_font, script_sz, color, window, depth + 1));

            let mut out = LayoutBox::empty(font_size);
            out.ascent = base_box.ascent;
            out.descent = base_box.descent;
            let base_w = base_box.width;
            out.merge(base_box, 0.0, 0.0);

            let script_x = base_w + if *big_op { 1.0 } else { 0.5 };
            let mut script_max_w = 0.0f32;

            if let Some(sb) = sup_box {
                let sup_shift = if *big_op {
                    -(out.ascent - sb.descent * 0.5).max(font_size * 0.55)
                } else {
                    -(font_size * 0.44)
                };
                out.ascent = out.ascent.max(-sup_shift + sb.ascent);
                script_max_w = script_max_w.max(sb.width);
                out.merge(sb, script_x, sup_shift);
            }
            if let Some(sb) = sub_box {
                let sub_shift = if *big_op {
                    (out.descent + sb.ascent * 0.45).max(font_size * 0.42)
                } else {
                    font_size * 0.28
                };
                out.descent = out.descent.max(sub_shift + sb.descent);
                script_max_w = script_max_w.max(sb.width);
                out.merge(sb, script_x, sub_shift);
            }
            out.width = script_x + script_max_w + 1.5;
            out
        }
        MathNode::Frac { num, den } => {
            let child_sz = (font_size * 0.84).max(10.0);
            let num_box = layout_node(num, base_font, child_sz, color, window, depth + 1);
            let den_box = layout_node(den, base_font, child_sz, color, window, depth + 1);
            let pad_x = 3.0;
            let bar_w = num_box.width.max(den_box.width) + pad_x * 2.0;
            let bar_h = 1.25f32;
            let gap = 2.5f32;
            let axis = font_size * 0.32;
            let bar_y = -axis - bar_h * 0.5;

            let num_x = (bar_w - num_box.width) * 0.5;
            let num_dy = bar_y - gap - num_box.descent;
            let den_x = (bar_w - den_box.width) * 0.5;
            let den_dy = bar_y + bar_h + gap + den_box.ascent;

            let mut out = LayoutBox {
                width: bar_w + 4.0,
                ascent: (-num_dy + num_box.ascent).max(font_size * 0.8),
                descent: (den_dy + den_box.descent).max(font_size * 0.25),
                lines: Vec::new(),
                quads: vec![(2.0, bar_y, bar_w, bar_h)],
            };
            out.merge(num_box, 2.0 + num_x, num_dy);
            out.merge(den_box, 2.0 + den_x, den_dy);
            out
        }
        MathNode::Sqrt { inner } => {
            let inner_box = layout_node(inner, base_font, font_size, color, window, depth + 1);
            let rad_sz = (font_size * 1.15).max(inner_box.ascent + inner_box.descent);
            let rad_box = shape_run(
                "√",
                base_font,
                false,
                rad_sz.min(font_size * 1.6),
                color,
                window,
            );
            let rad_w = rad_box.width;
            let bar_h = 1.2f32;
            let overbar_y = -(inner_box.ascent + 2.0);

            let mut out = LayoutBox {
                width: rad_w + inner_box.width + 4.0,
                ascent: inner_box.ascent + 3.5,
                descent: inner_box.descent.max(rad_box.descent),
                lines: Vec::new(),
                quads: vec![(rad_w - 1.0, overbar_y, inner_box.width + 3.5, bar_h)],
            };
            out.merge(rad_box, 0.0, 0.0);
            out.merge(inner_box, rad_w + 1.0, 0.0);
            out
        }
    }
}

/// Helper converting theme `Rgba` to `Hsla` for callers.
pub fn math_color(rgba: gpui_kit::Rgba) -> Hsla {
    as_hsla(rgba)
}

// ---------------------------------------------------------------------------
// Recursive-descent LaTeX parser (bounded depth, linear in input length)
// ---------------------------------------------------------------------------

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

fn parse_latex(src: &str) -> MathNode {
    let mut p = Parser {
        src,
        bytes: src.as_bytes(),
        pos: 0,
    };
    p.parse_seq(None, 0)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_seq(&mut self, stop: Option<u8>, depth: usize) -> MathNode {
        let mut nodes = Vec::new();
        while let Some(b) = self.peek() {
            if Some(b) == stop {
                self.pos += 1;
                break;
            }
            if b.is_ascii_whitespace() {
                self.pos += 1;
                continue;
            }
            if depth >= MAX_MATH_DEPTH {
                let rest = &self.src[self.pos..];
                self.pos = self.bytes.len();
                nodes.push(MathNode::Text(rest.to_owned(), false));
                break;
            }
            if let Some(atom) = self.parse_scripted(depth) {
                match (nodes.last_mut(), atom) {
                    (Some(MathNode::Text(prev, prev_it)), MathNode::Text(cur, cur_it))
                        if *prev_it == cur_it =>
                    {
                        prev.push_str(&cur);
                    }
                    (_, other) => nodes.push(other),
                }
            }
        }
        if nodes.len() == 1 {
            nodes.pop().unwrap()
        } else {
            MathNode::Row(nodes)
        }
    }

    fn parse_scripted(&mut self, depth: usize) -> Option<MathNode> {
        let base = self.parse_atom(depth)?;
        let big_op = matches!(base, MathNode::BigOp(_));
        let mut sup: Option<Box<MathNode>> = None;
        let mut sub: Option<Box<MathNode>> = None;
        loop {
            let saved = self.pos;
            self.skip_ws();
            match self.peek() {
                Some(b'^') if sup.is_none() => {
                    self.pos += 1;
                    self.skip_ws();
                    if let Some(arg) = self.parse_atom(depth + 1) {
                        sup = Some(Box::new(arg));
                    }
                }
                Some(b'_') if sub.is_none() => {
                    self.pos += 1;
                    self.skip_ws();
                    if let Some(arg) = self.parse_atom(depth + 1) {
                        sub = Some(Box::new(arg));
                    }
                }
                _ => {
                    self.pos = saved;
                    break;
                }
            }
        }
        if sup.is_some() || sub.is_some() {
            Some(MathNode::Script {
                base: Box::new(base),
                sup,
                sub,
                big_op,
            })
        } else {
            Some(base)
        }
    }

    fn parse_atom(&mut self, depth: usize) -> Option<MathNode> {
        self.skip_ws();
        let b = self.peek()?;
        if depth >= MAX_MATH_DEPTH {
            let ch = self.src[self.pos..].chars().next()?;
            self.pos += ch.len_utf8();
            return Some(MathNode::Text(ch.to_string(), false));
        }
        if b == b'{' {
            self.pos += 1;
            return Some(self.parse_seq(Some(b'}'), depth + 1));
        }
        if b == b'\\' {
            return Some(self.parse_command(depth));
        }
        // Binary operators get thin spaces around them.
        if matches!(b, b'+' | b'-' | b'=' | b'<' | b'>') {
            self.pos += 1;
            let sym = if b == b'-' { '−' } else { b as char };
            return Some(MathNode::Text(format!(" {sym} "), false));
        }
        if matches!(b, b',' | b';' | b':') {
            self.pos += 1;
            let ch = b as char;
            return Some(MathNode::Text(format!("{ch} "), false));
        }
        // Digits (upright).
        if b.is_ascii_digit() {
            let start = self.pos;
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == b'.') {
                self.pos += 1;
            }
            return Some(MathNode::Text(self.src[start..self.pos].to_owned(), false));
        }
        // Single ASCII letter (italic math variable).
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            return Some(MathNode::Text((b as char).to_string(), true));
        }
        // Any other UTF-8 character (delimiters, punctuation, existing Unicode).
        let ch = self.src[self.pos..].chars().next()?;
        self.pos += ch.len_utf8();
        Some(MathNode::Text(ch.to_string(), false))
    }

    fn parse_command(&mut self, depth: usize) -> MathNode {
        self.pos += 1; // consume '\'
        let Some(ch) = self.src[self.pos..].chars().next() else {
            return MathNode::Text("\\".to_owned(), false);
        };
        // Single-char control symbols (`\,`, `\;`, `\!`, `\{`, `\}`, `\\`, `\|`, ` `, or non-ASCII).
        if !ch.is_ascii_alphabetic() {
            self.pos += ch.len_utf8();
            let text = match ch {
                ',' => "\u{2009}",
                ';' | ':' => "\u{2005}",
                '!' => "",
                ' ' => " ",
                '{' => "{",
                '}' => "}",
                '|' => "‖",
                '\\' => "  ",
                _ => return MathNode::Text(ch.to_string(), false),
            };
            return MathNode::Text(text.to_owned(), false);
        }
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        let cmd = &self.src[start..self.pos];
        match cmd {
            "frac" | "dfrac" | "tfrac" => {
                let num = self
                    .parse_atom(depth + 1)
                    .unwrap_or_else(|| MathNode::Text(String::new(), false));
                let den = self
                    .parse_atom(depth + 1)
                    .unwrap_or_else(|| MathNode::Text(String::new(), false));
                MathNode::Frac {
                    num: Box::new(num),
                    den: Box::new(den),
                }
            }
            "sqrt" => {
                // Skip optional `[n]` root index cleanly.
                self.skip_ws();
                if self.peek() == Some(b'[') {
                    self.pos += 1;
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        if c == b']' {
                            break;
                        }
                    }
                }
                let inner = self
                    .parse_atom(depth + 1)
                    .unwrap_or_else(|| MathNode::Text(String::new(), false));
                MathNode::Sqrt {
                    inner: Box::new(inner),
                }
            }
            "text" | "mathrm" | "mathbf" | "operatorname" => {
                let inner = self
                    .parse_atom(depth + 1)
                    .unwrap_or_else(|| MathNode::Text(String::new(), false));
                let mut buf = String::new();
                render_node_unicode(&inner, &mut buf, depth + 1);
                MathNode::Text(buf, false)
            }
            "mathbb" => {
                let inner = self
                    .parse_atom(depth + 1)
                    .unwrap_or_else(|| MathNode::Text(String::new(), false));
                let mut buf = String::new();
                render_node_unicode(&inner, &mut buf, depth + 1);
                let mapped: String = buf
                    .chars()
                    .map(|c| match c {
                        'R' => 'ℝ',
                        'N' => 'ℕ',
                        'Z' => 'ℤ',
                        'Q' => 'ℚ',
                        'C' => 'ℂ',
                        'F' => '𝔽',
                        'H' => 'ℍ',
                        'P' => 'ℙ',
                        'E' => '𝔼',
                        _ => c,
                    })
                    .collect();
                MathNode::Text(mapped, false)
            }
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                self.skip_ws();
                if self.peek() == Some(b'.') {
                    self.pos += 1;
                    MathNode::Text(String::new(), false)
                } else {
                    self.parse_atom(depth + 1)
                        .unwrap_or_else(|| MathNode::Text(String::new(), false))
                }
            }
            "int" => MathNode::BigOp("∫".to_owned()),
            "iint" => MathNode::BigOp("∬".to_owned()),
            "iiint" => MathNode::BigOp("∭".to_owned()),
            "oint" => MathNode::BigOp("∮".to_owned()),
            "sum" => MathNode::BigOp("∑".to_owned()),
            "prod" => MathNode::BigOp("∏".to_owned()),
            "coprod" => MathNode::BigOp("∐".to_owned()),
            "bigcup" => MathNode::BigOp("⋃".to_owned()),
            "bigcap" => MathNode::BigOp("⋂".to_owned()),
            "quad" => MathNode::Text("  ".to_owned(), false),
            "qquad" => MathNode::Text("    ".to_owned(), false),
            _ => {
                if let Some((sym, italic)) = lookup_latex_symbol(cmd) {
                    MathNode::Text(sym.to_owned(), italic)
                } else {
                    MathNode::Text(format!("\\{cmd}"), false)
                }
            }
        }
    }
}

fn lookup_latex_symbol(cmd: &str) -> Option<(&'static str, bool)> {
    Some(match cmd {
        // Lowercase Greek (italic in math)
        "alpha" => ("α", true),
        "beta" => ("β", true),
        "gamma" => ("γ", true),
        "delta" => ("δ", true),
        "epsilon" | "varepsilon" => ("ε", true),
        "zeta" => ("ζ", true),
        "eta" => ("η", true),
        "theta" | "vartheta" => ("θ", true),
        "iota" => ("ι", true),
        "kappa" => ("κ", true),
        "lambda" => ("λ", true),
        "mu" => ("μ", true),
        "nu" => ("ν", true),
        "xi" => ("ξ", true),
        "pi" | "varpi" => ("π", true),
        "rho" | "varrho" => ("ρ", true),
        "sigma" | "varsigma" => ("σ", true),
        "tau" => ("τ", true),
        "upsilon" => ("υ", true),
        "phi" => ("φ", true),
        "varphi" => ("ϕ", true),
        "chi" => ("χ", true),
        "psi" => ("ψ", true),
        "omega" => ("ω", true),
        // Uppercase Greek
        "Gamma" => ("Γ", false),
        "Delta" => ("Δ", false),
        "Theta" => ("Θ", false),
        "Lambda" => ("Λ", false),
        "Xi" => ("Ξ", false),
        "Pi" => ("Π", false),
        "Sigma" => ("Σ", false),
        "Upsilon" => ("Υ", false),
        "Phi" => ("Φ", false),
        "Psi" => ("Ψ", false),
        "Omega" => ("Ω", false),
        // Operators & relations
        "infty" => ("∞", false),
        "pm" => (" ± ", false),
        "mp" => (" ∓ ", false),
        "times" => (" × ", false),
        "cdot" => (" · ", false),
        "div" => (" ÷ ", false),
        "leq" | "le" => (" ≤ ", false),
        "geq" | "ge" => (" ≥ ", false),
        "neq" | "ne" => (" ≠ ", false),
        "approx" => (" ≈ ", false),
        "equiv" => (" ≡ ", false),
        "sim" => (" ∼ ", false),
        "simeq" => (" ≃ ", false),
        "cong" => (" ≅ ", false),
        "propto" => (" ∝ ", false),
        "in" => (" ∈ ", false),
        "notin" => (" ∉ ", false),
        "subset" => (" ⊂ ", false),
        "subseteq" => (" ⊆ ", false),
        "supset" => (" ⊃ ", false),
        "supseteq" => (" ⊇ ", false),
        "cup" => (" ∪ ", false),
        "cap" => (" ∩ ", false),
        "emptyset" | "varnothing" => ("∅", false),
        "forall" => ("∀", false),
        "exists" => ("∃", false),
        "neg" | "lnot" => ("¬", false),
        "land" | "wedge" => (" ∧ ", false),
        "lor" | "vee" => (" ∨ ", false),
        "nabla" => ("∇", false),
        "partial" => ("∂", false),
        "to" | "rightarrow" => (" → ", false),
        "leftarrow" => (" ← ", false),
        "leftrightarrow" => (" ↔ ", false),
        "Rightarrow" | "implies" => (" ⇒ ", false),
        "Leftarrow" => (" ⇐ ", false),
        "Leftrightarrow" | "iff" => (" ⇔ ", false),
        "mapsto" => (" ↦ ", false),
        "dots" | "ldots" => ("…", false),
        "cdots" => ("⋯", false),
        "langle" => ("⟨", false),
        "rangle" => ("⟩", false),
        "lfloor" => ("⌊", false),
        "rfloor" => ("⌋", false),
        "lceil" => ("⌈", false),
        "rceil" => ("⌉", false),
        "deg" => ("°", false),
        "prime" => ("′", false),
        "hbar" => ("ℏ", false),
        "ell" => ("ℓ", true),
        "aleph" => ("ℵ", false),
        "circ" => ("∘", false),
        "oplus" => (" ⊕ ", false),
        "otimes" => (" ⊗ ", false),
        "perp" => (" ⊥ ", false),
        "parallel" => (" ∥ ", false),
        // Named functions (upright)
        "sin" => ("sin", false),
        "cos" => ("cos", false),
        "tan" => ("tan", false),
        "cot" => ("cot", false),
        "sec" => ("sec", false),
        "csc" => ("csc", false),
        "arcsin" => ("arcsin", false),
        "arccos" => ("arccos", false),
        "arctan" => ("arctan", false),
        "sinh" => ("sinh", false),
        "cosh" => ("cosh", false),
        "tanh" => ("tanh", false),
        "log" => ("log", false),
        "ln" => ("ln", false),
        "exp" => ("exp", false),
        "lim" => ("lim", false),
        "sup" => ("sup", false),
        "inf" => ("inf", false),
        "max" => ("max", false),
        "min" => ("min", false),
        "det" => ("det", false),
        "dim" => ("dim", false),
        "ker" => ("ker", false),
        "arg" => ("arg", false),
        "gcd" => ("gcd", false),
        "Pr" => ("Pr", false),
        _ => return None,
    })
}

fn to_unicode_superscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            ' ' => continue,
            _ => return None,
        };
        out.push(mapped);
    }
    (!out.is_empty()).then_some(out)
}

fn to_unicode_subscript(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'h' => 'ₕ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'l' => 'ₗ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            ' ' => continue,
            _ => return None,
        };
        out.push(mapped);
    }
    (!out.is_empty()).then_some(out)
}

fn render_node_unicode(node: &MathNode, out: &mut String, depth: usize) {
    if depth >= MAX_MATH_DEPTH {
        return;
    }
    match node {
        MathNode::Text(s, _) | MathNode::BigOp(s) => out.push_str(s),
        MathNode::Row(items) => {
            for item in items {
                render_node_unicode(item, out, depth + 1);
            }
        }
        MathNode::Frac { num, den } => {
            let mut ns = String::new();
            let mut ds = String::new();
            render_node_unicode(num, &mut ns, depth + 1);
            render_node_unicode(den, &mut ds, depth + 1);
            let nt = ns.trim();
            let dt = ds.trim();
            match (nt, dt) {
                ("1", "2") => out.push('½'),
                ("1", "3") => out.push('⅓'),
                ("2", "3") => out.push('⅔'),
                ("1", "4") => out.push('¼'),
                ("3", "4") => out.push('¾'),
                _ => {
                    if nt.contains(' ') {
                        out.push('(');
                        out.push_str(nt);
                        out.push(')');
                    } else {
                        out.push_str(nt);
                    }
                    out.push('/');
                    if dt.contains(' ') {
                        out.push('(');
                        out.push_str(dt);
                        out.push(')');
                    } else {
                        out.push_str(dt);
                    }
                }
            }
        }
        MathNode::Script { base, sup, sub, .. } => {
            render_node_unicode(base, out, depth + 1);
            if let Some(s) = sub {
                let mut sb = String::new();
                render_node_unicode(s, &mut sb, depth + 1);
                if let Some(u) = to_unicode_subscript(sb.trim()) {
                    out.push_str(&u);
                } else {
                    out.push_str("_(");
                    out.push_str(sb.trim());
                    out.push(')');
                }
            }
            if let Some(s) = sup {
                let mut sb = String::new();
                render_node_unicode(s, &mut sb, depth + 1);
                if let Some(u) = to_unicode_superscript(sb.trim()) {
                    out.push_str(&u);
                } else {
                    out.push_str("^(");
                    out.push_str(sb.trim());
                    out.push(')');
                }
            }
        }
        MathNode::Sqrt { inner } => {
            let mut ib = String::new();
            render_node_unicode(inner, &mut ib, depth + 1);
            let it = ib.trim();
            out.push('√');
            if it.chars().count() > 1 {
                out.push('(');
                out.push_str(it);
                out.push(')');
            } else {
                out.push_str(it);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_latex_renders_standard_expressions() {
        assert_eq!(render_inline_latex("E = mc^2"), "E = mc²");
        assert_eq!(render_inline_latex("e^{i\\pi} + 1 = 0"), "e^(iπ) + 1 = 0");
        assert_eq!(
            render_inline_latex("\\alpha + \\beta \\leq \\infty"),
            "α + β ≤ ∞"
        );
        assert_eq!(render_inline_latex("\\frac{1}{2} + \\sqrt{\\pi}"), "½ + √π");
        assert_eq!(render_inline_latex("x_1 + x_2"), "x₁ + x₂");
    }

    #[test]
    fn adversarial_non_ascii_and_deep_nesting_never_panic_or_overflow() {
        // Non-ASCII character immediately after backslash must not slice mid-codepoint.
        assert_eq!(render_inline_latex("\\é + \\α + \\🔥"), "é + α + 🔥");
        // Deep unbraced command recursion must terminate cleanly within MAX_MATH_DEPTH.
        let deep_sqrt = "\\sqrt".repeat(4000) + "x";
        let _ = render_inline_latex(&deep_sqrt);
        let deep_frac = "\\frac".repeat(4000) + "a b";
        let _ = render_inline_latex(&deep_frac);
        let deep_braces = "{".repeat(4000) + "x" + &"}".repeat(4000);
        let _ = render_inline_latex(&deep_braces);
    }
}
