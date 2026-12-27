use super::EditorTypography;
use crate::syntax::{HighlightToken, TokenSpan};
use crate::theme::{Theme, as_hsla};
use gpui_kit::{
    Font, FontStyle, FontWeight, SharedString, StrikethroughStyle, TextRun, UnderlineStyle, px,
};
use scratchpad_core::{Block, BlockKind, InlineMarks, MatchSpan};
use std::ops::Range;
use std::sync::Arc;

pub(super) fn is_list_block(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::BulletList { .. } | BlockKind::NumberedList { .. } | BlockKind::Checklist { .. }
    )
}

pub(super) fn is_definition_term(blocks: &[Block], idx: usize) -> bool {
    blocks
        .get(idx)
        .is_some_and(|b| b.kind == BlockKind::Paragraph && !b.text.is_empty())
        && blocks
            .get(idx + 1)
            .is_some_and(|next| next.kind == BlockKind::DefinitionDesc)
}

pub(super) fn block_transition_gap(prev: &BlockKind, curr: &BlockKind) -> f32 {
    if matches!(prev, BlockKind::Heading(_)) || matches!(curr, BlockKind::Heading(_)) {
        return 0.0;
    }
    if *prev == BlockKind::DefinitionDesc && *curr == BlockKind::DefinitionDesc {
        return 0.0;
    }
    if *prev == BlockKind::DefinitionDesc {
        return 4.0;
    }
    let prev_list = is_list_block(prev);
    let curr_list = is_list_block(curr);
    let prev_quote = matches!(prev, BlockKind::Blockquote { .. });
    let curr_quote = matches!(curr, BlockKind::Blockquote { .. });
    if (prev_list && curr_list) || (prev_quote && curr_quote) {
        return 0.0;
    }
    if prev_quote {
        8.0
    } else if prev_list {
        6.0
    } else if curr_list || curr_quote {
        4.0
    } else {
        0.0
    }
}

