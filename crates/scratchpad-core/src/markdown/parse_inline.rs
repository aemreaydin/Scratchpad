use super::emoji::{MAX_EMOJI_SHORTCODE_BYTES, emoji_glyph, is_valid_emoji_shortcode_byte};
use crate::editor::{is_safe_image_source, is_safe_url, normalize_link_ref_label};
use crate::model::{
    FootnoteRef, InlineEmoji, InlineImage, InlineMarks, InlineSpan, is_valid_footnote_id,
};
use std::collections::HashMap;

pub(super) type LinkRefMap = HashMap<String, (String, Option<String>)>;

pub(super) struct ParsedInline {
    pub text: String,
    pub spans: Vec<InlineSpan>,
    pub footnote_refs: Vec<FootnoteRef>,
    pub images: Vec<InlineImage>,
    pub emojis: Vec<InlineEmoji>,
}

pub(super) fn parse_inline_full(
    raw: &str,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> ParsedInline {
    let mut out = ParsedInline {
        text: String::with_capacity(raw.len()),
        spans: Vec::new(),
        footnote_refs: Vec::new(),
        images: Vec::new(),
        emojis: Vec::new(),
    };
    parse_inline_segment(
        raw,
        InlineMarks::NONE,
        None,
        None,
        link_refs,
        expanded_ref_bytes,
        &mut out,
    );
    out
}

fn parse_footnote_ref_at(s: &str) -> Option<(&str, usize)> {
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
    Some((id, 2 + close_rel + 1))
}

fn parse_emoji_at(s: &str) -> Option<(&str, &'static str, usize)> {
    let after_open = s.strip_prefix(':')?;
    let bytes = after_open.as_bytes();
    let max_scan = bytes.len().min(MAX_EMOJI_SHORTCODE_BYTES + 1);
    let mut close_rel = None;
    for (k, &b) in bytes[..max_scan].iter().enumerate() {
        if b == b':' {
            close_rel = Some(k);
            break;
        }
        if !is_valid_emoji_shortcode_byte(b) {
            return None;
        }
    }
    let cr = close_rel?;
    if cr == 0 {
        return None;
    }
    let code = &after_open[..cr];
    let glyph = emoji_glyph(code)?;
    Some((code, glyph, 1 + cr + 1))
}

struct InlineScanCache {
    angle_fail_until: usize,
    html_comment_fail_until: usize,
    html_pi_fail_until: usize,
    html_decl_fail_until: usize,
    html_cdata_fail_until: usize,
    html_tag_fail_until: usize,
    link_skip_until: usize,
    image_skip_until: usize,
    no_close_bracket: bool,
    next_url_breaker: usize,
    no_close_bold: bool,
    no_close_dunder: bool,
    no_close_strike: bool,
    no_close_eq: bool,
    no_close_caret: bool,
    no_close_star: bool,
    no_close_under: bool,
    no_close_tilde: bool,
    tick_runs: Option<HashMap<usize, Vec<usize>>>,
    /// Pre-indexed `(pos, is_valid_close)` for all unescaped single `$` in `src`.
    dollar_positions: Option<Vec<(usize, bool)>>,
}

impl InlineScanCache {
    fn new() -> Self {
        Self {
            angle_fail_until: 0,
            html_comment_fail_until: 0,
            html_pi_fail_until: 0,
            html_decl_fail_until: 0,
            html_cdata_fail_until: 0,
            html_tag_fail_until: 0,
            link_skip_until: 0,
            image_skip_until: 0,
            no_close_bracket: false,
            next_url_breaker: 0,
            no_close_bold: false,
            no_close_dunder: false,
            no_close_strike: false,
            no_close_eq: false,
            no_close_caret: false,
            no_close_star: false,
            no_close_under: false,
            no_close_tilde: false,
            tick_runs: None,
            dollar_positions: None,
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

    fn ensure_tick_runs(&mut self, bytes: &[u8]) -> &HashMap<usize, Vec<usize>> {
        self.tick_runs.get_or_insert_with(|| {
            let mut map = HashMap::<usize, Vec<usize>>::new();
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

    fn ensure_dollar_positions(&mut self, src: &str) -> &[(usize, bool)] {
        self.dollar_positions.get_or_insert_with(|| {
            let bytes = src.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1 + src[i + 1..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if bytes[i] == b'$' {
                    let start = i;
                    while i < bytes.len() && bytes[i] == b'$' {
                        i += 1;
                    }
                    if i - start == 1 {
                        let prev_ws = start == 0
                            || src[..start]
                                .chars()
                                .next_back()
                                .is_some_and(char::is_whitespace);
                        let next_digit = bytes.get(start + 1).is_some_and(u8::is_ascii_digit);
                        out.push((start, !prev_ws && !next_digit));
                    }
                    continue;
                }
                i += src[i..].chars().next().map_or(1, char::len_utf8);
            }
            out
        })
    }
}

fn prev_char_before(src: &str, pos: usize) -> Option<char> {
    if pos == 0 {
        None
    } else {
        src[..pos].chars().next_back()
    }
}

fn next_char_after(src: &str, pos: usize) -> Option<char> {
    src[pos..].chars().next()
}

fn is_md_punctuation(ch: char) -> bool {
    ch.is_ascii_punctuation() || (!ch.is_alphanumeric() && !ch.is_whitespace())
}

/// CommonMark §6.2 underscore opener rule: cannot open intraword (`foo_bar_baz`).
fn can_underscore_open(src: &str, open_pos: usize, delim_len: usize) -> bool {
    let after = open_pos + delim_len;
    let Some(next) = next_char_after(src, after) else {
        return false;
    };
    if next.is_whitespace() {
        return false;
    }
    let prev = prev_char_before(src, open_pos);
    let prev_is_alnum = prev.is_some_and(char::is_alphanumeric);
    if prev_is_alnum {
        return false;
    }
    // Left-flanking check: if followed by punctuation, must be preceded by start/ws/punctuation.
    if is_md_punctuation(next) {
        return prev.is_none_or(|c| c.is_whitespace() || is_md_punctuation(c));
    }
    true
}

/// CommonMark §6.2 underscore closer rule: cannot close intraword (`foo_bar_baz`).
fn can_underscore_close(src: &str, close_pos: usize, delim_len: usize) -> bool {
    let Some(prev) = prev_char_before(src, close_pos) else {
        return false;
    };
    if prev.is_whitespace() {
        return false;
    }
    let next = next_char_after(src, close_pos + delim_len);
    if next.is_some_and(char::is_alphanumeric) {
        return false;
    }
    if is_md_punctuation(prev) {
        return next.is_none_or(|c| c.is_whitespace() || is_md_punctuation(c));
    }
    true
}

fn find_unescaped_underscore_close(
    src: &str,
    start_after_open: usize,
    delim_len: usize,
) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start_after_open;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + src[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == b'_' {
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'_' {
                i += 1;
            }
            let run_len = i - run_start;
            if delim_len == 2 && run_len >= 2 {
                let close_pos = if run_len == 3 {
                    run_start + 1
                } else {
                    run_start
                };
                if close_pos > start_after_open && can_underscore_close(src, close_pos, 2) {
                    return Some(close_pos - start_after_open);
                }
            } else if delim_len == 1 && (run_len == 1 || run_len >= 3) {
                let close_pos = run_start;
                if close_pos > start_after_open && can_underscore_close(src, close_pos, 1) {
                    return Some(close_pos - start_after_open);
                }
            }
            continue;
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn parse_inline_segment(
    src: &str,
    active_marks: InlineMarks,
    active_link: Option<&str>,
    active_link_ref: Option<&str>,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
    out: &mut ParsedInline,
) {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut cache = InlineScanCache::new();

    while i < bytes.len() {
        // 1. Backslash escape
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_ch = src[i + 1..].chars().next().unwrap();
            if matches!(
                next_ch,
                '\\' | '*'
                    | '~'
                    | '`'
                    | '['
                    | ']'
                    | '('
                    | ')'
                    | '<'
                    | '>'
                    | '='
                    | '^'
                    | ':'
                    | '_'
                    | '$'
                    | '!'
                    | '|'
                    | '-'
            ) {
                let start = out.text.len();
                out.text.push(next_ch);
                push_styled(
                    &mut out.spans,
                    start..out.text.len(),
                    active_marks,
                    active_link,
                    active_link_ref,
                    expanded_ref_bytes,
                );
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        // 2. Angle-bracket autolink (checked BEFORE inline raw HTML)
        if bytes[i] == b'<' && active_link.is_none() && i >= cache.angle_fail_until {
            match parse_angle_autolink_at_bounded(&src[i..]) {
                Ok((display, url, consumed)) => {
                    let start = out.text.len();
                    out.text.push_str(display);
                    push_styled(
                        &mut out.spans,
                        start..out.text.len(),
                        active_marks,
                        Some(&url),
                        None,
                        expanded_ref_bytes,
                    );
                    i += consumed;
                    continue;
                }
                Err(fail_at) => {
                    cache.angle_fail_until = cache.angle_fail_until.max(i + fail_at);
                }
            }
        }

        // 3. Inline raw HTML (CommonMark §6.6; strictly inert text, O(n) via 5 fail-until caches)
        if bytes[i] == b'<'
            && active_link.is_none()
            && !active_marks.is_exclusive()
            && let Some(consumed) = parse_inline_raw_html_at(src, i, &mut cache)
        {
            let start = out.text.len();
            out.text.push_str(&src[i..i + consumed]);
            out.spans.push(InlineSpan {
                range: start..out.text.len(),
                marks: InlineMarks::RAW_HTML,
                link: None,
                link_ref: None,
            });
            i += consumed;
            continue;
        }

        // 4. Inline code span (ticks) — O(log n) lookup via pre-indexed run lengths.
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
                let start = out.text.len();
                out.text.push_str(inner);
                if start < out.text.len() {
                    out.spans.push(InlineSpan {
                        range: start..out.text.len(),
                        marks: InlineMarks::CODE,
                        link: None,
                        link_ref: None,
                    });
                }
                i = close_pos + tick_count;
                continue;
            }
            let start = out.text.len();
            out.text.push_str(&src[i..search_from]);
            push_styled(
                &mut out.spans,
                start..out.text.len(),
                active_marks,
                active_link,
                active_link_ref,
                expanded_ref_bytes,
            );
            i = search_from;
            continue;
        }

        // 5. Inline math `$...$` (single `$`, O(log n) via pre-indexed dollar positions).
        if bytes[i] == b'$' {
            if src[i..].starts_with("$$") {
                // Consume full `$$+` run as literal text so `$$a$` cannot match `$a$`.
                let run_len = bytes[i..].iter().take_while(|&&b| b == b'$').count();
                let start = out.text.len();
                out.text.push_str(&src[i..i + run_len]);
                push_styled(
                    &mut out.spans,
                    start..out.text.len(),
                    active_marks,
                    active_link,
                    active_link_ref,
                    expanded_ref_bytes,
                );
                i += run_len;
                continue;
            }
            if active_link.is_none()
                && !active_marks.is_exclusive()
                && next_char_after(src, i + 1).is_some_and(|c| !c.is_whitespace() && c != '$')
            {
                let dollars = cache.ensure_dollar_positions(src);
                let next_idx = dollars.partition_point(|&(pos, _)| pos <= i);
                if let Some(&(close_pos, true)) = dollars.get(next_idx)
                    && close_pos > i + 1
                {
                    let inner = &src[i + 1..close_pos];
                    let start = out.text.len();
                    out.text.push_str(inner);
                    out.spans.push(InlineSpan {
                        range: start..out.text.len(),
                        marks: InlineMarks::MATH,
                        link: None,
                        link_ref: None,
                    });
                    i = close_pos + 1;
                    continue;
                }
            }
        }

        // 6. Image `![alt](url ["title"])` or `![alt][ref]` (checked BEFORE `[label](url)`).
        if bytes[i] == b'!'
            && bytes.get(i + 1) == Some(&b'[')
            && active_link.is_none()
            && !active_marks.is_exclusive()
            && !cache.no_close_bracket
            && i >= cache.image_skip_until
        {
            match parse_image_at_bounded(src, i, link_refs, expanded_ref_bytes) {
                Ok((alt, url, title, consumed)) => {
                    let clean_alt = InlineImage::sanitize_alt(&alt);
                    let display = InlineImage::display_text(&clean_alt);
                    let start = out.text.len();
                    out.text.push_str(&display);
                    out.images.push(InlineImage {
                        alt: clean_alt,
                        url,
                        title,
                        range: start..out.text.len(),
                    });
                    i += consumed;
                    continue;
                }
                Err(ImageFail::NoCloseBracket) => {
                    cache.no_close_bracket = true;
                }
                Err(ImageFail::Skip(rel)) => {
                    cache.image_skip_until = cache.image_skip_until.max(i + rel);
                }
            }
        }

        // 7. Inline Link `[label](url)` (checked before footnote ref so `[^1](url)` parses as a link).
        if bytes[i] == b'['
            && active_link.is_none()
            && !cache.no_close_bracket
            && i >= cache.link_skip_until
        {
            match parse_link_at_bounded(src, i, &mut cache) {
                Ok((label, url, total_consumed)) => {
                    parse_inline_segment(
                        label,
                        active_marks,
                        Some(&url),
                        None,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += total_consumed;
                    continue;
                }
                Err(skip_rel) => {
                    if i + skip_rel >= bytes.len() && !src[i + 1..].contains(']') {
                        cache.no_close_bracket = true;
                    } else {
                        cache.link_skip_until = cache.link_skip_until.max(i + skip_rel);
                    }
                }
            }
        }

        // 8. Footnote reference `[^id]` (mutually exclusive with Link and exclusive marks).
        if bytes[i] == b'['
            && active_link.is_none()
            && !active_marks.is_exclusive()
            && let Some((id, total_consumed)) = parse_footnote_ref_at(&src[i..])
        {
            let start = out.text.len();
            out.text.push('[');
            out.text.push_str(id);
            out.text.push(']');
            out.footnote_refs.push(FootnoteRef {
                id: id.to_owned(),
                range: start..out.text.len(),
            });
            i += total_consumed;
            continue;
        }

        // 9. Reference-style links: `[text][ref]`, `[text][]`, `[ref]` (O(n) bounded, amplification-capped).
        if bytes[i] == b'['
            && active_link.is_none()
            && !active_marks.is_exclusive()
            && !link_refs.is_empty()
            && !cache.no_close_bracket
            && let Some((label, ref_raw, url, consumed)) =
                parse_ref_link_at(src, i, link_refs, expanded_ref_bytes)
        {
            parse_inline_segment(
                label,
                active_marks,
                Some(&url),
                Some(ref_raw),
                link_refs,
                expanded_ref_bytes,
                out,
            );
            i += consumed;
            continue;
        }

        // 10. Emoji shortcode `:smile:` (bounded 33-byte scan, atomic `InlineEmoji`).
        if bytes[i] == b':'
            && !active_marks.is_exclusive()
            && let Some((code, glyph, consumed)) = parse_emoji_at(&src[i..])
        {
            let start = out.text.len();
            out.text.push_str(glyph);
            let range = start..out.text.len();
            out.emojis.push(InlineEmoji {
                shortcode: code.to_owned(),
                range: range.clone(),
            });
            if !active_marks.is_empty() || active_link.is_some() {
                push_styled(
                    &mut out.spans,
                    range,
                    active_marks,
                    active_link,
                    active_link_ref,
                    expanded_ref_bytes,
                );
            }
            i += consumed;
            continue;
        }

        // 11. Bold `**...**`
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
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_bold = true,
                _ => {}
            }
        }

        // 12. Underscore Bold `__...__` (CommonMark §6.2 intraword rule)
        if src[i..].starts_with("__")
            && !active_marks.contains(InlineMarks::BOLD)
            && !cache.no_close_dunder
            && can_underscore_open(src, i, 2)
        {
            match find_unescaped_underscore_close(src, i + 2, 2) {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 2..i + 2 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::BOLD),
                        active_link,
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_dunder = true,
                _ => {}
            }
        }

        // 13. Strikethrough `~~...~~`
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
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_strike = true,
                _ => {}
            }
        }

        // 14. Highlight `==...==`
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
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 2 + close_rel + 2;
                    continue;
                }
                None => cache.no_close_eq = true,
                _ => {}
            }
        }

        // 15. Subscript `~...~`
        if bytes[i] == b'~'
            && !src[i..].starts_with("~~")
            && !active_marks.contains(InlineMarks::SUBSCRIPT)
            && !cache.no_close_tilde
        {
            match find_unescaped_single_char(&src[i + 1..], b'~') {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.insert_exclusive(InlineMarks::SUBSCRIPT),
                        active_link,
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_tilde = true,
                _ => {}
            }
        }

        // 16. Superscript `^...^`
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
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_caret = true,
                _ => {}
            }
        }

        // 17. Italic `*...*`
        if bytes[i] == b'*'
            && !src[i..].starts_with("**")
            && !active_marks.contains(InlineMarks::ITALIC)
            && !cache.no_close_star
        {
            match find_unescaped_single_char(&src[i + 1..], b'*') {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::ITALIC),
                        active_link,
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_star = true,
                _ => {}
            }
        }

        // 18. Underscore Italic `_..._` (CommonMark §6.2 intraword rule)
        if bytes[i] == b'_'
            && !src[i..].starts_with("__")
            && !active_marks.contains(InlineMarks::ITALIC)
            && !cache.no_close_under
            && can_underscore_open(src, i, 1)
        {
            match find_unescaped_underscore_close(src, i + 1, 1) {
                Some(close_rel) if close_rel > 0 => {
                    let inner = &src[i + 1..i + 1 + close_rel];
                    parse_inline_segment(
                        inner,
                        active_marks.union(InlineMarks::ITALIC),
                        active_link,
                        active_link_ref,
                        link_refs,
                        expanded_ref_bytes,
                        out,
                    );
                    i += 1 + close_rel + 1;
                    continue;
                }
                None => cache.no_close_under = true,
                _ => {}
            }
        }

        let ch = src[i..].chars().next().unwrap();
        let start = out.text.len();
        out.text.push(ch);
        push_styled(
            &mut out.spans,
            start..out.text.len(),
            active_marks,
            active_link,
            active_link_ref,
            expanded_ref_bytes,
        );
        i += ch.len_utf8();
    }
}

