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
    let prev_quote = *prev == BlockKind::Blockquote;
    let curr_quote = *curr == BlockKind::Blockquote;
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
        BlockKind::Heading(_) => {
            let sz = (body * 1.07).round();
            (sz, (sz * 1.40).round().max(body_lh), 8.0, 2.0, hw, 0.0)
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
        BlockKind::Blockquote => (body, body_lh, 2.0, 2.0, bw, 15.0),
        BlockKind::DefinitionDesc => (body, body_lh, 1.0, 4.0, bw, 20.0),
        BlockKind::FootnoteDef { .. } => (body, body_lh, 1.0, 4.0, bw, 28.0),
        BlockKind::CodeBlock { .. } => {
            let sz = (body * 0.90).round().max(11.0);
            (sz, (sz * 1.45).round(), 10.0, 10.0, bw, 10.0)
        }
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
    let is_quote = block.kind == BlockKind::Blockquote;
    let mut span_ix = 0usize;
    let mut fn_ix = 0usize;
    let mut tok_ix = 0usize;
    let mut match_ix = 0usize;

    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        let span = if is_code_block {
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
        let is_footnote_ref = if is_code_block {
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
        let marks = span.map_or(InlineMarks::NONE, |sp| sp.marks);
        let has_link = !is_code_block && span.is_some_and(|sp| sp.link.is_some());
        let has_highlight = !is_code_block && marks.contains(InlineMarks::HIGHLIGHT);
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

        let mut font = if is_code_block || marks.contains(InlineMarks::CODE) {
            mono_font.clone()
        } else {
            base_font.clone()
        };
        font.weight = if marks.contains(InlineMarks::BOLD) {
            FontWeight((base_weight.0 + 200.0).clamp(700.0, 900.0))
        } else {
            base_weight
        };
        font.style = if marks.contains(InlineMarks::ITALIC) {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        if !is_code_block {
            if is_footnote_ref || marks.contains(InlineMarks::SUPERSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("sups".to_owned(), 1)]));
            } else if marks.contains(InlineMarks::SUBSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("subs".to_owned(), 1)]));
            }
        }

        // Foreground precedence:
        // find_active_text > find_match_text > highlight_text > text_checked > link_color
        // > text_muted (quote) > text_primary (code blocks use syntax palette).
        let mut color = if is_code_block {
            theme.syntax.color_for(syntax_tok, theme.text_primary)
        } else if has_highlight {
            theme.highlight_text
        } else if is_checked {
            theme.text_checked
        } else if has_link || is_footnote_ref {
            theme.link_color
        } else if is_quote {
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
