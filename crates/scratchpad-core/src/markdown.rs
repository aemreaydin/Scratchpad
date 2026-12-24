use crate::model::{
    Block, BlockKind, FootnoteRef, InlineMarks, InlineSpan, MAX_LIST_INDENT, is_valid_footnote_id,
};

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

fn needs_leading_block_escape(text: &str) -> bool {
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

fn parse_checklist_prefix(s: &str) -> Option<(bool, &str)> {
    let after_marker = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))?;
    let (checked, after_box) = if let Some(rest) = after_marker
        .strip_prefix("[x]")
        .or_else(|| after_marker.strip_prefix("[X]"))
    {
        (true, rest)
    } else {
        let rest = after_marker.strip_prefix("[ ]")?;
        (false, rest)
    };
    if after_box.is_empty() {
        Some((checked, ""))
    } else {
        after_box.strip_prefix(' ').map(|rest| (checked, rest))
    }
}

fn parse_code_fence_with_offset(line: &str) -> Option<(usize, char, usize, Option<String>)> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let first = rest.as_bytes().first().copied()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let ch = first as char;
    let fence_len = rest.bytes().take_while(|&b| b == first).count();
    if fence_len < 3 {
        return None;
    }
    let info = rest[fence_len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    let lang = info
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((leading_spaces, ch, fence_len, lang))
}

pub fn parse_code_fence(line: &str) -> Option<(char, usize, Option<String>)> {
    parse_code_fence_with_offset(line).map(|(_, ch, len, lang)| (ch, len, lang))
}

