use super::emoji::{MAX_EMOJI_SHORTCODE_BYTES, emoji_glyph, is_valid_emoji_shortcode_byte};
use super::parse_block::{
    has_unescaped_pipe_outside_code, is_thematic_break, parse_atx_heading, parse_blockquote_prefix,
    parse_callout_header, parse_checklist_prefix, parse_code_fence, parse_code_fence_with_offset,
    parse_footnote_def_prefix, parse_link_ref_def, parse_math_fence, parse_numbered_prefix,
    parse_setext_underline, parse_single_line_math_block, parse_table_delimiter_row,
    starts_html_block,
};
use super::parse_inline::is_valid_inline_raw_html;
use crate::editor::{is_safe_url, normalize_link_ref_label};
use crate::model::{
    Block, BlockKind, FootnoteRef, InlineEmoji, InlineImage, InlineMarks, InlineSpan,
    MAX_LIST_INDENT, TableAlign,
};
use std::collections::HashMap;

type DefinedRefUrls<'a> = HashMap<String, &'a str>;

fn build_defined_ref_urls(blocks: &[Block]) -> DefinedRefUrls<'_> {
    let mut map = HashMap::new();
    for b in blocks {
        if let BlockKind::LinkRefDef { ref label, .. } = b.kind {
            let dest = b.text.trim();
            if is_safe_url(dest) {
                let norm = normalize_link_ref_label(label);
                // First definition wins (matching Pass 1 in parse_block.rs).
                map.entry(norm).or_insert(dest);
            }
        }
    }
    map
}

fn is_serializable_math_at(text: &str, range: &std::ops::Range<usize>) -> bool {
    let seg = &text[range.clone()];
    !seg.is_empty()
        && !seg.contains('$')
        && !seg.starts_with(char::is_whitespace)
        && !seg.ends_with(char::is_whitespace)
        && !seg.ends_with('\\')
        && !text
            .as_bytes()
            .get(range.end)
            .is_some_and(u8::is_ascii_digit)
}

fn block_needs_dollar_escape(block: &Block) -> bool {
    let mut dollars = block.text.bytes().filter(|&b| b == b'$').count();
    for sp in &block.spans {
        if sp.marks.contains(InlineMarks::MATH) && is_serializable_math_at(&block.text, &sp.range) {
            return true;
        }
        if let Some(ref u) = sp.link {
            dollars += u.bytes().filter(|&b| b == b'$').count();
        }
    }
    for img in &block.images {
        dollars += img.url.bytes().filter(|&b| b == b'$').count();
        if let Some(ref t) = img.title {
            dollars += t.bytes().filter(|&b| b == b'$').count();
        }
    }
    dollars >= 2
}

