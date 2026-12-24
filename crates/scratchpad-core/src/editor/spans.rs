use crate::model::{Block, BlockKind, InlineMarks, InlineSpan};
use std::ops::Range;

/// Iteratively trims trailing sentence punctuation and unmatched closing parens per GFM §6.9.1 in O(n).
pub(crate) fn trim_autolink_trailing_punct(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    let opens = bytes.iter().filter(|&&b| b == b'(').count();
    let mut closes = bytes.iter().filter(|&&b| b == b')').count();
    while end > 0 {
        match bytes[end - 1] {
            b'.' | b',' | b';' | b':' | b'!' | b'?' => {
                end -= 1;
            }
            b')' if closes > opens => {
                closes -= 1;
                end -= 1;
            }
            _ => break,
        }
    }
    &s[..end]
}

pub fn is_safe_url(url: &str) -> bool {
    if url.is_empty()
        || url.len() > crate::MAX_URL_BYTES
        || url.chars().any(|c| {
            c == '\0'
                || c == '\\'
                || c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
    {
        return false;
    }
    for prefix in ["https://", "http://", "mailto:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return !rest.is_empty();
        }
    }
    false
}

pub(super) fn block_range_fully_has_mark(
    block: &Block,
    seg_start: usize,
    seg_end: usize,
    mark: InlineMarks,
) -> bool {
    if seg_start >= seg_end {
        return false;
    }
    let mut covered = seg_start;
    for span in &block.spans {
        if span.range.end <= covered {
            continue;
        }
        if span.range.start > covered || !span.marks.contains(mark) {
            return false;
        }
        covered = span.range.end.min(seg_end);
        if covered >= seg_end {
            return true;
        }
    }
    covered >= seg_end
}

pub(super) fn enclosing_link_range(block: &Block, offset: usize) -> Option<Range<usize>> {
    let seed_idx = block
        .spans
        .iter()
        .position(|sp| sp.link.is_some() && offset > sp.range.start && offset < sp.range.end)
        .or_else(|| {
            block.spans.iter().position(|sp| {
                sp.link.is_some() && offset >= sp.range.start && offset < sp.range.end
            })
        })
        .or_else(|| {
            block
                .spans
                .iter()
                .position(|sp| sp.link.is_some() && sp.range.end == offset)
        })?;
    let url = block.spans[seed_idx].link.as_deref()?;
    let mut start = block.spans[seed_idx].range.start;
    let mut end = block.spans[seed_idx].range.end;

    let mut left = seed_idx;
    while left > 0 {
        let prev = &block.spans[left - 1];
        if prev.range.end == start && prev.link.as_deref() == Some(url) {
            start = prev.range.start;
            left -= 1;
        } else {
            break;
        }
    }
    let mut right = seed_idx + 1;
    while right < block.spans.len() {
        let next = &block.spans[right];
        if next.range.start == end && next.link.as_deref() == Some(url) {
            end = next.range.end;
            right += 1;
        } else {
            break;
        }
    }
    Some(start..end)
}

pub(super) fn autolink_block_bare_urls(block: &mut Block) {
    if matches!(block.kind, BlockKind::CodeBlock { .. }) || block.kind == BlockKind::HorizontalRule
    {
        return;
    }
    let mut ranges_to_link: Vec<(Range<usize>, String)> = Vec::new();
    let mut idx = 0usize;
    let bytes = block.text.as_bytes();
    while idx < bytes.len() {
        let ch = block.text[idx..].chars().next().unwrap();
        if ch.is_whitespace() {
            idx += ch.len_utf8();
            continue;
        }
        let tok_start = idx;
        while idx < bytes.len() {
            let c = block.text[idx..].chars().next().unwrap();
            if c.is_whitespace() {
                break;
            }
            idx += c.len_utf8();
        }
        let raw_token = &block.text[tok_start..idx];
        let trimmed = trim_autolink_trailing_punct(raw_token);
        if trimmed.is_empty() || !is_safe_url(trimmed) {
            continue;
        }
        let url_end = tok_start + trimmed.len();
        let blocked = block.has_footnote_ref_overlapping(tok_start..url_end)
            || block.spans.iter().any(|sp| {
                sp.range.start < url_end
                    && sp.range.end > tok_start
                    && (sp.marks.contains(InlineMarks::CODE) || sp.link.is_some())
            });
        if !blocked {
            ranges_to_link.push((tok_start..url_end, trimmed.to_owned()));
        }
    }
    if ranges_to_link.is_empty() {
        return;
    }
    for (r, url) in ranges_to_link {
        block.spans.push(InlineSpan {
            range: r,
            marks: InlineMarks::NONE,
            link: Some(url),
        });
    }
    block.normalize_spans();
}

pub(super) fn same_block_family(a: &BlockKind, b: &BlockKind) -> bool {
    match (a, b) {
        (BlockKind::Paragraph, BlockKind::Paragraph)
        | (BlockKind::Blockquote, BlockKind::Blockquote)
        | (BlockKind::DefinitionDesc, BlockKind::DefinitionDesc)
        | (BlockKind::HorizontalRule, BlockKind::HorizontalRule)
        | (BlockKind::BulletList { .. }, BlockKind::BulletList { .. })
        | (BlockKind::NumberedList { .. }, BlockKind::NumberedList { .. })
        | (BlockKind::Checklist { .. }, BlockKind::Checklist { .. }) => true,
        (BlockKind::Heading(x), BlockKind::Heading(y)) => x == y,
        (BlockKind::FootnoteDef { id: x }, BlockKind::FootnoteDef { id: y }) => x == y,
        (BlockKind::CodeBlock { .. }, BlockKind::CodeBlock { .. }) => true,
        _ => false,
    }
}

pub(super) fn apply_mark_to_block_range(
    block: &mut Block,
    range: Range<usize>,
    mark: InlineMarks,
    enable: bool,
) {
    let mut boundaries = vec![range.start, range.end];
    for s in &block.spans {
        boundaries.push(s.range.start);
        boundaries.push(s.range.end);
    }
    if enable && mark == InlineMarks::CODE {
        for r in &block.footnote_refs {
            boundaries.push(r.range.start);
            boundaries.push(r.range.end);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut rebuilt = Vec::new();
    let mut span_ix = 0usize;
    for pair in boundaries.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        while span_ix < block.spans.len() && block.spans[span_ix].range.end <= s {
            span_ix += 1;
        }
        let existing = block
            .spans
            .get(span_ix)
            .filter(|sp| sp.range.start <= s && sp.range.end >= e);
        let mut marks = existing.map_or(InlineMarks::NONE, |sp| sp.marks);
        let mut link = existing.and_then(|sp| sp.link.clone());

        if s >= range.start && e <= range.end {
            if enable {
                if mark == InlineMarks::CODE {
                    if !block.has_footnote_ref_overlapping(s..e) {
                        marks = InlineMarks::CODE;
                        link = None;
                    }
                } else {
                    marks = marks.insert_exclusive(mark);
                }
            } else {
                marks = marks.difference(mark);
            }
        }
        if !marks.is_empty() || link.is_some() {
            rebuilt.push(InlineSpan {
                range: s..e,
                marks,
                link,
            });
        }
    }
    block.spans = rebuilt;
    block.normalize_spans();
}

pub(super) fn apply_link_to_block_range(block: &mut Block, range: Range<usize>, url: &str) {
    let mut boundaries = vec![range.start, range.end];
    for s in &block.spans {
        boundaries.push(s.range.start);
        boundaries.push(s.range.end);
    }
    for r in &block.footnote_refs {
        boundaries.push(r.range.start);
        boundaries.push(r.range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut rebuilt = Vec::new();
    let mut span_ix = 0usize;
    for pair in boundaries.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        while span_ix < block.spans.len() && block.spans[span_ix].range.end <= s {
            span_ix += 1;
        }
        let existing = block
            .spans
            .get(span_ix)
            .filter(|sp| sp.range.start <= s && sp.range.end >= e);
        let marks = existing.map_or(InlineMarks::NONE, |sp| sp.marks);
        let mut link = existing.and_then(|sp| sp.link.clone());
        if s >= range.start
            && e <= range.end
            && !marks.contains(InlineMarks::CODE)
            && !block.has_footnote_ref_overlapping(s..e)
        {
            link = Some(url.to_owned());
        }
        if !marks.is_empty() || link.is_some() {
            rebuilt.push(InlineSpan {
                range: s..e,
                marks,
                link,
            });
        }
    }
    block.spans = rebuilt;
    block.normalize_spans();
}

pub(super) fn clear_spans_in_range(block: &mut Block, range: Range<usize>) {
    let mut next = Vec::with_capacity(block.spans.len() + 1);
    for span in block.spans.drain(..) {
        if span.range.end <= range.start || span.range.start >= range.end {
            next.push(span);
        } else {
            if span.range.start < range.start {
                next.push(InlineSpan {
                    range: span.range.start..range.start,
                    marks: span.marks,
                    link: span.link.clone(),
                });
            }
            if span.range.end > range.end {
                next.push(InlineSpan {
                    range: range.end..span.range.end,
                    marks: span.marks,
                    link: span.link,
                });
            }
        }
    }
    block.spans = next;
    block.normalize_spans();
}