pub(super) fn block_metrics(
    kind: &BlockKind,
    typo: &EditorTypography,
) -> (f32, f32, f32, f32, FontWeight, f32) {
    let body = typo.font_size;
    let body_lh = typo.body_line_height();
    let bw = typo.base_weight();
    let hw = typo.heading_weight();
    match *kind {
        BlockKind::Heading(1) => {
            let sz = (body * 1.43).round();
            (sz, (sz * 1.30).round().max(body_lh), 12.0, 6.0, hw, 0.0)
        }
        BlockKind::Heading(2) => {
            let sz = (body * 1.21).round();
            (sz, (sz * 1.35).round().max(body_lh), 10.0, 4.0, hw, 0.0)
        }
        BlockKind::Heading(3) => {
            let sz = (body * 1.07).round();
            (sz, (sz * 1.40).round().max(body_lh), 8.0, 2.0, hw, 0.0)
        }
        BlockKind::Heading(4) => (body, body_lh, 6.0, 2.0, hw, 0.0),
        BlockKind::Heading(5) => {
            let sz = (body * 0.93).round().max(11.0);
            (sz, (sz * 1.45).round().max(body_lh), 5.0, 2.0, hw, 0.0)
        }
        BlockKind::Heading(_) => {
            let sz = (body * 0.86).round().max(10.0);
            (sz, (sz * 1.45).round().max(body_lh), 4.0, 2.0, hw, 0.0)
        }
        BlockKind::BulletList { indent } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 20.0)
        }
        BlockKind::NumberedList { indent } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 24.0)
        }
        BlockKind::Checklist { indent, .. } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 24.0)
        }
        BlockKind::Blockquote { depth } => (body, body_lh, 2.0, 2.0, bw, depth as f32 * 12.0 + 3.0),
        BlockKind::Callout { .. } => (body, body_lh, 4.0, 4.0, bw, 16.0),
        BlockKind::DefinitionDesc => (body, body_lh, 1.0, 4.0, bw, 20.0),
        BlockKind::FootnoteDef { .. } | BlockKind::FootnoteCont { .. } => {
            (body, body_lh, 1.0, 4.0, bw, 28.0)
        }
        BlockKind::LinkRefDef { .. } => (body, body_lh, 1.0, 3.0, bw, 28.0),
        BlockKind::CodeBlock { .. } | BlockKind::MathBlock | BlockKind::HtmlBlock => {
            let sz = (body * 0.90).round().max(11.0);
            (sz, (sz * 1.45).round(), 10.0, 10.0, bw, 10.0)
        }
        BlockKind::TableRow { is_header, .. } => (
            body,
            body_lh,
            0.0,
            0.0,
            if is_header { hw } else { bw },
            8.0,
        ),
        BlockKind::HorizontalRule => (body, (body_lh * 0.82).round(), 6.0, 6.0, bw, 0.0),
        BlockKind::Paragraph => (body, body_lh, 2.0, 6.0, bw, 0.0),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_block_runs(
    block: &Block,
    base_font: &Font,
    mono_font: &Font,
    base_weight: FontWeight,
    theme: &Theme,
    marked_range: Option<&Range<usize>>,
    find_matches: &[MatchSpan],
    active_find_idx: usize,
    block_idx: usize,
    syntax_tokens: &[TokenSpan],
) -> (SharedString, Vec<TextRun>) {
    let text = SharedString::from(block.text.clone());
    if text.is_empty() {
        return (text, Vec::new());
    }

    let is_code_block = matches!(block.kind, BlockKind::CodeBlock { .. });
    let is_math_block = block.kind == BlockKind::MathBlock;
    let is_html_block = block.kind == BlockKind::HtmlBlock;
    let is_link_ref_def = matches!(block.kind, BlockKind::LinkRefDef { .. });
    let is_raw_block = block.kind.is_raw_text();
    let is_h6 = block.kind == BlockKind::Heading(6);
    let block_matches: Vec<(usize, Range<usize>)> = if find_matches.is_empty() {
        Vec::new()
    } else {
        find_matches
            .iter()
            .enumerate()
            .filter(|(_, m)| m.block == block_idx)
            .map(|(m_idx, m)| {
                (
                    m_idx,
                    m.range.start.min(text.len())..m.range.end.min(text.len()),
                )
            })
            .collect()
    };
    let mut cuts = Vec::with_capacity(
        2 + block.spans.len() * 2
            + block.footnote_refs.len() * 2
            + block.images.len() * 2
            + if is_code_block {
                syntax_tokens.len() * 2
            } else {
                0
            }
            + block_matches.len() * 2,
    );
    cuts.push(0usize);
    cuts.push(text.len());
    for s in &block.spans {
        cuts.push(s.range.start);
        cuts.push(s.range.end);
    }
    for r in &block.footnote_refs {
        cuts.push(r.range.start.min(text.len()));
        cuts.push(r.range.end.min(text.len()));
    }
    for img in &block.images {
        cuts.push(img.range.start.min(text.len()));
        cuts.push(img.range.end.min(text.len()));
    }
    if is_code_block {
        for tok in syntax_tokens {
            cuts.push(tok.start.min(text.len()));
            cuts.push(tok.end.min(text.len()));
        }
    }
    if let Some(mr) = marked_range {
        cuts.push(mr.start.min(text.len()));
        cuts.push(mr.end.min(text.len()));
    }
    for (_, r) in &block_matches {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.sort_unstable();
    cuts.dedup();

    let is_checked = matches!(block.kind, BlockKind::Checklist { checked: true, .. });
    let is_quote = matches!(block.kind, BlockKind::Blockquote { .. });
    let mut span_ix = 0usize;
    let mut fn_ix = 0usize;
    let mut img_ix = 0usize;
    let mut tok_ix = 0usize;
    let mut match_ix = 0usize;

    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        let span = if is_raw_block {
            None
        } else {
            while span_ix < block.spans.len() && block.spans[span_ix].range.end <= s {
                span_ix += 1;
            }
            block
                .spans
                .get(span_ix)
                .filter(|sp| sp.range.start <= s && sp.range.end >= e)
        };
        let is_footnote_ref = if is_raw_block {
            false
        } else {
            while fn_ix < block.footnote_refs.len() && block.footnote_refs[fn_ix].range.end <= s {
                fn_ix += 1;
            }
            block
                .footnote_refs
                .get(fn_ix)
                .is_some_and(|r| r.range.start <= s && r.range.end >= e)
        };
        let image_atom = if is_raw_block {
            None
        } else {
            while img_ix < block.images.len() && block.images[img_ix].range.end <= s {
                img_ix += 1;
            }
            block
                .images
                .get(img_ix)
                .filter(|img| img.range.start <= s && img.range.end >= e)
        };
        let marks = span.map_or(InlineMarks::NONE, |sp| sp.marks);
        let has_link = !is_raw_block && span.is_some_and(|sp| sp.link.is_some());
        let has_highlight = !is_raw_block && marks.contains(InlineMarks::HIGHLIGHT);
        let is_marked = marked_range.is_some_and(|mr| s >= mr.start && e <= mr.end);

        let syntax_tok = if is_code_block {
            while tok_ix < syntax_tokens.len() && syntax_tokens[tok_ix].end <= s {
                tok_ix += 1;
            }
            syntax_tokens
                .get(tok_ix)
                .filter(|t| t.start <= s && t.end >= e)
                .map_or(HighlightToken::Plain, |t| t.token)
        } else {
            HighlightToken::Plain
        };

        let mut font = if is_code_block || is_math_block || is_html_block || marks.is_exclusive() {
            mono_font.clone()
        } else {
            base_font.clone()
        };
        font.weight = if marks.contains(InlineMarks::BOLD) {
            FontWeight((base_weight.0 + 200.0).clamp(700.0, 900.0))
        } else {
            base_weight
        };
        font.style = if marks.contains(InlineMarks::ITALIC)
            || marks.contains(InlineMarks::MATH)
            || is_math_block
        {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        if !is_raw_block {
            if is_footnote_ref || marks.contains(InlineMarks::SUPERSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("sups".to_owned(), 1)]));
            } else if marks.contains(InlineMarks::SUBSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("subs".to_owned(), 1)]));
            }
        }

        // Foreground precedence:
        // find_active_text > find_match_text > highlight_text > text_checked > link_color
        // > text_muted (quote/h6/html) > text_primary (code blocks use syntax palette).
        let mut color = if is_code_block {
            theme.syntax.color_for(syntax_tok, theme.text_primary)
        } else if is_html_block || marks.contains(InlineMarks::RAW_HTML) || is_h6 {
            theme.text_muted
        } else if is_link_ref_def {
            theme.link_color
        } else if has_highlight {
            theme.highlight_text
        } else if is_checked {
            theme.text_checked
        } else if has_link
            || is_footnote_ref
            || image_atom
                .is_some_and(|im| im.url.starts_with("https://") || im.url.starts_with("http://"))
        {
            theme.link_color
        } else if image_atom.is_some() || is_quote {
            theme.text_muted
        } else {
            theme.text_primary
        };

        // Pass 3: only find match highlights stay in `TextRun.background_color`.
        // Inline `code_bg` and `highlight_bg` are painted in Pass 1 below `selection_bg`.
        let mut bg = None;

        while match_ix < block_matches.len() && block_matches[match_ix].1.end <= s {
            match_ix += 1;
        }
        if let Some((m_idx, mr)) = block_matches.get(match_ix)
            && s >= mr.start
            && e <= mr.end
        {
            if *m_idx == active_find_idx {
                bg = Some(as_hsla(theme.find_active_bg));
                color = theme.find_active_text;
            } else {
                bg = Some(as_hsla(theme.find_match_bg));
                color = theme.find_match_text;
            }
        }

        let underline = if is_marked || has_link {
            Some(UnderlineStyle {
                color: Some(as_hsla(if is_checked {
                    theme.text_checked
                } else if has_link {
                    color
                } else {
                    theme.accent
                })),
                thickness: px(1.0),
                wavy: false,
            })
        } else {
            None
        };

        let strikethrough = if marks.contains(InlineMarks::STRIKETHROUGH) || is_checked {
            Some(StrikethroughStyle {
                color: Some(as_hsla(color)),
                thickness: px(1.0),
            })
        } else {
            None
        };

        runs.push(TextRun {
            len: e - s,
            font,
            color: as_hsla(color),
            background_color: bg,
            underline,
            strikethrough,
        });
    }

    (text, runs)
}