fn push_styled(
    out_spans: &mut Vec<InlineSpan>,
    range: std::ops::Range<usize>,
    marks: InlineMarks,
    link: Option<&str>,
    link_ref: Option<&str>,
    expanded_ref_bytes: &mut usize,
) {
    if range.is_empty() || (marks.is_empty() && link.is_none()) {
        return;
    }
    if let Some(last) = out_spans.last_mut()
        && last.range.end == range.start
        && last.marks == marks
        && last.link.as_deref() == link
        && last.link_ref.as_deref() == link_ref
    {
        last.range.end = range.end;
        return;
    }
    // Enforce amplification budget on every distinct span allocation carrying a URL.
    let (final_link, final_ref) = if let Some(u) = link {
        let cost = u.len() + link_ref.map_or(0, str::len);
        let cap = if link_ref.is_some() {
            crate::MAX_EXPANDED_REF_LINK_BYTES
        } else {
            crate::MAX_DOC_BYTES
        };
        if expanded_ref_bytes.saturating_add(cost) <= cap {
            *expanded_ref_bytes += cost;
            (Some(u.to_owned()), link_ref.map(str::to_owned))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };
    if marks.is_empty() && final_link.is_none() {
        return;
    }
    out_spans.push(InlineSpan {
        range,
        marks,
        link: final_link,
        link_ref: final_ref,
    });
}

/// Validates whether `s` consists of one or more contiguous CommonMark §6.6 inline raw HTML tokens.
pub(super) fn is_valid_inline_raw_html(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut cache = InlineScanCache::new();
    let mut pos = 0usize;
    while pos < s.len() {
        if !s.as_bytes()[pos..].starts_with(b"<") {
            return false;
        }
        let Some(consumed) = parse_inline_raw_html_at(s, pos, &mut cache) else {
            return false;
        };
        if consumed == 0 {
            return false;
        }
        pos += consumed;
    }
    true
}

fn parse_inline_raw_html_at(src: &str, start: usize, cache: &mut InlineScanCache) -> Option<usize> {
    let s = &src[start..];
    debug_assert!(s.starts_with('<'));

    // HTML comment: <!-- ... -->
    if let Some(rest) = s.strip_prefix("<!--") {
        if start < cache.html_comment_fail_until {
            return None;
        }
        if let Some(end_rel) = rest.find("-->") {
            return Some(4 + end_rel + 3);
        }
        cache.html_comment_fail_until = src.len();
        return None;
    }

    // Processing instruction: <? ... ?>
    if let Some(rest) = s.strip_prefix("<?") {
        if start < cache.html_pi_fail_until {
            return None;
        }
        if let Some(end_rel) = rest.find("?>") {
            return Some(2 + end_rel + 2);
        }
        cache.html_pi_fail_until = src.len();
        return None;
    }

    // CDATA: <![CDATA[ ... ]]>
    if let Some(rest) = s.strip_prefix("<![CDATA[") {
        if start < cache.html_cdata_fail_until {
            return None;
        }
        if let Some(end_rel) = rest.find("]]>") {
            return Some(9 + end_rel + 3);
        }
        cache.html_cdata_fail_until = src.len();
        return None;
    }

    // Declaration: <!NAME ...>
    if s.len() >= 4 && s.starts_with("<!") && s.as_bytes()[2].is_ascii_alphabetic() {
        if start < cache.html_decl_fail_until {
            return None;
        }
        if let Some(end_rel) = s[3..].find('>') {
            return Some(3 + end_rel + 1);
        }
        cache.html_decl_fail_until = src.len();
        return None;
    }

    // Open or close tag: <tag ...> or </tag>
    if start < cache.html_tag_fail_until {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let mut k = 1;
    let is_close = bytes[k] == b'/';
    if is_close {
        k += 1;
    }
    if k >= bytes.len() || !bytes[k].is_ascii_alphabetic() {
        return None;
    }
    while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'-') {
        k += 1;
    }
    if is_close {
        while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
            k += 1;
        }
        return (bytes.get(k) == Some(&b'>')).then_some(k + 1);
    }
    // Open tag requires whitespace, `/`, or `>` immediately after tag name (CommonMark §6.6).
    match bytes.get(k).copied() {
        Some(b'>') => return Some(k + 1),
        Some(b'/') => return (bytes.get(k + 1) == Some(&b'>')).then_some(k + 2),
        Some(b' ' | b'\t') => {}
        _ => return None,
    }
    // Open tag attributes: bounded scan respecting quotes, rejecting `<` outside quotes.
    let mut quote: Option<u8> = None;
    while k < bytes.len() {
        let b = bytes[k];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            k += 1;
            continue;
        }
        match b {
            b'>' => return Some(k + 1),
            b'"' | b'\'' => {
                quote = Some(b);
                k += 1;
            }
            b'<' => {
                cache.html_tag_fail_until = cache.html_tag_fail_until.max(start + k);
                return None;
            }
            _ => k += 1,
        }
    }
    cache.html_tag_fail_until = src.len();
    None
}

