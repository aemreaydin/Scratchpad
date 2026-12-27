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

fn has_forbidden_url_char(s: &str) -> bool {
    s.chars().any(|c| {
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
}

pub fn is_safe_url(url: &str) -> bool {
    if url.is_empty() || url.len() > crate::MAX_URL_BYTES || has_forbidden_url_char(url) {
        return false;
    }
    for prefix in ["https://", "http://", "mailto:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return !rest.is_empty();
        }
    }
    false
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM\u{00B9}"
            | "COM\u{00B2}"
            | "COM\u{00B3}"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT\u{00B9}"
            | "LPT\u{00B2}"
            | "LPT\u{00B3}"
    )
}

/// Validates an image `src` URL or safe relative local image path (zero OS I/O).
/// Accepts `https://`/`http://` (never fetched automatically) or relative forward-slash paths
/// with raster extensions (`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`), rejecting traversal,
/// backslashes, drive prefixes, schemes, trailing dots, and Windows reserved device names.
pub fn is_safe_image_source(src: &str) -> bool {
    if src.is_empty() || src.len() > crate::MAX_URL_BYTES || has_forbidden_url_char(src) {
        return false;
    }
    for prefix in ["https://", "http://"] {
        if let Some(rest) = src.strip_prefix(prefix) {
            return !rest.is_empty();
        }
    }
    // Reject any scheme or Windows drive letter, leading/trailing slash, or pipe.
    if src.contains(':') || src.starts_with('/') || src.ends_with('/') {
        return false;
    }
    let mut last_seg = "";
    for seg in src.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.ends_with('.') || seg.ends_with(' ') {
            return false;
        }
        let stem = seg.split('.').next().unwrap_or("");
        if stem.is_empty() || is_windows_reserved_stem(stem) {
            return false;
        }
        last_seg = seg;
    }
    let Some((_, ext)) = last_seg.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    )
}

/// Normalizes a CommonMark link reference label: trim, collapse internal whitespace to single space, case-fold.
pub fn normalize_link_ref_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            prev_ws = false;
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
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
    if block.kind.is_raw_text() {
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
        let blocked = block.has_atomic_range_overlapping(tok_start..url_end)
            || block.spans.iter().any(|sp| {
                sp.range.start < url_end
                    && sp.range.end > tok_start
                    && (sp.marks.is_exclusive() || sp.link.is_some())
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
            link_ref: None,
        });
    }
    block.normalize_spans();
}

pub(super) fn same_block_family(a: &BlockKind, b: &BlockKind) -> bool {
    match (a, b) {
        (BlockKind::Paragraph, BlockKind::Paragraph)
        | (BlockKind::Blockquote { .. }, BlockKind::Blockquote { .. })
        | (BlockKind::DefinitionDesc, BlockKind::DefinitionDesc)
        | (BlockKind::HorizontalRule, BlockKind::HorizontalRule)
        | (BlockKind::BulletList { .. }, BlockKind::BulletList { .. })
        | (BlockKind::NumberedList { .. }, BlockKind::NumberedList { .. })
        | (BlockKind::Checklist { .. }, BlockKind::Checklist { .. })
        | (BlockKind::MathBlock, BlockKind::MathBlock)
        | (BlockKind::HtmlBlock, BlockKind::HtmlBlock)
        | (BlockKind::TableRow { .. }, BlockKind::TableRow { .. }) => true,
        (BlockKind::Heading(x), BlockKind::Heading(y)) => x == y,
        (BlockKind::Callout { kind: x }, BlockKind::Callout { kind: y }) => x == y,
        (BlockKind::FootnoteDef { id: x }, BlockKind::FootnoteDef { id: y }) => x == y,
        (BlockKind::FootnoteCont { id: x }, BlockKind::FootnoteCont { id: y }) => x == y,
        (BlockKind::LinkRefDef { label: x, .. }, BlockKind::LinkRefDef { label: y, .. }) => x == y,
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
    if enable && mark.is_exclusive() {
        for r in &block.footnote_refs {
            boundaries.push(r.range.start);
            boundaries.push(r.range.end);
        }
        for img in &block.images {
            boundaries.push(img.range.start);
            boundaries.push(img.range.end);
        }
        for em in &block.emojis {
            boundaries.push(em.range.start);
            boundaries.push(em.range.end);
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
        let mut link_ref = existing.and_then(|sp| sp.link_ref.clone());

        if s >= range.start && e <= range.end {
            if enable {
                if mark.is_exclusive() {
                    if !block.has_atomic_range_overlapping(s..e) {
                        marks = mark.with_exclusivity();
                        link = None;
                        link_ref = None;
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
                link_ref,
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
    for img in &block.images {
        boundaries.push(img.range.start);
        boundaries.push(img.range.end);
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
        let mut link_ref = existing.and_then(|sp| sp.link_ref.clone());
        if s >= range.start
            && e <= range.end
            && !marks.is_exclusive()
            && !block.has_footnote_ref_overlapping(s..e)
            && !block.has_image_overlapping(s..e)
        {
            link = Some(url.to_owned());
            link_ref = None;
        }
        if !marks.is_empty() || link.is_some() {
            rebuilt.push(InlineSpan {
                range: s..e,
                marks,
                link,
                link_ref,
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
                    link_ref: span.link_ref.clone(),
                });
            }
            if span.range.end > range.end {
                next.push(InlineSpan {
                    range: range.end..span.range.end,
                    marks: span.marks,
                    link: span.link,
                    link_ref: span.link_ref,
                });
            }
        }
    }
    block.spans = next;
    block.normalize_spans();
}