/// Builds a lightweight single-cell `Block` view for a `TableRow` cell byte range,
/// shifting inline spans, atoms, IME marked range, and find matches into cell-local coordinates.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_table_cell_runs(
    block: &Block,
    cell_range: Range<usize>,
    base_font: &Font,
    mono_font: &Font,
    base_weight: FontWeight,
    theme: &Theme,
    marked_range: Option<&Range<usize>>,
    find_matches: &[MatchSpan],
    active_find_idx: usize,
    block_idx: usize,
) -> (SharedString, Vec<TextRun>) {
    let cs = cell_range.start;
    let ce = cell_range.end;
    if cs >= ce {
        return (SharedString::default(), Vec::new());
    }
    let mut cell_block = Block::new(BlockKind::Paragraph, &block.text[cs..ce]);
    for sp in &block.spans {
        let s = sp.range.start.max(cs);
        let e = sp.range.end.min(ce);
        if s < e {
            let mut copy = sp.clone();
            copy.range = (s - cs)..(e - cs);
            cell_block.spans.push(copy);
        }
    }
    for r in &block.footnote_refs {
        if r.range.start >= cs && r.range.end <= ce {
            let mut copy = r.clone();
            copy.range = (r.range.start - cs)..(r.range.end - cs);
            cell_block.footnote_refs.push(copy);
        }
    }
    for img in &block.images {
        if img.range.start >= cs && img.range.end <= ce {
            let mut copy = img.clone();
            copy.range = (img.range.start - cs)..(img.range.end - cs);
            cell_block.images.push(copy);
        }
    }
    for em in &block.emojis {
        if em.range.start >= cs && em.range.end <= ce {
            let mut copy = em.clone();
            copy.range = (em.range.start - cs)..(em.range.end - cs);
            cell_block.emojis.push(copy);
        }
    }
    let cell_marked = marked_range.and_then(|mr| {
        let s = mr.start.max(cs);
        let e = mr.end.min(ce);
        (s < e).then(|| (s - cs)..(e - cs))
    });
    let mut cell_matches = Vec::new();
    let mut mapped_active = usize::MAX;
    for (m_idx, m) in find_matches.iter().enumerate() {
        if m.block == block_idx {
            let s = m.range.start.max(cs);
            let e = m.range.end.min(ce);
            if s < e {
                if m_idx == active_find_idx {
                    mapped_active = cell_matches.len();
                }
                cell_matches.push(MatchSpan {
                    block: block_idx,
                    range: (s - cs)..(e - cs),
                });
            }
        }
    }
    build_block_runs(
        &cell_block,
        base_font,
        mono_font,
        base_weight,
        theme,
        cell_marked.as_ref(),
        &cell_matches,
        mapped_active,
        block_idx,
        &[],
    )
}