/// Serializes blocks into canonical LF-only CommonMark/GFM + Extended Markdown.
pub fn to_markdown(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut list_counters = [0usize; (MAX_LIST_INDENT as usize) + 1];
    let defined_refs = build_defined_ref_urls(blocks);

    let mut idx = 0;
    let mut prev_emits_non_empty_para = false;
    let mut prev_was_table = false;
    while idx < blocks.len() {
        if idx > 0 {
            out.push('\n');
        }
        let block = &blocks[idx];
        let mut next_emits_non_empty_para = false;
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
                prev_emits_non_empty_para = false;
                prev_was_table = false;
                continue;
            }
            BlockKind::MathBlock => {
                list_counters.fill(0);
                let start = idx;
                while idx < blocks.len() && blocks[idx].kind == BlockKind::MathBlock {
                    idx += 1;
                }
                let max_dollars = blocks[start..idx]
                    .iter()
                    .map(|b| max_consecutive_char(&b.text, '$'))
                    .max()
                    .unwrap_or(0);
                let fence_len = max_dollars.saturating_add(1).max(2);
                for _ in 0..fence_len {
                    out.push('$');
                }
                for b in &blocks[start..idx] {
                    out.push('\n');
                    out.push_str(&b.text);
                }
                out.push('\n');
                for _ in 0..fence_len {
                    out.push('$');
                }
                prev_emits_non_empty_para = false;
                prev_was_table = false;
                continue;
            }
            BlockKind::HtmlBlock => {
                list_counters.fill(0);
                let start = idx;
                while idx < blocks.len() && blocks[idx].kind == BlockKind::HtmlBlock {
                    idx += 1;
                }
                if starts_html_block(&blocks[start].text).is_some() {
                    for (k, b) in blocks[start..idx].iter().enumerate() {
                        if k > 0 {
                            out.push('\n');
                        }
                        out.push_str(&b.text);
                    }
                    prev_emits_non_empty_para = false;
                } else {
                    for (k, b) in blocks[start..idx].iter().enumerate() {
                        if k > 0 {
                            out.push('\n');
                        }
                        serialize_paragraph_block(
                            b,
                            &defined_refs,
                            k == 0 && prev_was_table,
                            &mut out,
                        );
                    }
                    prev_emits_non_empty_para = !blocks[idx - 1].text.is_empty();
                }
                prev_was_table = false;
                continue;
            }
            BlockKind::Callout { kind } => {
                list_counters.fill(0);
                let ckind = *kind;
                let start = idx;
                while idx < blocks.len()
                    && match blocks[idx].kind {
                        BlockKind::Callout { kind: k } => k == ckind,
                        BlockKind::Blockquote { depth } => depth <= 1,
                        _ => false,
                    }
                {
                    idx += 1;
                }
                out.push_str("> [!");
                out.push_str(ckind.tag());
                out.push(']');
                for b in &blocks[start..idx] {
                    out.push_str("\n> ");
                    serialize_quote_body(b, &defined_refs, &mut out);
                }
                prev_emits_non_empty_para = false;
                prev_was_table = false;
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
                serialize_block_inline(block, &defined_refs, &mut out);
                if block.hard_break {
                    out.push_str("  ");
                }
            }
            BlockKind::BulletList { indent } => {
                let indent = *indent;
                list_counters.fill(0);
                let level = (indent as usize).min(MAX_LIST_INDENT as usize);
                let line_start = out.len();
                for _ in 0..level {
                    out.push_str("  ");
                }
                out.push_str("- ");
                let body_start = out.len();
                serialize_block_inline(block, &defined_refs, &mut out);
                if block.hard_break {
                    out.push_str("  ");
                }
                if is_thematic_break(&out[line_start..])
                    || parse_table_delimiter_row(&out[line_start..]).is_some()
                {
                    let lead_ws = out[body_start..]
                        .bytes()
                        .take_while(u8::is_ascii_whitespace)
                        .count();
                    out.insert(body_start + lead_ws, '\\');
                }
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
                serialize_block_inline(block, &defined_refs, &mut out);
                if block.hard_break {
                    out.push_str("  ");
                }
            }
            BlockKind::Heading(level) => {
                let level = *level;
                list_counters.fill(0);
                let lvl = level.clamp(1, 6);
                for _ in 0..lvl {
                    out.push('#');
                }
                out.push(' ');
                serialize_block_inline(block, &defined_refs, &mut out);
            }
            BlockKind::Blockquote { depth } => {
                list_counters.fill(0);
                let d = (*depth).clamp(1, crate::MAX_BLOCKQUOTE_DEPTH);
                for _ in 0..d {
                    out.push('>');
                }
                out.push(' ');
                serialize_quote_body(block, &defined_refs, &mut out);
            }
            BlockKind::DefinitionDesc => {
                list_counters.fill(0);
                out.push_str(": ");
                serialize_block_inline(block, &defined_refs, &mut out);
                if block.hard_break {
                    out.push_str("  ");
                }
            }
            BlockKind::FootnoteDef { id } => {
                list_counters.fill(0);
                out.push_str("[^");
                out.push_str(id);
                out.push_str("]:");
                if !block.text.is_empty() {
                    out.push(' ');
                    serialize_block_inline(block, &defined_refs, &mut out);
                    if block.hard_break {
                        out.push_str("  ");
                    }
                }
            }
            BlockKind::FootnoteCont { .. } => {
                list_counters.fill(0);
                out.push_str("    ");
                let mut rendered = String::with_capacity(block.text.len() + 8);
                serialize_block_inline(block, &defined_refs, &mut rendered);
                if block.hard_break {
                    rendered.push_str("  ");
                }
                if needs_leading_block_escape(&rendered) {
                    out.push('\\');
                }
                out.push_str(&rendered);
            }
            BlockKind::TableRow { alignments, .. } => {
                list_counters.fill(0);
                let cols = alignments.len();
                let aligns = alignments.clone();
                let start = idx;
                idx += 1;
                while idx < blocks.len() {
                    if let BlockKind::TableRow {
                        is_header: false,
                        alignments: ref next_a,
                    } = blocks[idx].kind
                        && next_a.len() == cols
                    {
                        idx += 1;
                    } else {
                        break;
                    }
                }
                // Header row
                serialize_table_row(&blocks[start], &defined_refs, &mut out);
                // Delimiter row
                out.push('\n');
                out.push('|');
                for a in &aligns {
                    match a {
                        TableAlign::None => out.push_str(" --- |"),
                        TableAlign::Left => out.push_str(" :--- |"),
                        TableAlign::Center => out.push_str(" :---: |"),
                        TableAlign::Right => out.push_str(" ---: |"),
                    }
                }
                // Body rows
                for b in &blocks[start + 1..idx] {
                    out.push('\n');
                    serialize_table_row(b, &defined_refs, &mut out);
                }
                prev_emits_non_empty_para = false;
                prev_was_table = true;
                continue;
            }
            BlockKind::LinkRefDef { label, title } => {
                list_counters.fill(0);
                let dest = block.text.trim();
                if is_safe_url(dest) && !label.is_empty() && !label.contains(['[', ']']) {
                    out.push('[');
                    out.push_str(label);
                    out.push_str("]: ");
                    out.push_str(dest);
                    if let Some(t) = title {
                        out.push_str(" \"");
                        escape_quoted_title(t, &mut out);
                        out.push('"');
                    }
                } else {
                    // Mid-edit invalid URL: escape as literal paragraph for idempotent round-trip.
                    let mut fallback = String::with_capacity(label.len() + block.text.len() + 4);
                    fallback.push('[');
                    fallback.push_str(label);
                    fallback.push_str("]: ");
                    fallback.push_str(&block.text);
                    let esc_dollar = fallback.bytes().filter(|&b| b == b'$').count() >= 2;
                    let mut rendered = String::with_capacity(fallback.len() + 8);
                    escape_inline_text(&fallback, esc_dollar, &mut rendered);
                    if prev_was_table && has_unescaped_pipe_outside_code(&rendered) {
                        rendered = escape_pipes_outside_code(&rendered);
                    }
                    out.push_str(&rendered);
                    next_emits_non_empty_para = true;
                }
            }
            BlockKind::HorizontalRule => {
                list_counters.fill(0);
                if prev_emits_non_empty_para {
                    out.push_str("***");
                } else {
                    out.push_str("---");
                }
            }
            BlockKind::Paragraph => {
                list_counters.fill(0);
                serialize_paragraph_block(block, &defined_refs, prev_was_table, &mut out);
                next_emits_non_empty_para = !block.text.is_empty();
            }
        }
        prev_emits_non_empty_para = next_emits_non_empty_para;
        prev_was_table = false;
        idx += 1;
    }
    out
}

