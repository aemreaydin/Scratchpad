use super::parse_inline::{LinkRefMap, parse_inline_full};
use super::serialize::needs_leading_block_escape;
use crate::editor::{is_safe_url, normalize_link_ref_label};
use crate::model::{
    Block, BlockKind, CalloutKind, FootnoteRef, InlineEmoji, InlineImage, InlineSpan,
    MAX_LIST_INDENT, TableAlign, is_valid_footnote_id,
};

pub(super) fn parse_checklist_prefix(s: &str) -> Option<(bool, &str)> {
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

pub(super) fn parse_code_fence_with_offset(
    line: &str,
) -> Option<(usize, char, usize, Option<String>)> {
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

pub(super) fn parse_math_fence(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let count = rest.bytes().take_while(|&b| b == b'$').count();
    if count < 2 {
        return None;
    }
    if rest[count..].bytes().all(|b| b == b' ' || b == b'\t') {
        Some(count)
    } else {
        None
    }
}

pub(super) fn parse_single_line_math_block(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = line[leading_spaces..].trim_end_matches([' ', '\t']);
    let inner = trimmed.strip_prefix("$$")?.strip_suffix("$$")?;
    let body = inner.trim();
    if body.is_empty() || body.contains("$$") {
        return None;
    }
    Some(body)
}

pub(super) fn parse_atx_heading(line: &str) -> Option<(u8, &str)> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    rest[hashes..]
        .strip_prefix(' ')
        .map(|body| (hashes as u8, body))
}

pub(super) fn parse_setext_underline(line: &str) -> Option<u8> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let first = *rest.as_bytes().first()?;
    if first != b'=' && first != b'-' {
        return None;
    }
    let run = rest.bytes().take_while(|&b| b == first).count();
    if run == 0 {
        return None;
    }
    // Single `- ` is an empty bullet list item, not a Setext H2 underline.
    if first == b'-' && run == 1 && !rest[run..].is_empty() {
        return None;
    }
    if rest[run..].bytes().all(|b| b == b' ' || b == b'\t') {
        Some(if first == b'=' { 1 } else { 2 })
    } else {
        None
    }
}

pub(super) fn is_thematic_break(line: &str) -> bool {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let rest = &line[leading_spaces..];
    let Some(&first) = rest.as_bytes().first() else {
        return false;
    };
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &b in rest.as_bytes() {
        if b == first {
            count += 1;
        } else if b != b' ' && b != b'\t' {
            return false;
        }
    }
    count >= 3
}

pub(super) fn parse_callout_header(line: &str) -> Option<(CalloutKind, &str)> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let after_gt = line[leading_spaces..].strip_prefix('>')?;
    let after_sp = after_gt.strip_prefix(' ').unwrap_or(after_gt);
    let after_open = after_sp.strip_prefix("[!")?;
    let close_rel = after_open
        .as_bytes()
        .iter()
        .take(16)
        .position(|&b| b == b']')?;
    let kind = CalloutKind::from_tag(&after_open[..close_rel])?;
    let after_close = &after_open[close_rel + 1..];
    if after_close.is_empty() {
        Some((kind, ""))
    } else if let Some(rest) = after_close.strip_prefix(' ') {
        Some((kind, rest))
    } else {
        None
    }
}

pub(super) fn parse_blockquote_prefix(line: &str) -> Option<(u8, &str)> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let mut rest = &line[leading_spaces..];
    if !rest.starts_with('>') {
        return None;
    }
    let mut depth = 0u8;
    while depth < crate::MAX_BLOCKQUOTE_DEPTH {
        if let Some(after_gt) = rest.strip_prefix('>') {
            depth += 1;
            rest = after_gt.strip_prefix(' ').unwrap_or(after_gt);
        } else {
            break;
        }
    }
    Some((depth, rest))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HtmlBlockKind {
    Type1, // <pre, <script, <style, <textarea
    Type2, // <!--
    Type3, // <?
    Type4, // <!A
    Type5, // <![CDATA[
    Type6, // Standard block HTML tag (closed by blank line)
    Type7, // Standalone single-line open/close tag
}

const HTML_TYPE1_TAGS: &[&str] = &["pre", "script", "style", "textarea"];
const HTML_TYPE6_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