pub fn is_closing_code_fence(line: &str, ch: char, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let after_indent = &line[leading_spaces..];
    let byte = ch as u8;
    let count = after_indent.bytes().take_while(|&b| b == byte).count();
    if count < min_len {
        return false;
    }
    after_indent[count..]
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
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

pub fn serialize_inline(text: &str, spans: &[InlineSpan], out: &mut String) {
    serialize_inline_with_footnotes(text, spans, &[], out);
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

/// Parses canonical Markdown (normalizing `\r\n`/`\r` to `\n`) into flat blocks.
pub fn from_markdown(input: &str) -> Vec<Block> {
    let normalized = normalize_line_endings(input);
    if normalized.is_empty() {
        return vec![Block::paragraph("")];
    }

    let mut blocks = Vec::new();
    let mut active_fence: Option<(char, usize, Option<String>, usize)> = None;
    for line in normalized.split('\n') {
        if let Some((fch, flen, ref flang, lines_in_fence)) = active_fence {
            if is_closing_code_fence(line, fch, flen) {
                if lines_in_fence == 0 {
                    blocks.push(Block::new(
                        BlockKind::CodeBlock {
                            language: flang.clone(),
                        },
                        "",
                    ));
                }
                active_fence = None;
            } else {
                blocks.push(Block::new(
                    BlockKind::CodeBlock {
                        language: flang.clone(),
                    },
                    line,
                ));
                if let Some(ref mut st) = active_fence {
                    st.3 += 1;
                }
            }
            continue;
        }
        if let Some((fch, flen, lang)) = parse_code_fence(line) {
            active_fence = Some((fch, flen, lang, 0));
            continue;
        }
        blocks.push(parse_line(line));
    }
    if let Some((_, _, flang, lines_in_fence)) = active_fence
        && lines_in_fence == 0
    {
        blocks.push(Block::new(BlockKind::CodeBlock { language: flang }, ""));
    }
    if blocks.is_empty() {
        blocks.push(Block::paragraph(""));
    }
    blocks
}

pub fn normalize_line_endings(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_line(line: &str) -> Block {
    if line == "---" {
        return Block::new(BlockKind::HorizontalRule, "");
    }
    if let Some(rest) = line.strip_prefix("### ") {
        return build_block(BlockKind::Heading(3), rest);
    }
    if let Some(rest) = line.strip_prefix("## ") {
        return build_block(BlockKind::Heading(2), rest);
    }
    if let Some(rest) = line.strip_prefix("# ") {
        return build_block(BlockKind::Heading(1), rest);
    }
    if let Some(rest) = line.strip_prefix("> ") {
        return build_block(BlockKind::Blockquote, rest);
    }
    // Check raw line prefix before leading-`\` unescaping so `\: not a def` stays a Paragraph.
    if let Some(rest) = line.strip_prefix(": ") {
        return build_block(BlockKind::DefinitionDesc, rest);
    }
    // Check raw `[^id]:` / `[^id]: ` before leading-`\` unescaping (not added to
    // `looks_like_block_prefix` because `escape_inline_text` already escapes `[`, `]`, `^`).
    if let Some((id, rest)) = parse_footnote_def_prefix(line) {
        return build_block(BlockKind::FootnoteDef { id: id.to_owned() }, rest);
    }

    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    let indent = ((leading_spaces / 2) as u8).min(MAX_LIST_INDENT);
    let after_indent = &line[leading_spaces..];

    if let Some((checked, rest)) = parse_checklist_prefix(after_indent) {
        return build_block(BlockKind::Checklist { indent, checked }, rest);
    }
    if let Some(rest) = after_indent
        .strip_prefix("- ")
        .or_else(|| after_indent.strip_prefix("* "))
        .or_else(|| after_indent.strip_prefix("+ "))
    {
        return build_block(BlockKind::BulletList { indent }, rest);
    }
    if let Some(rest) = parse_numbered_prefix(after_indent) {
        return build_block(BlockKind::NumberedList { indent }, rest);
    }

    // Paragraph: strip a single escape before any `\*(block_prefix)` run (inverse of `needs_leading_block_escape`).
    let body = if let Some(after_bs) = line.strip_prefix('\\')
        && needs_leading_block_escape(after_bs)
    {
        after_bs
    } else {
        line
    };
    build_block(BlockKind::Paragraph, body)
}

pub fn parse_numbered_prefix(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    let rest = &s[digits..];
    rest.strip_prefix(". ")
}

pub fn parse_footnote_def_prefix(s: &str) -> Option<(&str, &str)> {
    let after_open = s.strip_prefix("[^")?;
    let close_rel = after_open
        .as_bytes()
        .iter()
        .take(65)
        .position(|&b| b == b']')?;
    let id = &after_open[..close_rel];
    if !is_valid_footnote_id(id) {
        return None;
    }
    let after_close = &after_open[close_rel + 1..];
    if after_close == ":" {
        Some((id, ""))
    } else {
        after_close.strip_prefix(": ").map(|rest| (id, rest))
    }
}

fn parse_footnote_ref_at(s: &str) -> Option<(&str, usize)> {
    let after_open = s.strip_prefix("[^")?;
    // Valid footnote IDs are at most 64 ASCII bytes, so `]` must appear within 65 bytes.
    let close_rel = after_open
        .as_bytes()
        .iter()
        .take(65)
        .position(|&b| b == b']')?;
    let id = &after_open[..close_rel];
    if !is_valid_footnote_id(id) {
        return None;
    }
    Some((id, 2 + close_rel + 1))
}

fn build_block(kind: BlockKind, raw: &str) -> Block {
    let (text, spans, footnote_refs) = parse_inline_with_footnotes(raw);
    let mut block = Block {
        kind,
        text,
        spans,
        footnote_refs,
        word_count: 0,
        char_count: 0,
    };
    block.normalize_spans();
    block.recompute_counts();
    block
}

fn parse_inline_with_footnotes(raw: &str) -> (String, Vec<InlineSpan>, Vec<FootnoteRef>) {
    let mut text = String::with_capacity(raw.len());
    let mut spans = Vec::new();
    let mut footnote_refs = Vec::new();
    parse_inline_segment(
        raw,
        InlineMarks::NONE,
        None,
        &mut text,
        &mut spans,
        &mut footnote_refs,
    );
    (text, spans, footnote_refs)
}

struct InlineScanCache {
    angle_fail_until: usize,
    link_skip_until: usize,
    next_url_breaker: usize,
    no_close_bold: bool,
    no_close_strike: bool,
    no_close_eq: bool,
    no_close_caret: bool,
    no_close_star: bool,
    no_close_tilde: bool,
    tick_runs: Option<std::collections::HashMap<usize, Vec<usize>>>,
}

impl InlineScanCache {
    fn new() -> Self {
        Self {
            angle_fail_until: 0,
            link_skip_until: 0,
            next_url_breaker: 0,
            no_close_bold: false,
            no_close_strike: false,
            no_close_eq: false,
            no_close_caret: false,
            no_close_star: false,
            no_close_tilde: false,
            tick_runs: None,
        }
    }

    fn next_url_breaker(&mut self, src: &str, from: usize) -> usize {
        if self.next_url_breaker >= from {
            return self.next_url_breaker;
        }
        let bytes = src.as_bytes();
        let mut k = from;
        while k < bytes.len() {
            if bytes[k] == b'\\' && k + 1 < bytes.len() {
                let esc = src[k + 1..].chars().next().unwrap();
                if esc == '\0' || esc.is_control() || esc.is_whitespace() {
                    break;
                }
                k += 1 + esc.len_utf8();
                continue;
            }
            let ch = src[k..].chars().next().unwrap();
            if ch == ')' || ch == '\0' || ch.is_control() || ch.is_whitespace() {
                break;
            }
            k += ch.len_utf8();
        }
        self.next_url_breaker = k;
        k
    }

    fn ensure_tick_runs(&mut self, bytes: &[u8]) -> &std::collections::HashMap<usize, Vec<usize>> {
        self.tick_runs.get_or_insert_with(|| {
            let mut map = std::collections::HashMap::<usize, Vec<usize>>::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    let start = i;
                    while i < bytes.len() && bytes[i] == b'`' {
                        i += 1;
                    }
                    map.entry(i - start).or_default().push(start);
                } else {
                    i += 1;
                }
            }
            map
        })
    }
}

fn parse_inline_segment(
    src: &str,
    active_marks: InlineMarks,
    active_link: Option<&str>,
    out_text: &mut String,
    out_spans: &mut Vec<InlineSpan>,
    out_footnotes: &mut Vec<FootnoteRef>,
) {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut cache = InlineScanCache::new();

    while i < bytes.len() {
        // Backslash escape
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_ch = src[i + 1..].chars().next().unwrap();
            if matches!(
                next_ch,
                '\\' | '*' | '~' | '`' | '[' | ']' | '(' | ')' | '<' | '=' | '^' | ':'
            ) {
                let start = out_text.len();
                out_text.push(next_ch);
                push_styled(out_spans, start..out_text.len(), active_marks, active_link);
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        // Angle-bracket autolink: <https://...>, <http://...>, <mailto:...>, <user@example.com>
        if bytes[i] == b'<' && active_link.is_none() && i >= cache.angle_fail_until {
            match parse_angle_autolink_at_bounded(&src[i..]) {
                Ok((display, url, consumed)) => {
                    let start = out_text.len();
                    out_text.push_str(display);
                    push_styled(out_spans, start..out_text.len(), active_marks, Some(&url));
                    i += consumed;
                    continue;
                }
                Err(fail_at) => {
                    cache.angle_fail_until = cache.angle_fail_until.max(i + fail_at);
                }
            }
        }

        // Inline code span (ticks) — O(log n) lookup via pre-indexed run lengths.
        if bytes[i] == b'`' && active_link.is_none() {
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let search_from = i + tick_count;
            let close_abs = cache
                .ensure_tick_runs(bytes)
                .get(&tick_count)
                .and_then(|positions| {
                    let idx = positions.partition_point(|&p| p < search_from);
                    positions.get(idx).copied()
                });
            if let Some(close_pos) = close_abs {
                let mut inner = &src[search_from..close_pos];
                if inner.len() >= 2
                    && inner.starts_with(' ')
                    && inner.ends_with(' ')
                    && !inner.trim().is_empty()
                {
                    inner = &inner[1..inner.len() - 1];
                }
                let start = out_text.len();
                out_text.push_str(inner);
                if start < out_text.len() {
                    out_spans.push(InlineSpan {
                        range: start..out_text.len(),
                        marks: InlineMarks::CODE,
                        link: None,
                    });
                }
                i = close_pos + tick_count;
                continue;
            }
            // No matching closing run of length `tick_count`; emit literal run in O(tick_count).
            let start = out_text.len();
            out_text.push_str(&src[i..search_from]);
            push_styled(out_spans, start..out_text.len(), active_marks, active_link);
            i = search_from;
            continue;
        }

        // Link: [label](url) (checked before footnote ref so `[^1](url)` parses as a link).
        if bytes[i] == b'[' && active_link.is_none() && i >= cache.link_skip_until {
            match parse_link_at_bounded(src, i, &mut cache) {
                Ok((label, url, total_consumed)) => {
                    parse_inline_segment(
                        label,
                        active_marks,
                        Some(&url),
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += total_consumed;
                    continue;
                }
                Err(skip_rel) => {
                    cache.link_skip_until = cache.link_skip_until.max(i + skip_rel);
                }
            }
        }

        // Footnote reference: [^id] (mutually exclusive with Link and CODE).
        if bytes[i] == b'['
            && active_link.is_none()
            && !active_marks.contains(InlineMarks::CODE)
            && let Some((id, total_consumed)) = parse_footnote_ref_at(&src[i..])
        {
            let start = out_text.len();
            out_text.push('[');
            out_text.push_str(id);
            out_text.push(']');
            out_footnotes.push(FootnoteRef {
                id: id.to_owned(),
                range: start..out_text.len(),
            });
            i += total_consumed;
            continue;
        }

        // Bold **...**
        if src[i..].starts_with("**")
            && !active_marks.contains(InlineMarks::BOLD)
            && !cache.no_close_bold
        {
            match find_unescaped(&src[i + 2..], "**") {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 2..i + 2 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::BOLD),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_bold = true,
                _ => {}
            }
        }

        // Strikethrough ~~...~~
        if src[i..].starts_with("~~")
            && !active_marks.contains(InlineMarks::STRIKETHROUGH)
            && !cache.no_close_strike
        {
            match find_unescaped(&src[i + 2..], "~~") {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 2..i + 2 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::STRIKETHROUGH),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_strike = true,
                _ => {}
            }
        }

        // Highlight ==...==
        if src[i..].starts_with("==")
            && !active_marks.contains(InlineMarks::HIGHLIGHT)
            && !cache.no_close_eq
        {
            match find_unescaped(&src[i + 2..], "==") {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 2..i + 2 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::HIGHLIGHT),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_eq = true,
                _ => {}
            }
        }

        // Subscript ~...~ (must not start a ~~ run; mutually exclusive with SUPERSCRIPT).
        if bytes[i] == b'~'
            && !src[i..].starts_with("~~")
            && !active_marks.contains(InlineMarks::SUBSCRIPT)
            && !cache.no_close_tilde
        {
            match find_unescaped_single_tilde(&src[i + 1..]) {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.insert_exclusive(InlineMarks::SUBSCRIPT),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_tilde = true,
                _ => {}
            }
        }

        // Superscript ^...^ (mutually exclusive with SUBSCRIPT).
        if bytes[i] == b'^'
            && !active_marks.contains(InlineMarks::SUPERSCRIPT)
            && !cache.no_close_caret
        {
            match find_unescaped(&src[i + 1..], "^") {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.insert_exclusive(InlineMarks::SUPERSCRIPT),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_caret = true,
                _ => {}
            }
        }

        // Italic *...*
        if bytes[i] == b'*'
            && !src[i..].starts_with("**")
            && !active_marks.contains(InlineMarks::ITALIC)
            && !cache.no_close_star
        {
            match find_unescaped_single_star(&src[i + 1..]) {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::ITALIC),
                        active_link,
                        out_text,
                        out_spans,
                        out_footnotes,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_star = true,
                _ => {}
            }
        }

        let ch = src[i..].chars().next().unwrap();
        let start = out_text.len();
        out_text.push(ch);
        push_styled(out_spans, start..out_text.len(), active_marks, active_link);
        i += ch.len_utf8();
    }
}