enum ImageFail {
    NoCloseBracket,
    Skip(usize),
}

fn parse_image_at_bounded(
    src: &str,
    start: usize,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> Result<(String, String, Option<String>, usize), ImageFail> {
    let s = &src[start..];
    debug_assert!(s.starts_with("!["));
    let bytes = s.as_bytes();
    let mut i = 2;
    let mut close_bracket = None;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == b'[' {
            // Back off by 1 if preceded by `!` so an inner `![alt](url)` is not skipped.
            let skip = if bytes[i - 1] == b'!' { i - 1 } else { i };
            return Err(ImageFail::Skip(skip));
        }
        if bytes[i] == b']' {
            close_bracket = Some(i);
            break;
        }
        i += 1;
    }
    let Some(cb) = close_bracket else {
        return Err(ImageFail::NoCloseBracket);
    };
    let raw_alt = &s[2..cb];
    if raw_alt.len() > crate::MAX_IMAGE_ALT_BYTES {
        return Err(ImageFail::Skip(cb + 1));
    }
    let alt = unescape_inline_basic(raw_alt);

    // Inline image: `![alt](url ["title"])`
    if bytes.get(cb + 1) == Some(&b'(') {
        let dest_start = cb + 2;
        if let Some((url, title, end_paren)) = parse_image_dest_and_title(&s[dest_start..])
            && is_safe_image_source(&url)
        {
            return Ok((alt, url, title, dest_start + end_paren + 1));
        }
        return Err(ImageFail::Skip(2));
    }

    // Reference image: `![alt][ref]` or `![alt][]`
    if bytes.get(cb + 1) == Some(&b'[') && !link_refs.is_empty() {
        let ref_start = cb + 2;
        let max_end = (ref_start + crate::MAX_LINK_REF_LABEL_BYTES + 1).min(bytes.len());
        if let Some(rel_close) = bytes[ref_start..max_end].iter().position(|&b| b == b']') {
            let ref_label = if rel_close == 0 {
                normalize_link_ref_label(&alt)
            } else {
                normalize_link_ref_label(&s[ref_start..ref_start + rel_close])
            };
            if let Some((url, title)) = link_refs.get(&ref_label)
                && is_safe_image_source(url)
            {
                let cost = url.len() + title.as_ref().map_or(0, String::len);
                if expanded_ref_bytes.saturating_add(cost) <= crate::MAX_EXPANDED_REF_LINK_BYTES {
                    *expanded_ref_bytes += cost;
                    return Ok((alt, url.clone(), title.clone(), ref_start + rel_close + 1));
                }
            }
        }
    }

    Err(ImageFail::Skip(2))
}