fn serialize_quote_body(block: &Block, defined_refs: &DefinedRefUrls<'_>, out: &mut String) {
    let mut rendered = String::with_capacity(block.text.len() + 8);
    serialize_block_inline(block, defined_refs, &mut rendered);
    if rendered.trim_start_matches(' ').starts_with('>') {
        let lead_sp = rendered.bytes().take_while(|&b| b == b' ').count();
        rendered.insert(lead_sp, '\\');
    }
    if block.hard_break {
        rendered.push_str("  ");
    }
    out.push_str(&rendered);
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
            BlockKind::Callout { kind } => {
                let is_first = idx == 0
                    || !matches!(blocks[idx - 1].kind, BlockKind::Callout { kind: k } if k == *kind);
                if is_first {
                    out.push('[');
                    out.push_str(kind.tag());
                    out.push(']');
                    if !block.text.is_empty() {
                        out.push(' ');
                    }
                }
                out.push_str(&block.text);
            }
            BlockKind::FootnoteCont { .. } => {
                out.push_str("  ");
                out.push_str(&block.text);
            }
            BlockKind::Blockquote { depth } if *depth > 1 => {
                for _ in 0..*depth {
                    out.push('>');
                }
                out.push(' ');
                out.push_str(&block.text);
            }
            BlockKind::TableRow { .. } => {
                out.push_str(&block.text.replace('\t', " | "));
            }
            BlockKind::LinkRefDef { label, .. } => {
                out.push('[');
                out.push_str(label);
                out.push_str("]: ");
                out.push_str(&block.text);
            }
            _ => out.push_str(&block.text),
        }
    }
    out
}