fn push_styled(
    out_spans: &mut Vec<InlineSpan>,
    range: std::ops::Range<usize>,
    marks: InlineMarks,
    link: Option<&str>,
) {
    if range.is_empty() || (marks.is_empty() && link.is_none()) {
        return;
    }
    if let Some(last) = out_spans.last_mut()
        && last.range.end == range.start
        && last.marks == marks
        && last.link.as_deref() == link
    {
        last.range.end = range.end;
        return;
    }
    out_spans.push(InlineSpan {
        range,
        marks,
        link: link.map(str::to_owned),
    });
}

fn find_unescaped(s: &str, needle: &str) -> Option<usize> {
    if needle == "**" {
        return find_unescaped_pair_close(s, b'*');
    }
    if needle == "~~" {
        return find_unescaped_pair_close(s, b'~');
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if s[i..].starts_with(needle) {
            return Some(i);
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Finds the closing double delimiter (`**` or `~~`) without O(n^2) `take_while` rescans.
fn find_unescaped_pair_close(s: &str, ch: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0] == ch && bytes[1] == ch {
        return None;
    }
    let mut i = 0;
    let mut in_single = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == ch {
            let b1 = bytes.get(i + 1).copied();
            if b1 != Some(ch) {
                in_single = !in_single;
                i += 1;
                continue;
            }
            let b2 = bytes.get(i + 2).copied();
            if b2 != Some(ch) {
                return Some(i);
            }
            return Some(if in_single { i + 1 } else { i });
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_unescaped_single_char(s: &str, ch: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == ch {
            if bytes.get(i + 1).copied() == Some(ch) && bytes.get(i + 2).copied() != Some(ch) {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_unescaped_single_star(s: &str) -> Option<usize> {
    find_unescaped_single_char(s, b'*')
}

fn find_unescaped_single_tilde(s: &str) -> Option<usize> {
    find_unescaped_single_char(s, b'~')
}

fn is_valid_autolink_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return false;
    }
    local
        .bytes()
        .all(|b| b.is_ascii_graphic() && b != b'<' && b != b'>')
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn parse_angle_autolink_at_bounded(s: &str) -> Result<(&str, String, usize), usize> {
    debug_assert!(s.starts_with('<'));
    let bytes = s.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'>' {
            let inner = &s[1..i];
            if crate::editor::is_safe_url(inner) {
                return Ok((inner, inner.to_owned(), i + 1));
            }
            if inner.len().saturating_add("mailto:".len()) <= crate::MAX_URL_BYTES
                && is_valid_autolink_email(inner)
            {
                let mailto = format!("mailto:{inner}");
                if crate::editor::is_safe_url(&mailto) {
                    return Ok((inner, mailto, i + 1));
                }
            }
            return Err(i + 1);
        }
        if b == b'<' || b.is_ascii_control() || b.is_ascii_whitespace() {
            return Err(i);
        }
        i += 1;
    }
    Err(bytes.len())
}

fn parse_link_at_bounded<'a>(
    src: &'a str,
    start: usize,
    cache: &mut InlineScanCache,
) -> Result<(&'a str, String, usize), usize> {
    let s = &src[start..];
    debug_assert!(s.starts_with('['));
    let bytes = s.as_bytes();
    let mut i = 1;
    let mut close_bracket = None;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == b']' {
            close_bracket = Some(i);
            break;
        }
        i += 1;
    }
    let Some(cb) = close_bracket else {
        return Err(bytes.len());
    };
    if cb == 1 || bytes.get(cb + 1) != Some(&b'(') {
        return Err(cb + 1);
    }
    let url_start = start + cb + 2;
    let breaker = cache.next_url_breaker(src, url_start);
    if breaker >= src.len() {
        return Err(s.len());
    }
    if src.as_bytes()[breaker] != b')' {
        return Err(cb + 1);
    }
    let raw_url = &src[url_start..breaker];
    if raw_url.is_empty() || raw_url.len() > crate::MAX_URL_BYTES {
        return Err(cb + 1);
    }
    // Check scheme prefix on stack buffer before allocating unescaped URL string.
    let mut prefix = [0u8; 9];
    let mut p_len = 0usize;
    let mut j = 0usize;
    let raw_bytes = raw_url.as_bytes();
    while j < raw_bytes.len() && p_len < prefix.len() {
        if raw_bytes[j] == b'\\' && j + 1 < raw_bytes.len() {
            let Some(ch) = raw_url[j + 1..].chars().next() else {
                return Err(cb + 1);
            };
            let mut buf = [0u8; 4];
            for &b in ch.encode_utf8(&mut buf).as_bytes() {
                if p_len < prefix.len() {
                    prefix[p_len] = b;
                    p_len += 1;
                }
            }
            j += 1 + ch.len_utf8();
            continue;
        }
        prefix[p_len] = raw_bytes[j];
        p_len += 1;
        j += 1;
    }
    let prefix_slice = &prefix[..p_len];
    let has_scheme = (prefix_slice.starts_with(b"https://") && p_len > 8)
        || (prefix_slice.starts_with(b"http://") && p_len > 7)
        || (prefix_slice.starts_with(b"mailto:") && p_len > 7);
    if !has_scheme {
        return Err(cb + 1);
    }

    let mut url = String::with_capacity(raw_url.len());
    let mut k = 0usize;
    while k < raw_bytes.len() {
        if raw_bytes[k] == b'\\' && k + 1 < raw_bytes.len() {
            let Some(ch) = raw_url[k + 1..].chars().next() else {
                return Err(cb + 1);
            };
            url.push(ch);
            k += 1 + ch.len_utf8();
            continue;
        }
        let Some(ch) = raw_url[k..].chars().next() else {
            return Err(cb + 1);
        };
        url.push(ch);
        k += ch.len_utf8();
    }
    if !crate::editor::is_safe_url(&url) {
        return Err(cb + 1);
    }
    Ok((&s[1..cb], url, (breaker - start) + 1))
}