fn parse_image_dest_and_title(s: &str) -> Option<(String, Option<String>, usize)> {
    let bytes = s.as_bytes();
    let mut k = 0;
    while k < bytes.len() && bytes[k] == b' ' {
        k += 1;
    }
    let url_start = k;
    let mut url = String::new();
    while k < bytes.len() {
        if bytes[k] == b'\\' && k + 1 < bytes.len() {
            let ch = s[k + 1..].chars().next()?;
            if ch.is_ascii_punctuation() {
                url.push(ch);
                k += 1 + ch.len_utf8();
                continue;
            }
        }
        let ch = s[k..].chars().next()?;
        if ch == ')' || ch.is_whitespace() || ch.is_control() {
            break;
        }
        url.push(ch);
        k += ch.len_utf8();
        if url.len() > crate::MAX_URL_BYTES {
            return None;
        }
    }
    if url.is_empty() || k == url_start {
        return None;
    }
    while k < bytes.len() && bytes[k] == b' ' {
        k += 1;
    }
    if bytes.get(k) == Some(&b')') {
        return Some((url, None, k));
    }
    // Optional `"title"` or `'title'`
    let q = *bytes.get(k)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    k += 1;
    let mut title = String::new();
    while k < bytes.len() {
        if bytes[k] == b'\\' && k + 1 < bytes.len() {
            let ch = s[k + 1..].chars().next()?;
            title.push(ch);
            k += 1 + ch.len_utf8();
            continue;
        }
        if bytes[k] == q {
            k += 1;
            break;
        }
        let ch = s[k..].chars().next()?;
        title.push(ch);
        k += ch.len_utf8();
        if title.len() > crate::MAX_IMAGE_TITLE_BYTES {
            return None;
        }
    }
    while k < bytes.len() && bytes[k] == b' ' {
        k += 1;
    }
    if bytes.get(k) == Some(&b')') {
        Some((url, Some(title), k))
    } else {
        None
    }
}