fn extract_ascii_tag_name(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let len = bytes
        .iter()
        .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'-')
        .count();
    Some((&s[..len], &s[len..]))
}

pub(super) fn starts_html_block(line: &str) -> Option<HtmlBlockKind> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    if !rest.starts_with('<') {
        return None;
    }
    if rest.starts_with("<!--") {
        return Some(HtmlBlockKind::Type2);
    }
    if rest.starts_with("<?") {
        return Some(HtmlBlockKind::Type3);
    }
    if rest.starts_with("<![CDATA[") {
        return Some(HtmlBlockKind::Type5);
    }
    if rest.len() >= 3 && rest.starts_with("<!") && rest.as_bytes()[2].is_ascii_alphabetic() {
        return Some(HtmlBlockKind::Type4);
    }
    let after_lt = &rest[1..];
    let (is_close, tag_src) = if let Some(s) = after_lt.strip_prefix('/') {
        (true, s)
    } else {
        (false, after_lt)
    };
    let (tag, after_tag) = extract_ascii_tag_name(tag_src)?;
    let lower = tag.to_ascii_lowercase();
    let valid_delim = after_tag.is_empty()
        || matches!(after_tag.as_bytes()[0], b' ' | b'\t' | b'>')
        || after_tag.starts_with("/>");
    if !is_close
        && HTML_TYPE1_TAGS.contains(&lower.as_str())
        && (after_tag.is_empty() || matches!(after_tag.as_bytes()[0], b' ' | b'\t' | b'>'))
    {
        return Some(HtmlBlockKind::Type1);
    }
    if HTML_TYPE6_TAGS.contains(&lower.as_str()) && valid_delim {
        return Some(HtmlBlockKind::Type6);
    }
    // Type 7: complete single open or close tag followed only by whitespace.
    let trimmed = rest.trim_end_matches([' ', '\t']);
    if trimmed.ends_with('>') && trimmed.len() >= 3 {
        let inner = &trimmed[1..trimmed.len() - 1];
        if !inner.contains('<') && !inner.contains('>') {
            // Do not match angle autolinks (`<https://...>`, `<user@domain.tld>`).
            if !inner.contains("://") && !inner.starts_with("mailto:") && !inner.contains('@') {
                return Some(HtmlBlockKind::Type7);
            }
        }
    }
    None
}

fn closes_html_block(kind: HtmlBlockKind, line: &str) -> bool {
    match kind {
        HtmlBlockKind::Type1 => {
            let lower = line.to_ascii_lowercase();
            lower.contains("</pre>")
                || lower.contains("</script>")
                || lower.contains("</style>")
                || lower.contains("</textarea>")
        }
        HtmlBlockKind::Type2 => line.contains("-->"),
        HtmlBlockKind::Type3 => line.contains("?>"),
        HtmlBlockKind::Type4 => line.contains('>'),
        HtmlBlockKind::Type5 => line.contains("]]>"),
        HtmlBlockKind::Type6 => false, // Closed by blank line before pushing
        HtmlBlockKind::Type7 => true,  // Single line only
    }
}

fn strip_4_space_or_tab(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("    ") {
        Some(rest)
    } else {
        line.strip_prefix('\t')
    }
}