/// Returns a display-only copy of `block` with inline `InlineMarks::MATH` spans rendered
/// to Unicode math typography plus `(doc_range, display_range)` pairs for bidirectional
/// byte-offset translation, for blocks that do not currently contain the caret/selection.
#[allow(clippy::type_complexity)]
pub(super) fn render_block_inline_math(
    block: &Block,
) -> Option<(Block, Vec<(Range<usize>, Range<usize>)>)> {
    if block.kind.is_raw_text()
        || !block
            .spans
            .iter()
            .any(|sp| sp.marks.contains(InlineMarks::MATH))
    {
        return None;
    }
    let mut out_text = String::with_capacity(block.text.len());
    // `(doc_start, doc_end, cumulative_delta_after_end)`
    let mut offset_map: Vec<(usize, usize, isize)> = Vec::new();
    let mut range_pairs: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut cursor = 0usize;
    let mut delta = 0isize;

    for sp in &block.spans {
        if !sp.marks.contains(InlineMarks::MATH) {
            continue;
        }
        if sp.range.start > cursor {
            out_text.push_str(&block.text[cursor..sp.range.start]);
        }
        let disp_start = out_text.len();
        let rendered = super::math_render::render_inline_latex(&block.text[sp.range.clone()]);
        let old_len = sp.range.end - sp.range.start;
        let new_len = rendered.len();
        out_text.push_str(&rendered);
        let disp_end = out_text.len();
        delta += new_len as isize - old_len as isize;
        offset_map.push((sp.range.start, sp.range.end, delta));
        range_pairs.push((sp.range.clone(), disp_start..disp_end));
        cursor = sp.range.end;
    }
    if cursor < block.text.len() {
        out_text.push_str(&block.text[cursor..]);
    }

    let out_len = out_text.len() as isize;
    // O(log M) binary search: any position at or after a math span's `me` receives its cumulative delta.
    let remap = |pos: usize| -> usize {
        let idx = offset_map.partition_point(|&(_, me, _)| me <= pos);
        let d = if idx > 0 { offset_map[idx - 1].2 } else { 0 };
        (pos as isize + d).clamp(0, out_len) as usize
    };

    let mut rendered_block = Block::new(block.kind.clone(), out_text);
    rendered_block.hard_break = block.hard_break;
    for sp in &block.spans {
        let mut copy = sp.clone();
        copy.range = remap(sp.range.start)..remap(sp.range.end);
        if copy.range.start < copy.range.end {
            rendered_block.spans.push(copy);
        }
    }
    for r in &block.footnote_refs {
        let mut copy = r.clone();
        copy.range = remap(r.range.start)..remap(r.range.end);
        rendered_block.footnote_refs.push(copy);
    }
    for img in &block.images {
        let mut copy = img.clone();
        copy.range = remap(img.range.start)..remap(img.range.end);
        rendered_block.images.push(copy);
    }
    for em in &block.emojis {
        let mut copy = em.clone();
        copy.range = remap(em.range.start)..remap(em.range.end);
        rendered_block.emojis.push(copy);
    }
    Some((rendered_block, range_pairs))
}