fn unescape_inline_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let ch = s[i + 1..].chars().next().unwrap();
            if ch.is_ascii_punctuation() {
                out.push(ch);
                i += 1 + ch.len_utf8();
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_ref_link_at<'a>(
    src: &'a str,
    start: usize,
    link_refs: &LinkRefMap,
    expanded_ref_bytes: &mut usize,
) -> Option<(&'a str, &'a str, String, usize)> {
    let s = &src[start..];
    let bytes = s.as_bytes();
    debug_assert_eq!(bytes[0], b'[');
    // Scan `[text]`, aborting on unescaped `[` so nested `[[[[...[ok][ok]` is strictly O(n).
    let mut i = 1;
    let mut close_bracket = None;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if bytes[i] == b'[' {
            return None;
        }
        if bytes[i] == b']' {
            close_bracket = Some(i);
            break;
        }
        i += 1;
    }
    let cb = close_bracket?;
    if cb == 1 {
        return None;
    }
    let label_slice = &s[1..cb];

    // Full `[text][ref]` or collapsed `[text][]`
    if bytes.get(cb + 1) == Some(&b'[') {
        let ref_start = cb + 2;
        let max_end = (ref_start + crate::MAX_LINK_REF_LABEL_BYTES + 1).min(bytes.len());
        if let Some(rel_close) = bytes[ref_start..max_end].iter().position(|&b| b == b']') {
            let ref_raw = if rel_close == 0 {
                label_slice
            } else {
                &s[ref_start..ref_start + rel_close]
            };
            let norm = normalize_link_ref_label(ref_raw);
            if let Some((url, _)) = link_refs.get(&norm)
                && expanded_ref_bytes.saturating_add(url.len())
                    <= crate::MAX_EXPANDED_REF_LINK_BYTES
            {
                *expanded_ref_bytes += url.len();
                return Some((label_slice, ref_raw, url.clone(), ref_start + rel_close + 1));
            }
        }
        return None;
    }

    // Shortcut `[ref]` (only if not followed by `(` or `[`)
    if bytes.get(cb + 1) != Some(&b'(') && label_slice.len() <= crate::MAX_LINK_REF_LABEL_BYTES {
        let norm = normalize_link_ref_label(label_slice);
        if let Some((url, _)) = link_refs.get(&norm)
            && expanded_ref_bytes.saturating_add(url.len()) <= crate::MAX_EXPANDED_REF_LINK_BYTES
        {
            *expanded_ref_bytes += url.len();
            return Some((label_slice, label_slice, url.clone(), cb + 1));
        }
    }
    None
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

fn find_unescaped_pair_close(s: &str, ch: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0] == ch && bytes[1] == ch {
        return Some(0);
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
            if is_safe_url(inner) {
                return Ok((inner, inner.to_owned(), i + 1));
            }
            if inner.len().saturating_add("mailto:".len()) <= crate::MAX_URL_BYTES
                && is_valid_autolink_email(inner)
            {
                let mailto = format!("mailto:{inner}");
                if is_safe_url(&mailto) {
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
        if bytes[i] == b'[' {
            return Err(i);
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
    if !is_safe_url(&url) {
        return Err(cb + 1);
    }
    Ok((&s[1..cb], url, (breaker - start) + 1))
}
