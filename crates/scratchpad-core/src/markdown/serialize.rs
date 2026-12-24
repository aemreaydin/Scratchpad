use super::parse_block::{
    parse_checklist_prefix, parse_code_fence, parse_code_fence_with_offset,
    parse_footnote_def_prefix, parse_numbered_prefix,
};
use crate::model::{Block, BlockKind, FootnoteRef, InlineMarks, InlineSpan, MAX_LIST_INDENT};

/// Serializes blocks into canonical LF-only CommonMark/GFM Markdown.
pub fn to_markdown(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut list_counters = [0usize; (MAX_LIST_INDENT as usize) + 1];

    let mut idx = 0;
    while idx < blocks.len() {
        if idx > 0 {
            out.push('\n');
        }
        let block = &blocks[idx];
        match &block.kind {
            BlockKind::CodeBlock { language } => {
                list_counters.fill(0);
                let start = idx;
                let lang = language.clone();
                while idx < blocks.len() {
                    match &blocks[idx].kind {
                        BlockKind::CodeBlock { language: l } if *l == lang => idx += 1,
                        _ => break,
                    }
                }
                let fence_ch = if lang.as_deref().is_some_and(|l| l.contains('`')) {
                    '~'
                } else {
                    '`'
                };
                let max_fence = blocks[start..idx]
                    .iter()
                    .map(|b| max_consecutive_char(&b.text, fence_ch))
                    .max()
                    .unwrap_or(0);
                let fence_len = max_fence.saturating_add(1).max(3);
                for _ in 0..fence_len {
                    out.push(fence_ch);
                }
                if let Some(ref l) = lang {
                    out.push_str(l);
                }
                for b in &blocks[start..idx] {
                    out.push('\n');
                    out.push_str(&b.text);
                }
                out.push('\n');
                for _ in 0..fence_len {
                    out.push(fence_ch);
                }
                continue;
            }
            BlockKind::NumberedList { indent } => {
                let indent = *indent;
                let level = (indent as usize).min(MAX_LIST_INDENT as usize);
                for c in &mut list_counters[(level + 1)..] {
                    *c = 0;
                }
                list_counters[level] += 1;
                for _ in 0..level {
                    out.push_str("  ");
                }
                out.push_str(&format!("{}. ", list_counters[level]));
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::BulletList { indent } => {
                let indent = *indent;
                list_counters.fill(0);
                let level = (indent as usize).min(MAX_LIST_INDENT as usize);
                for _ in 0..level {
                    out.push_str("  ");
                }
                out.push_str("- ");
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::Checklist { indent, checked } => {
                let (indent, checked) = (*indent, *checked);
                list_counters.fill(0);
                let level = (indent as usize).min(MAX_LIST_INDENT as usize);
                for _ in 0..level {
                    out.push_str("  ");
                }
                if checked {
                    out.push_str("- [x] ");
                } else {
                    out.push_str("- [ ] ");
                }
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::Heading(level) => {
                let level = *level;
                list_counters.fill(0);
                let lvl = level.clamp(1, 3);
                for _ in 0..lvl {
                    out.push('#');
                }
                out.push(' ');
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::Blockquote => {
                list_counters.fill(0);
                out.push_str("> ");
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::DefinitionDesc => {
                list_counters.fill(0);
                out.push_str(": ");
                serialize_inline_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
            BlockKind::FootnoteDef { id } => {
                list_counters.fill(0);
                out.push_str("[^");
                out.push_str(id);
                out.push_str("]:");
                if !block.text.is_empty() {
                    out.push(' ');
                    serialize_inline_with_footnotes(
                        &block.text,
                        &block.spans,
                        &block.footnote_refs,
                        &mut out,
                    );
                }
            }
            BlockKind::HorizontalRule => {
                list_counters.fill(0);
                out.push_str("---");
            }
            BlockKind::Paragraph => {
                list_counters.fill(0);
                serialize_paragraph_text_with_footnotes(
                    &block.text,
                    &block.spans,
                    &block.footnote_refs,
                    &mut out,
                );
            }
        }
        idx += 1;
    }
    out
}

pub fn to_plain_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        match &block.kind {
            BlockKind::HorizontalRule => out.push_str("---"),
            BlockKind::Checklist { checked, .. } => {
                out.push_str(if *checked { "[x] " } else { "[ ] " });
                out.push_str(&block.text);
            }
            BlockKind::FootnoteDef { id } => {
                out.push('[');
                out.push_str(id);
                out.push_str("]: ");
                out.push_str(&block.text);
            }
            _ => out.push_str(&block.text),
        }
    }
    out
}

fn serialize_paragraph_text_with_footnotes(
    text: &str,
    spans: &[InlineSpan],
    footnote_refs: &[FootnoteRef],
    out: &mut String,
) {
    // Emit a single leading `\` for unclosed opening code fences instead of escaping every
    // fence delimiter, matching `parse_line` and CommonMark while keeping round-trips lossless.
    if spans.is_empty()
        && footnote_refs.is_empty()
        && let Some((leading_spaces, ch, fence_len, _)) = parse_code_fence_with_offset(text)
    {
        let fence_end = leading_spaces + fence_len;
        let rest = &text[fence_end..];
        if !rest.contains(ch) {
            out.push('\\');
            out.push_str(&text[..fence_end]);
            escape_inline_text(rest, out);
            return;
        }
    }
    let mut rendered = String::with_capacity(text.len() + 8);
    serialize_inline_with_footnotes(text, spans, footnote_refs, &mut rendered);
    if let Some((id, _)) = parse_footnote_def_prefix(&rendered) {
        let colon_pos = 2 + id.len() + 1;
        rendered.insert(colon_pos, '\\');
    }
    // Shift any line matching `\*(block_prefix)` up by one backslash so `parse_line` inverts it bijectively.
    if needs_leading_block_escape(&rendered) {
        out.push('\\');
    }
    out.push_str(&rendered);
}

pub(super) fn needs_leading_block_escape(text: &str) -> bool {
    looks_like_block_prefix(text.trim_start_matches('\\'))
}

fn looks_like_block_prefix(text: &str) -> bool {
    let trimmed = text.trim_start_matches(' ');
    text == "---"
        || text.starts_with("# ")
        || text.starts_with("## ")
        || text.starts_with("### ")
        || text.starts_with("> ")
        || text.starts_with(": ")
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || parse_checklist_prefix(trimmed).is_some()
        || parse_numbered_prefix(trimmed).is_some()
        || parse_code_fence(text).is_some()
}

fn max_consecutive_char(s: &str, target: char) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    for ch in s.chars() {
        if ch == target {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

pub fn serialize_inline_with_footnotes(
    text: &str,
    spans: &[InlineSpan],
    footnote_refs: &[FootnoteRef],
    out: &mut String,
) {
    if footnote_refs.is_empty() {
        serialize_inline_plain(text, spans, out);
        return;
    }
    let mut cursor = 0usize;
    let mut span_ix = 0usize;
    for r in footnote_refs {
        if r.range.start > cursor {
            let sub_text = &text[cursor..r.range.start];
            let mut sub_spans = Vec::new();
            while span_ix < spans.len() && spans[span_ix].range.end <= cursor {
                span_ix += 1;
            }
            let mut scan = span_ix;
            while scan < spans.len() && spans[scan].range.start < r.range.start {
                let sp = &spans[scan];
                let s = sp.range.start.max(cursor);
                let e = sp.range.end.min(r.range.start);
                if s < e {
                    sub_spans.push(InlineSpan {
                        range: (s - cursor)..(e - cursor),
                        marks: sp.marks,
                        link: sp.link.clone(),
                    });
                }
                scan += 1;
            }
            serialize_inline_plain(sub_text, &sub_spans, out);
        }
        out.push_str("[^");
        out.push_str(&r.id);
        out.push(']');
        cursor = r.range.end;
    }
    if cursor < text.len() {
        let sub_text = &text[cursor..];
        let mut sub_spans = Vec::new();
        while span_ix < spans.len() && spans[span_ix].range.end <= cursor {
            span_ix += 1;
        }
        for sp in &spans[span_ix..] {
            let s = sp.range.start.max(cursor);
            let e = sp.range.end;
            if s < e {
                sub_spans.push(InlineSpan {
                    range: (s - cursor)..(e - cursor),
                    marks: sp.marks,
                    link: sp.link.clone(),
                });
            }
        }
        serialize_inline_plain(sub_text, &sub_spans, out);
    }
}

fn serialize_inline_plain(text: &str, spans: &[InlineSpan], out: &mut String) {
    // Expand into contiguous segments covering 0..text.len() so shared marks nest cleanly.
    let mut segs: Vec<(std::ops::Range<usize>, InlineMarks, Option<&str>)> = Vec::new();
    let mut cursor = 0;
    for span in spans {
        if span.range.start > cursor {
            segs.push((cursor..span.range.start, InlineMarks::NONE, None));
        }
        segs.push((span.range.clone(), span.marks, span.link.as_deref()));
        cursor = span.range.end;
    }
    if cursor < text.len() {
        segs.push((cursor..text.len(), InlineMarks::NONE, None));
    }

    let mut i = 0;
    while i < segs.len() {
        if segs[i].1.contains(InlineMarks::CODE) {
            write_code_span(&text[segs[i].0.clone()], out);
            i += 1;
            continue;
        }
        if let Some(url) = segs[i].2 {
            let start = i;
            while i < segs.len() && segs[i].2 == Some(url) && !segs[i].1.contains(InlineMarks::CODE)
            {
                i += 1;
            }
            out.push('[');
            serialize_marks_layer(text, &segs[start..i], 0, out);
            out.push_str("](");
            escape_url(url, out);
            out.push(')');
            continue;
        }
        let start = i;
        while i < segs.len() && segs[i].2.is_none() && !segs[i].1.contains(InlineMarks::CODE) {
            i += 1;
        }
        serialize_marks_layer(text, &segs[start..i], 0, out);
    }
}

fn serialize_marks_layer(
    text: &str,
    segs: &[(std::ops::Range<usize>, InlineMarks, Option<&str>)],
    layer: usize,
    out: &mut String,
) {
    const LAYERS: [(InlineMarks, &str); 6] = [
        (InlineMarks::BOLD, "**"),
        (InlineMarks::ITALIC, "*"),
        (InlineMarks::STRIKETHROUGH, "~~"),
        (InlineMarks::HIGHLIGHT, "=="),
        (InlineMarks::SUBSCRIPT, "~"),
        (InlineMarks::SUPERSCRIPT, "^"),
    ];
    if layer >= LAYERS.len() {
        for (range, _, _) in segs {
            escape_inline_text(&text[range.clone()], out);
        }
        return;
    }
    let (mark, delim) = LAYERS[layer];
    let mut i = 0;
    while i < segs.len() {
        if segs[i].1.contains(mark) {
            let start = i;
            while i < segs.len() && segs[i].1.contains(mark) {
                i += 1;
            }
            out.push_str(delim);
            serialize_marks_layer(text, &segs[start..i], layer + 1, out);
            out.push_str(delim);
        } else {
            let start = i;
            while i < segs.len() && !segs[i].1.contains(mark) {
                i += 1;
            }
            serialize_marks_layer(text, &segs[start..i], layer + 1, out);
        }
    }
}

fn write_code_span(seg: &str, out: &mut String) {
    let mut max_ticks = 0usize;
    let mut cur = 0usize;
    for b in seg.bytes() {
        if b == b'`' {
            cur += 1;
            max_ticks = max_ticks.max(cur);
        } else {
            cur = 0;
        }
    }
    let delim_len = max_ticks + 1;
    for _ in 0..delim_len {
        out.push('`');
    }
    let needs_pad = seg.starts_with('`')
        || seg.ends_with('`')
        || seg.starts_with(' ') && seg.ends_with(' ') && !seg.trim().is_empty();
    if needs_pad {
        out.push(' ');
    }
    out.push_str(seg);
    if needs_pad {
        out.push(' ');
    }
    for _ in 0..delim_len {
        out.push('`');
    }
}

fn escape_inline_text(s: &str, out: &mut String) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = s[i..].chars().next().unwrap();
        let next_pos = i + ch.len_utf8();
        match ch {
            '\\' | '*' | '~' | '`' | '[' | ']' | '<' | '^' => {
                out.push('\\');
                out.push(ch);
            }
            '=' => {
                // Escape '=' if part of a "==" run OR at the start/end of a segment,
                // keeping interior single "a = b" unescaped while preventing delimiter merging.
                let is_boundary = i == 0 || next_pos == bytes.len();
                let is_double = (i > 0 && bytes[i - 1] == b'=')
                    || (next_pos < bytes.len() && bytes[next_pos] == b'=');
                if is_boundary || is_double {
                    out.push('\\');
                }
                out.push('=');
            }
            _ => out.push(ch),
        }
        i = next_pos;
    }
}

fn escape_url(url: &str, out: &mut String) {
    for ch in url.chars() {
        match ch {
            '\\' | ')' | '(' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
}