fn serialize_table_row(block: &Block, defined_refs: &DefinedRefUrls<'_>, out: &mut String) {
    let esc_dollar = block_needs_dollar_escape(block);
    out.push('|');
    let bytes = block.text.as_bytes();
    let mut cell_start = 0usize;
    let mut span_ix = 0usize;
    let mut fn_ix = 0usize;
    let mut img_ix = 0usize;
    let mut em_ix = 0usize;
    loop {
        let cell_end = bytes[cell_start..]
            .iter()
            .position(|&b| b == b'\t')
            .map_or(bytes.len(), |rel| cell_start + rel);
        let cell_text = &block.text[cell_start..cell_end];
        let cell_spans = slice_spans_sorted(&block.spans, &mut span_ix, cell_start, cell_end);
        while fn_ix < block.footnote_refs.len()
            && block.footnote_refs[fn_ix].range.end <= cell_start
        {
            fn_ix += 1;
        }
        let mut cell_fns = Vec::new();
        let mut fscan = fn_ix;
        while fscan < block.footnote_refs.len() && block.footnote_refs[fscan].range.start < cell_end
        {
            let r = &block.footnote_refs[fscan];
            if r.range.start >= cell_start && r.range.end <= cell_end {
                cell_fns.push(FootnoteRef {
                    id: r.id.clone(),
                    range: (r.range.start - cell_start)..(r.range.end - cell_start),
                });
            }
            fscan += 1;
        }
        while img_ix < block.images.len() && block.images[img_ix].range.end <= cell_start {
            img_ix += 1;
        }
        let mut cell_imgs = Vec::new();
        let mut iscan = img_ix;
        while iscan < block.images.len() && block.images[iscan].range.start < cell_end {
            let img = &block.images[iscan];
            if img.range.start >= cell_start && img.range.end <= cell_end {
                cell_imgs.push(InlineImage {
                    alt: img.alt.clone(),
                    url: img.url.clone(),
                    title: img.title.clone(),
                    range: (img.range.start - cell_start)..(img.range.end - cell_start),
                });
            }
            iscan += 1;
        }
        while em_ix < block.emojis.len() && block.emojis[em_ix].range.end <= cell_start {
            em_ix += 1;
        }
        let mut cell_ems = Vec::new();
        let mut escan = em_ix;
        while escan < block.emojis.len() && block.emojis[escan].range.start < cell_end {
            let em = &block.emojis[escan];
            if em.range.start >= cell_start && em.range.end <= cell_end {
                cell_ems.push(InlineEmoji {
                    shortcode: em.shortcode.clone(),
                    range: (em.range.start - cell_start)..(em.range.end - cell_start),
                });
            }
            escan += 1;
        }
        let mut cell_md = String::with_capacity(cell_text.len() + 8);
        serialize_inline_atoms(
            cell_text,
            &cell_spans,
            &cell_fns,
            &cell_imgs,
            &cell_ems,
            defined_refs,
            esc_dollar,
            &mut cell_md,
        );
        let trimmed = cell_md.trim();
        out.push(' ');
        for ch in trimmed.chars() {
            if ch == '|' {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push_str(" |");
        if cell_end >= bytes.len() {
            break;
        }
        cell_start = cell_end + 1;
    }
}

fn escape_pipes_outside_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let bytes = s.as_bytes();
    let mut failed_tick_lens = std::collections::HashSet::<usize>::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let ch = s[i + 1..].chars().next().unwrap();
            out.push('\\');
            out.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - start;
            let mut found_close = None;
            if !failed_tick_lens.contains(&tick_len) {
                let mut j = i;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let cs = j;
                        while j < bytes.len() && bytes[j] == b'`' {
                            j += 1;
                        }
                        if j - cs == tick_len {
                            found_close = Some(j);
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
                if found_close.is_none() {
                    failed_tick_lens.insert(tick_len);
                }
            }
            let end = found_close.unwrap_or(i);
            out.push_str(&s[start..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'|' {
            out.push('\\');
            out.push('|');
            i += 1;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn block_has_effective_spans(block: &Block) -> bool {
    block.spans.iter().any(|sp| {
        if sp.marks == InlineMarks::RAW_HTML {
            is_valid_inline_raw_html(&block.text[sp.range.clone()])
        } else if sp.marks == InlineMarks::MATH {
            is_serializable_math_at(&block.text, &sp.range)
        } else {
            true
        }
    })
}

fn serialize_paragraph_block(
    block: &Block,
    defined_refs: &DefinedRefUrls<'_>,
    after_table: bool,
    out: &mut String,
) {
    let esc_dollar = block_needs_dollar_escape(block);
    if !block_has_effective_spans(block)
        && block.footnote_refs.is_empty()
        && block.images.is_empty()
        && block.emojis.is_empty()
        && let Some((leading_spaces, ch, fence_len, _)) = parse_code_fence_with_offset(&block.text)
    {
        let fence_end = leading_spaces + fence_len;
        let rest = &block.text[fence_end..];
        if !rest.contains(ch) {
            out.push('\\');
            out.push_str(&block.text[..fence_end]);
            escape_inline_text(rest, esc_dollar, out);
            if block.hard_break {
                out.push_str("  ");
            }
            return;
        }
    }
    let mut rendered = String::with_capacity(block.text.len() + 8);
    serialize_block_inline(block, defined_refs, &mut rendered);
    if block.hard_break {
        rendered.push_str("  ");
    }
    if let Some((id, _)) = parse_footnote_def_prefix(&rendered) {
        let colon_pos = 2 + id.len() + 1;
        rendered.insert(colon_pos, '\\');
    }
    if starts_html_block(&rendered).is_some() {
        // Escape leading `<` (after 0..=3 spaces) so Paragraph with RAW_HTML doesn't mutate to HtmlBlock.
        let lead_sp = rendered.bytes().take_while(|&b| b == b' ').count();
        if rendered.as_bytes().get(lead_sp) == Some(&b'<') {
            rendered.insert(lead_sp, '\\');
        }
    }
    if after_table && has_unescaped_pipe_outside_code(&rendered) {
        rendered = escape_pipes_outside_code(&rendered);
    }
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
    is_thematic_break(text)
        || parse_setext_underline(text).is_some()
        || parse_atx_heading(text).is_some()
        || parse_callout_header(text).is_some()
        || parse_blockquote_prefix(text).is_some()
        || text.starts_with(": ")
        || text.starts_with("    ")
        || text.starts_with('\t')
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || parse_checklist_prefix(trimmed).is_some()
        || parse_numbered_prefix(trimmed).is_some()
        || parse_code_fence(text).is_some()
        || parse_math_fence(text).is_some()
        || parse_single_line_math_block(text).is_some()
        || parse_link_ref_def(text).is_some()
        || parse_table_delimiter_row(text).is_some()
        || starts_html_block(text).is_some()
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

pub(crate) fn serialize_inline_with_atoms(
    text: &str,
    spans: &[InlineSpan],
    footnote_refs: &[FootnoteRef],
    images: &[InlineImage],
    emojis: &[InlineEmoji],
    out: &mut String,
) {
    let empty_refs = DefinedRefUrls::new();
    let esc_dollar = text.bytes().filter(|&b| b == b'$').count() >= 2
        || spans.iter().any(|s| s.marks.contains(InlineMarks::MATH));
    serialize_inline_atoms(
        text,
        spans,
        footnote_refs,
        images,
        emojis,
        &empty_refs,
        esc_dollar,
        out,
    );
}

pub fn serialize_inline_with_footnotes(
    text: &str,
    spans: &[InlineSpan],
    footnote_refs: &[FootnoteRef],
    out: &mut String,
) {
    let empty_refs = DefinedRefUrls::new();
    let esc_dollar = text.bytes().filter(|&b| b == b'$').count() >= 2
        || spans.iter().any(|s| s.marks.contains(InlineMarks::MATH));
    serialize_inline_atoms(
        text,
        spans,
        footnote_refs,
        &[],
        &[],
        &empty_refs,
        esc_dollar,
        out,
    );
}

fn serialize_block_inline(block: &Block, defined_refs: &DefinedRefUrls<'_>, out: &mut String) {
    let esc_dollar = block_needs_dollar_escape(block);
    serialize_inline_atoms(
        &block.text,
        &block.spans,
        &block.footnote_refs,
        &block.images,
        &block.emojis,
        defined_refs,
        esc_dollar,
        out,
    );
}

enum AtomRef<'a> {
    Footnote(&'a FootnoteRef),
    Image(&'a InlineImage),
}

impl<'a> AtomRef<'a> {
    fn range(&self) -> std::ops::Range<usize> {
        match self {
            Self::Footnote(r) => r.range.clone(),
            Self::Image(img) => img.range.clone(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn serialize_inline_atoms(
    text: &str,
    spans: &[InlineSpan],
    footnote_refs: &[FootnoteRef],
    images: &[InlineImage],
    emojis: &[InlineEmoji],
    defined_refs: &DefinedRefUrls<'_>,
    esc_dollar: bool,
    out: &mut String,
) {
    if footnote_refs.is_empty() && images.is_empty() {
        serialize_inline_plain(text, spans, emojis, defined_refs, esc_dollar, out);
        return;
    }
    let mut atoms: Vec<AtomRef<'_>> = Vec::with_capacity(footnote_refs.len() + images.len());
    for r in footnote_refs {
        atoms.push(AtomRef::Footnote(r));
    }
    for img in images {
        atoms.push(AtomRef::Image(img));
    }
    atoms.sort_unstable_by_key(|a| a.range().start);

    let mut cursor = 0usize;
    let mut span_ix = 0usize;
    let mut em_ix = 0usize;
    for atom in atoms {
        let range = atom.range();
        if range.start > cursor {
            let sub_text = &text[cursor..range.start];
            let sub_spans = slice_spans_sorted(spans, &mut span_ix, cursor, range.start);
            let sub_emojis = slice_emojis_sorted(emojis, &mut em_ix, cursor, range.start);
            serialize_inline_plain(
                sub_text,
                &sub_spans,
                &sub_emojis,
                defined_refs,
                esc_dollar,
                out,
            );
        }
        match atom {
            AtomRef::Footnote(r) => {
                out.push_str("[^");
                out.push_str(&r.id);
                out.push(']');
            }
            AtomRef::Image(img) => {
                out.push_str("![");
                escape_image_alt(&img.alt, out);
                out.push_str("](");
                escape_url(&img.url, out);
                if let Some(ref t) = img.title {
                    out.push_str(" \"");
                    escape_quoted_title(t, out);
                    out.push('"');
                }
                out.push(')');
            }
        }
        cursor = range.end;
    }
    if cursor < text.len() {
        let sub_text = &text[cursor..];
        let sub_spans = slice_spans_sorted(spans, &mut span_ix, cursor, text.len());
        let sub_emojis = slice_emojis_sorted(emojis, &mut em_ix, cursor, text.len());
        serialize_inline_plain(
            sub_text,
            &sub_spans,
            &sub_emojis,
            defined_refs,
            esc_dollar,
            out,
        );
    }
}

fn slice_emojis_sorted(
    emojis: &[InlineEmoji],
    em_ix: &mut usize,
    start: usize,
    end: usize,
) -> Vec<InlineEmoji> {
    while *em_ix < emojis.len() && emojis[*em_ix].range.end <= start {
        *em_ix += 1;
    }
    let mut out = Vec::new();
    let mut scan = *em_ix;
    while scan < emojis.len() && emojis[scan].range.start < end {
        let em = &emojis[scan];
        if em.range.start >= start && em.range.end <= end {
            out.push(InlineEmoji {
                shortcode: em.shortcode.clone(),
                range: (em.range.start - start)..(em.range.end - start),
            });
        }
        scan += 1;
    }
    out
}

fn slice_spans_sorted(
    spans: &[InlineSpan],
    span_ix: &mut usize,
    start: usize,
    end: usize,
) -> Vec<InlineSpan> {
    while *span_ix < spans.len() && spans[*span_ix].range.end <= start {
        *span_ix += 1;
    }
    let mut out = Vec::new();
    let mut scan = *span_ix;
    while scan < spans.len() && spans[scan].range.start < end {
        let sp = &spans[scan];
        let s = sp.range.start.max(start);
        let e = sp.range.end.min(end);
        if s < e {
            out.push(InlineSpan {
                range: (s - start)..(e - start),
                marks: sp.marks,
                link: sp.link.clone(),
                link_ref: sp.link_ref.clone(),
            });
        }
        scan += 1;
    }
    out
}

fn write_link_tail(
    url: &str,
    link_ref: Option<&str>,
    defined_refs: &DefinedRefUrls<'_>,
    out: &mut String,
) {
    if let Some(ref_raw) = link_ref {
        let norm = normalize_link_ref_label(ref_raw);
        if defined_refs.get(&norm).copied() == Some(url) {
            out.push_str("][");
            out.push_str(ref_raw);
            out.push(']');
            return;
        }
    }
    out.push_str("](");
    escape_url(url, out);
    out.push(')');
}

type InlineSeg<'a> = (
    std::ops::Range<usize>,
    InlineMarks,
    Option<&'a str>,
    Option<&'a str>,
);

fn serialize_inline_plain(
    text: &str,
    spans: &[InlineSpan],
    emojis: &[InlineEmoji],
    defined_refs: &DefinedRefUrls<'_>,
    esc_dollar: bool,
    out: &mut String,
) {
    let mut segs: Vec<InlineSeg<'_>> = Vec::new();
    fn push_seg<'a>(
        segs: &mut Vec<InlineSeg<'a>>,
        range: std::ops::Range<usize>,
        marks: InlineMarks,
        link: Option<&'a str>,
        link_ref: Option<&'a str>,
    ) {
        if range.is_empty() {
            return;
        }
        if let Some(last) = segs.last_mut()
            && last.0.end == range.start
            && last.1 == marks
            && last.2 == link
            && last.3 == link_ref
        {
            last.0.end = range.end;
            return;
        }
        segs.push((range, marks, link, link_ref));
    }
    let mut cursor = 0;
    for span in spans {
        if span.range.start > cursor {
            push_seg(
                &mut segs,
                cursor..span.range.start,
                InlineMarks::NONE,
                None,
                None,
            );
        }
        let effective_marks = if (span.marks == InlineMarks::RAW_HTML
            && !is_valid_inline_raw_html(&text[span.range.clone()]))
            || (span.marks == InlineMarks::MATH && !is_serializable_math_at(text, &span.range))
        {
            InlineMarks::NONE
        } else {
            span.marks
        };
        let effective_link_ref = span.link_ref.as_deref().filter(|r| {
            span.link
                .as_deref()
                .is_some_and(|u| defined_refs.get(&normalize_link_ref_label(r)).copied() == Some(u))
        });
        push_seg(
            &mut segs,
            span.range.clone(),
            effective_marks,
            span.link.as_deref(),
            effective_link_ref,
        );
        cursor = span.range.end;
    }
    if cursor < text.len() {
        push_seg(&mut segs, cursor..text.len(), InlineMarks::NONE, None, None);
    }

    let mut i = 0;
    while i < segs.len() {
        if segs[i].1.contains(InlineMarks::CODE) {
            write_code_span(&text[segs[i].0.clone()], out);
            i += 1;
            continue;
        }
        if segs[i].1.contains(InlineMarks::MATH) {
            let seg = &text[segs[i].0.clone()];
            if is_serializable_math_at(text, &segs[i].0) {
                out.push('$');
                out.push_str(seg);
                out.push('$');
            } else {
                escape_inline_text(seg, esc_dollar, out);
            }
            i += 1;
            continue;
        }
        if segs[i].1.contains(InlineMarks::RAW_HTML) {
            let seg = &text[segs[i].0.clone()];
            if is_valid_inline_raw_html(seg) {
                out.push_str(seg);
            } else {
                escape_inline_text(seg, esc_dollar, out);
            }
            i += 1;
            continue;
        }
        if let Some(url) = segs[i].2 {
            let ref_lbl = segs[i].3;
            let start = i;
            while i < segs.len()
                && segs[i].2 == Some(url)
                && segs[i].3 == ref_lbl
                && !segs[i].1.is_exclusive()
            {
                i += 1;
            }
            // Prevent trailing unescaped `!` from fusing with `[label](url)` into `![alt](url)`.
            if out.ends_with('!') {
                let bs = out[..out.len() - 1]
                    .bytes()
                    .rev()
                    .take_while(|&b| b == b'\\')
                    .count();
                if bs.is_multiple_of(2) {
                    let pos = out.len() - 1;
                    out.insert(pos, '\\');
                }
            }
            out.push('[');
            serialize_marks_layer(text, &segs[start..i], emojis, 0, esc_dollar, out);
            write_link_tail(url, ref_lbl, defined_refs, out);
            continue;
        }
        let start = i;
        while i < segs.len() && segs[i].2.is_none() && !segs[i].1.is_exclusive() {
            i += 1;
        }
        serialize_marks_layer(text, &segs[start..i], emojis, 0, esc_dollar, out);
    }
}

fn serialize_marks_layer(
    text: &str,
    segs: &[InlineSeg<'_>],
    emojis: &[InlineEmoji],
    layer: usize,
    esc_dollar: bool,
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
        for (range, _, _, _) in segs {
            escape_inline_text_with_emojis(text, range.clone(), emojis, esc_dollar, out);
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
            serialize_marks_layer(text, &segs[start..i], emojis, layer + 1, esc_dollar, out);
            out.push_str(delim);
        } else {
            let start = i;
            while i < segs.len() && !segs[i].1.contains(mark) {
                i += 1;
            }
            serialize_marks_layer(text, &segs[start..i], emojis, layer + 1, esc_dollar, out);
        }
    }
}

fn escape_inline_text_with_emojis(
    text: &str,
    range: std::ops::Range<usize>,
    emojis: &[InlineEmoji],
    esc_dollar: bool,
    out: &mut String,
) {
    if emojis.is_empty() {
        escape_inline_text(&text[range], esc_dollar, out);
        return;
    }
    let idx = emojis.partition_point(|em| em.range.end <= range.start);
    let mut pos = range.start;
    for em in &emojis[idx..] {
        if em.range.start >= range.end {
            break;
        }
        if em.range.start >= pos && em.range.end <= range.end {
            if em.range.start > pos {
                escape_inline_text(&text[pos..em.range.start], esc_dollar, out);
            }
            out.push(':');
            out.push_str(&em.shortcode);
            out.push(':');
            pos = em.range.end;
        }
    }
    if pos < range.end {
        escape_inline_text(&text[pos..range.end], esc_dollar, out);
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

fn needs_colon_emoji_escape(s: &str, colon_pos: usize) -> bool {
    let after = &s[colon_pos + 1..];
    let bytes = after.as_bytes();
    let max_scan = bytes.len().min(MAX_EMOJI_SHORTCODE_BYTES + 1);
    let mut k = 0;
    while k < max_scan {
        if bytes[k] == b':' {
            return k > 0 && emoji_glyph(&after[..k]).is_some();
        }
        if !is_valid_emoji_shortcode_byte(bytes[k]) {
            return false;
        }
        k += 1;
    }
    // If valid shortcode chars reach segment end and form a known shortcode, escape `:` to prevent
    // fusing with an adjacent `:emoji:` atom.
    k == bytes.len() && k > 0 && emoji_glyph(after).is_some()
}

fn escape_inline_text(s: &str, esc_dollar: bool, out: &mut String) {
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
            '!' => {
                // Escape `!` before `[` to prevent colliding with `![img](url)`.
                if bytes.get(next_pos) == Some(&b'[') {
                    out.push('\\');
                }
                out.push('!');
            }
            '_' => {
                // Keep intraword `snake_case` unescaped when strictly between two alphanumeric chars.
                let prev_alnum = i > 0
                    && s[..i]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric);
                let next_alnum = next_pos < bytes.len()
                    && s[next_pos..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric);
                if !(prev_alnum && next_alnum) {
                    out.push('\\');
                }
                out.push('_');
            }
            '$' => {
                let is_double = (i > 0 && bytes[i - 1] == b'$')
                    || (next_pos < bytes.len() && bytes[next_pos] == b'$');
                if esc_dollar || is_double {
                    out.push('\\');
                }
                out.push('$');
            }
            ':' => {
                if needs_colon_emoji_escape(s, i) {
                    out.push('\\');
                }
                out.push(':');
            }
            '=' => {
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

fn escape_image_alt(alt: &str, out: &mut String) {
    for ch in alt.chars() {
        if matches!(ch, '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn escape_quoted_title(title: &str, out: &mut String) {
    for ch in title.chars() {
        if matches!(ch, '\\' | '"') {
            out.push('\\');
        }
        out.push(ch);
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