fn active_footnote_id(blocks: &[Block]) -> Option<String> {
    let last = blocks.last()?;
    match &last.kind {
        BlockKind::FootnoteDef { id } | BlockKind::FootnoteCont { id } => Some(id.clone()),
        BlockKind::Paragraph if last.text.is_empty() && blocks.len() >= 2 => {
            match &blocks[blocks.len() - 2].kind {
                BlockKind::FootnoteDef { id } | BlockKind::FootnoteCont { id } => Some(id.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_list_or_checklist_line(line: &str) -> bool {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    let after_indent = &line[leading_spaces..];
    parse_checklist_prefix(after_indent).is_some()
        || after_indent.starts_with("- ")
        || after_indent.starts_with("* ")
        || after_indent.starts_with("+ ")
        || parse_numbered_prefix(after_indent).is_some()
}

fn strip_hard_break_suffix(raw: &str, has_next_line: bool) -> (&str, bool) {
    if !has_next_line {
        return (raw, false);
    }
    if let Some(before) = raw.strip_suffix("  ")
        && !before.is_empty()
    {
        return (before, true);
    }
    if let Some(before) = raw.strip_suffix('\\')
        && !before.is_empty()
    {
        // Only treat trailing `\` as hard break if preceded by an even number of backslashes.
        let trailing_bs = before.bytes().rev().take_while(|&b| b == b'\\').count();
        if trailing_bs.is_multiple_of(2) {
            return (before, true);
        }
    }
    (raw, false)
}

/// Parses a CommonMark §4.7 link reference definition `[label]: url ["title"]`.
pub(super) fn parse_link_ref_def(line: &str) -> Option<(String, String, Option<String>)> {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    if !rest.starts_with('[') || rest.starts_with("[^") {
        return None;
    }
    let after_open = &rest[1..];
    let max_scan = after_open.len().min(crate::MAX_LINK_REF_LABEL_BYTES + 1);
    let mut close_rel = None;
    for (k, &b) in after_open.as_bytes()[..max_scan].iter().enumerate() {
        if b == b']' {
            close_rel = Some(k);
            break;
        }
        if b == b'[' {
            return None;
        }
    }
    let cr = close_rel?;
    let label = after_open[..cr].trim();
    if label.is_empty() || label.len() > crate::MAX_LINK_REF_LABEL_BYTES {
        return None;
    }
    let after_close = &after_open[cr + 1..];
    let after_colon = after_close
        .strip_prefix(':')?
        .trim_start_matches([' ', '\t']);
    if after_colon.is_empty() {
        return None;
    }
    let (raw_dest, after_dest) = if let Some(after_lt) = after_colon.strip_prefix('<') {
        let gt = after_lt.find('>')?;
        (&after_lt[..gt], &after_lt[gt + 1..])
    } else {
        let end = after_colon
            .find(|c: char| c.is_whitespace())
            .unwrap_or(after_colon.len());
        (&after_colon[..end], &after_colon[end..])
    };
    if !is_safe_url(raw_dest) {
        return None;
    }
    let tail = after_dest.trim();
    let title = if tail.is_empty() {
        None
    } else {
        let tb = tail.as_bytes();
        let (open_q, close_q) = match tb[0] {
            b'"' => (b'"', b'"'),
            b'\'' => (b'\'', b'\''),
            b'(' => (b'(', b')'),
            _ => return None,
        };
        if tb.len() < 2 || *tb.last()? != close_q {
            return None;
        }
        let inner = &tail[1..tail.len() - 1];
        if inner.len() > crate::MAX_IMAGE_TITLE_BYTES {
            return None;
        }
        let mut unescaped = String::with_capacity(inner.len());
        let ib = inner.as_bytes();
        let mut k = 0;
        while k < ib.len() {
            if ib[k] == b'\\'
                && k + 1 < ib.len()
                && (ib[k + 1] == close_q || ib[k + 1] == b'\\' || ib[k + 1] == open_q)
            {
                unescaped.push(ib[k + 1] as char);
                k += 2;
                continue;
            }
            if ib[k] == close_q {
                return None;
            }
            let ch = inner[k..].chars().next()?;
            unescaped.push(ch);
            k += ch.len_utf8();
        }
        Some(unescaped)
    };
    Some((label.to_owned(), raw_dest.to_owned(), title))
}

fn collect_link_ref_defs(lines: &[&str]) -> LinkRefMap {
    let mut map = LinkRefMap::new();
    let mut active_fence: Option<(char, usize)> = None;
    let mut active_math: Option<usize> = None;
    let mut active_html: Option<HtmlBlockKind> = None;

    for &line in lines {
        if let Some((fch, flen)) = active_fence {
            if is_closing_code_fence(line, fch, flen) {
                active_fence = None;
            }
            continue;
        }
        if let Some(mlen) = active_math {
            if parse_math_fence(line).is_some_and(|n| n >= mlen) {
                active_math = None;
            }
            continue;
        }
        if let Some(hkind) = active_html {
            if hkind == HtmlBlockKind::Type6
                && (line.trim().is_empty() || parse_link_ref_def(line).is_some())
            {
                active_html = None;
            } else {
                if closes_html_block(hkind, line) {
                    active_html = None;
                }
                continue;
            }
        }
        if let Some((fch, flen, _)) = parse_code_fence(line) {
            active_fence = Some((fch, flen));
            continue;
        }
        if let Some(mlen) = parse_math_fence(line) {
            active_math = Some(mlen);
            continue;
        }
        if let Some(hkind) = starts_html_block(line) {
            if !closes_html_block(hkind, line) {
                active_html = Some(hkind);
            }
            continue;
        }
        if map.len() < crate::MAX_LINK_REF_DEFS
            && let Some((label, dest, title)) = parse_link_ref_def(line)
        {
            let norm = normalize_link_ref_label(&label);
            // CommonMark §4.7: first definition wins.
            map.entry(norm).or_insert((dest, title));
        }
    }
    map
}

/// Returns true if `line` contains an unescaped `|` outside backtick code spans (O(n) worst-case).
pub(super) fn has_unescaped_pipe_outside_code(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut failed_tick_lens = std::collections::HashSet::<usize>::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'|' {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - start;
            if !failed_tick_lens.contains(&tick_len) {
                let mut j = i;
                let mut found_close = None;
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
                if let Some(end) = found_close {
                    i = end;
                } else {
                    failed_tick_lens.insert(tick_len);
                }
            }
            continue;
        }
        if bytes[i] == b'|' {
            return true;
        }
        i += 1;
    }
    false
}

/// Splits a GFM table row into at most `max_cells` trimmed cell strings using bijective `\|` unescaping.
pub(super) fn split_table_cells(line: &str, max_cells: usize) -> Vec<String> {
    let trimmed = line.trim();
    let bytes = trimmed.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();
    if bytes.first() == Some(&b'|') {
        start = 1;
    }
    if end > start && bytes[end - 1] == b'|' {
        let mut bs = 0usize;
        let mut p = end - 1;
        while p > start && bytes[p - 1] == b'\\' {
            bs += 1;
            p -= 1;
        }
        if bs.is_multiple_of(2) {
            end -= 1;
        }
    }
    let inner = &trimmed[start..end];
    let ib = inner.as_bytes();
    let mut cells = Vec::with_capacity(max_cells.min(crate::MAX_TABLE_COLS + 1));
    let mut cur = String::new();
    let mut i = 0;
    while i < ib.len() {
        if ib[i] == b'\\' && i + 1 < ib.len() && ib[i + 1] == b'|' {
            cur.push('|');
            i += 2;
            continue;
        }
        if ib[i] == b'|' {
            cells.push(cur.trim().to_owned());
            cur.clear();
            if cells.len() >= max_cells {
                return cells;
            }
            i += 1;
            continue;
        }
        let ch = inner[i..].chars().next().unwrap();
        cur.push(ch);
        i += ch.len_utf8();
    }
    if cells.len() < max_cells {
        cells.push(cur.trim().to_owned());
    }
    cells
}

/// Parses a GFM §4.10 delimiter row (must contain at least one `|` so bare `---` stays Setext H2).
pub(crate) fn parse_table_delimiter_row(line: &str) -> Option<Vec<TableAlign>> {
    if !line.contains('|') {
        return None;
    }
    let cells = split_table_cells(line, crate::MAX_TABLE_COLS + 1);
    if cells.is_empty() || cells.len() > crate::MAX_TABLE_COLS {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in &cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let mid = c.strip_prefix(':').unwrap_or(c);
        let mid = mid.strip_suffix(':').unwrap_or(mid);
        if mid.is_empty() || !mid.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => TableAlign::Center,
            (true, false) => TableAlign::Left,
            (false, true) => TableAlign::Right,
            (false, false) => TableAlign::None,
        });
    }
    Some(aligns)
}

fn build_table_row_block(
    is_header: bool,
    alignments: Vec<TableAlign>,
    raw_cells: &[String],
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> Block {
    let cols = alignments.len();
    let mut text = String::new();
    let mut spans: Vec<InlineSpan> = Vec::new();
    let mut footnote_refs: Vec<FootnoteRef> = Vec::new();
    let mut images: Vec<InlineImage> = Vec::new();
    let mut emojis: Vec<InlineEmoji> = Vec::new();

    for col in 0..cols {
        if col > 0 {
            text.push('\t');
        }
        let base = text.len();
        if let Some(raw_cell) = raw_cells.get(col) {
            let parsed = parse_inline_full(raw_cell, link_refs, expanded_ref_bytes);
            // Normalize any `\t`, `\r`, `\n` inside cell text to space so `\t` is strictly cell delimiter.
            for ch in parsed.text.chars() {
                if matches!(ch, '\t' | '\r' | '\n') {
                    text.push(' ');
                } else {
                    text.push(ch);
                }
            }
            for mut sp in parsed.spans {
                sp.range = (sp.range.start + base)..(sp.range.end + base);
                spans.push(sp);
            }
            for mut r in parsed.footnote_refs {
                r.range = (r.range.start + base)..(r.range.end + base);
                footnote_refs.push(r);
            }
            for mut img in parsed.images {
                img.range = (img.range.start + base)..(img.range.end + base);
                images.push(img);
            }
            for mut em in parsed.emojis {
                em.range = (em.range.start + base)..(em.range.end + base);
                emojis.push(em);
            }
        }
    }

    let mut block = Block {
        kind: BlockKind::TableRow {
            is_header,
            alignments,
        },
        text,
        spans,
        footnote_refs,
        images,
        emojis,
        hard_break: false,
        word_count: 0,
        char_count: 0,
    };
    block.normalize_spans();
    block.recompute_counts();
    block
}

fn starts_table_at(lines: &[&str], idx: usize) -> Option<(Vec<String>, Vec<TableAlign>)> {
    if idx + 1 >= lines.len() {
        return None;
    }
    let header_line = lines[idx];
    let delim_line = lines[idx + 1];
    if interrupts_table(header_line) || !has_unescaped_pipe_outside_code(header_line) {
        return None;
    }
    let aligns = parse_table_delimiter_row(delim_line)?;
    let header_cells = split_table_cells(header_line, crate::MAX_TABLE_COLS + 1);
    if header_cells.len() == aligns.len() {
        Some((header_cells, aligns))
    } else {
        None
    }
}

fn interrupts_table(line: &str) -> bool {
    line.trim().is_empty()
        || parse_code_fence(line).is_some()
        || parse_math_fence(line).is_some()
        || parse_single_line_math_block(line).is_some()
        || parse_atx_heading(line).is_some()
        || parse_callout_header(line).is_some()
        || parse_blockquote_prefix(line).is_some()
        || is_thematic_break(line)
        || parse_footnote_def_prefix(line).is_some()
        || parse_link_ref_def(line).is_some()
        || line.starts_with(": ")
        || starts_html_block(line).is_some()
        || is_list_or_checklist_line(line)
}

pub fn from_markdown(input: &str) -> Vec<Block> {
    let normalized = normalize_line_endings(input);
    if normalized.is_empty() {
        return vec![Block::paragraph("")];
    }

    let lines: Vec<&str> = normalized.split('\n').collect();
    let link_refs = collect_link_ref_defs(&lines);
    let mut expanded_ref_bytes = 0usize;
    let mut blocks: Vec<Block> = Vec::with_capacity(lines.len());
    let mut active_fence: Option<(char, usize, Option<String>, usize)> = None;
    let mut active_math: Option<(usize, usize)> = None; // (fence_len, lines_in_math)
    let mut active_html: Option<HtmlBlockKind> = None;
    let mut active_callout: Option<(CalloutKind, bool)> = None; // (kind, emitted_any)
    let mut active_table: Option<Vec<TableAlign>> = None;
    let mut skip_next = false;

    for (line_idx, &line) in lines.iter().enumerate() {
        if skip_next {
            skip_next = false;
            continue;
        }
        let has_next_line = line_idx + 1 < lines.len();

        // 1. Inside fenced code block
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

        // 2. Inside display math block ($$...$$)
        if let Some((mlen, lines_in_math)) = active_math {
            if parse_math_fence(line).is_some_and(|n| n >= mlen) {
                if lines_in_math == 0 {
                    blocks.push(Block::new(BlockKind::MathBlock, ""));
                }
                active_math = None;
            } else {
                blocks.push(Block::new(BlockKind::MathBlock, line));
                if let Some(ref mut st) = active_math {
                    st.1 += 1;
                }
            }
            continue;
        }

        // 3. Inside raw HTML block
        if let Some(hkind) = active_html {
            if hkind == HtmlBlockKind::Type6
                && (line.trim().is_empty() || parse_link_ref_def(line).is_some())
            {
                active_html = None;
                // Fall through to emit the blank paragraph or LinkRefDef normally.
            } else {
                blocks.push(Block::new(BlockKind::HtmlBlock, line));
                if closes_html_block(hkind, line) {
                    active_html = None;
                }
                continue;
            }
        }

        // 4. Active callout continuation or flush
        if let Some((ckind, emitted)) = active_callout {
            if let Some((new_kind, rest)) = parse_callout_header(line) {
                if !emitted {
                    blocks.push(Block::new(BlockKind::Callout { kind: ckind }, ""));
                }
                if rest.is_empty() {
                    active_callout = Some((new_kind, false));
                } else {
                    let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
                    blocks.push(build_block(
                        BlockKind::Callout { kind: new_kind },
                        body,
                        hb,
                        &link_refs,
                        &mut expanded_ref_bytes,
                    ));
                    active_callout = Some((new_kind, true));
                }
                continue;
            }
            if let Some((1, rest)) = parse_blockquote_prefix(line) {
                let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
                blocks.push(build_block(
                    BlockKind::Callout { kind: ckind },
                    body,
                    hb,
                    &link_refs,
                    &mut expanded_ref_bytes,
                ));
                active_callout = Some((ckind, true));
                continue;
            }
            if !emitted {
                blocks.push(Block::new(BlockKind::Callout { kind: ckind }, ""));
            }
            active_callout = None;
        }

        // 4b. Active GFM table body continuation (stops on blank, interruptor, or new table header)
        if let Some(ref aligns) = active_table {
            if starts_table_at(&lines, line_idx).is_none()
                && !interrupts_table(line)
                && has_unescaped_pipe_outside_code(line)
            {
                let cells = split_table_cells(line, aligns.len());
                blocks.push(build_table_row_block(
                    false,
                    aligns.clone(),
                    &cells,
                    &link_refs,
                    &mut expanded_ref_bytes,
                ));
                continue;
            }
            active_table = None;
        }

        // 4c. Start of a new GFM table (`header\ndelimiter`)
        if let Some((header_cells, aligns)) = starts_table_at(&lines, line_idx) {
            blocks.push(build_table_row_block(
                true,
                aligns.clone(),
                &header_cells,
                &link_refs,
                &mut expanded_ref_bytes,
            ));
            active_table = Some(aligns);
            skip_next = true;
            continue;
        }

        // 5. Opening code fence
        if let Some((fch, flen, lang)) = parse_code_fence(line) {
            active_fence = Some((fch, flen, lang, 0));
            continue;
        }

        // 6. Opening display math fence or single-line $$ expr $$
        if let Some(mlen) = parse_math_fence(line) {
            active_math = Some((mlen, 0));
            continue;
        }
        if let Some(body) = parse_single_line_math_block(line) {
            blocks.push(Block::new(BlockKind::MathBlock, body));
            continue;
        }

        // 7. Setext heading underline (only immediately after a non-empty Paragraph without hard_break)
        if let Some(level) = parse_setext_underline(line)
            && let Some(prev) = blocks.last_mut()
            && prev.kind == BlockKind::Paragraph
            && !prev.text.is_empty()
            && !prev.hard_break
        {
            prev.kind = BlockKind::Heading(level);
            continue;
        }

        // 8. Callout header `> [!KIND]`
        if let Some((ckind, rest)) = parse_callout_header(line) {
            if rest.is_empty() {
                active_callout = Some((ckind, false));
            } else {
                let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
                blocks.push(build_block(
                    BlockKind::Callout { kind: ckind },
                    body,
                    hb,
                    &link_refs,
                    &mut expanded_ref_bytes,
                ));
                active_callout = Some((ckind, true));
            }
            continue;
        }

        // 9. Link reference definition `[label]: url ["title"]`
        if let Some((label, dest, title)) = parse_link_ref_def(line) {
            blocks.push(Block::new(BlockKind::LinkRefDef { label, title }, dest));
            continue;
        }

        // 10. Block raw HTML (Types 1-7)
        if let Some(hkind) = starts_html_block(line) {
            blocks.push(Block::new(BlockKind::HtmlBlock, line));
            if !closes_html_block(hkind, line) {
                active_html = Some(hkind);
            }
            continue;
        }

        // 11. Multi-paragraph footnote continuation OR 4-space indented code block
        // (Checked AFTER list/checklist items so 4-space nested lists stay lists.)
        if !is_list_or_checklist_line(line)
            && let Some(stripped) = strip_4_space_or_tab(line)
        {
            if let Some(fn_id) = active_footnote_id(&blocks) {
                let unescaped = if let Some(after_bs) = stripped.strip_prefix('\\')
                    && needs_leading_block_escape(after_bs)
                {
                    after_bs
                } else {
                    stripped
                };
                let (body, hb) = strip_hard_break_suffix(unescaped, has_next_line);
                blocks.push(build_block(
                    BlockKind::FootnoteCont { id: fn_id },
                    body,
                    hb,
                    &link_refs,
                    &mut expanded_ref_bytes,
                ));
                continue;
            }
            let interrupts_para = blocks
                .last()
                .is_some_and(|b| b.kind == BlockKind::Paragraph && !b.text.is_empty());
            if !interrupts_para {
                blocks.push(Block::new(
                    BlockKind::CodeBlock { language: None },
                    stripped,
                ));
                continue;
            }
        }

        blocks.push(parse_line(
            line,
            has_next_line,
            &link_refs,
            &mut expanded_ref_bytes,
        ));
    }

    if let Some((_, _, flang, lines_in_fence)) = active_fence
        && lines_in_fence == 0
    {
        blocks.push(Block::new(BlockKind::CodeBlock { language: flang }, ""));
    }
    if let Some((_, lines_in_math)) = active_math
        && lines_in_math == 0
    {
        blocks.push(Block::new(BlockKind::MathBlock, ""));
    }
    if let Some((ckind, false)) = active_callout {
        blocks.push(Block::new(BlockKind::Callout { kind: ckind }, ""));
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

fn parse_line(
    line: &str,
    has_next_line: bool,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> Block {
    if is_thematic_break(line) {
        return Block::new(BlockKind::HorizontalRule, "");
    }
    if let Some((level, rest)) = parse_atx_heading(line) {
        return build_block(
            BlockKind::Heading(level),
            rest,
            false,
            link_refs,
            expanded_ref_bytes,
        );
    }
    if let Some((depth, rest)) = parse_blockquote_prefix(line) {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::Blockquote { depth },
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }
    if let Some(rest) = line.strip_prefix(": ") {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::DefinitionDesc,
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }
    if let Some((id, rest)) = parse_footnote_def_prefix(line) {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::FootnoteDef { id: id.to_owned() },
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }

    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    let indent = ((leading_spaces / 2) as u8).min(MAX_LIST_INDENT);
    let after_indent = &line[leading_spaces..];

    if let Some((checked, rest)) = parse_checklist_prefix(after_indent) {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::Checklist { indent, checked },
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }
    if let Some(rest) = after_indent
        .strip_prefix("- ")
        .or_else(|| after_indent.strip_prefix("* "))
        .or_else(|| after_indent.strip_prefix("+ "))
    {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::BulletList { indent },
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }
    if let Some(rest) = parse_numbered_prefix(after_indent) {
        let (body, hb) = strip_hard_break_suffix(rest, has_next_line);
        return build_block(
            BlockKind::NumberedList { indent },
            body,
            hb,
            link_refs,
            expanded_ref_bytes,
        );
    }

    // Paragraph: strip a single escape before any `\*(block_prefix)` run.
    let body_raw = if let Some(after_bs) = line.strip_prefix('\\')
        && needs_leading_block_escape(after_bs)
    {
        after_bs
    } else {
        line
    };
    let (body, hb) = strip_hard_break_suffix(body_raw, has_next_line);
    build_block(
        BlockKind::Paragraph,
        body,
        hb,
        link_refs,
        expanded_ref_bytes,
    )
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

fn build_block(
    kind: BlockKind,
    raw: &str,
    hard_break: bool,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> Block {
    let parsed = parse_inline_full(raw, link_refs, expanded_ref_bytes);
    let mut block = Block {
        kind,
        text: parsed.text,
        spans: parsed.spans,
        footnote_refs: parsed.footnote_refs,
        images: parsed.images,
        emojis: parsed.emojis,
        hard_break,
        word_count: 0,
        char_count: 0,
    };
    block.normalize_spans();
    block.recompute_counts();
    block
}
