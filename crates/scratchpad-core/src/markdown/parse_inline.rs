use crate::model::{FootnoteRef, InlineMarks, InlineSpan, is_valid_footnote_id};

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

pub(super) fn parse_inline_with_footnotes(
    raw: &str,
) -> (String, Vec<InlineSpan>, Vec<FootnoteRef>) {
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
            match find_unescaped_single_char(&src[i + 1..], b'~') {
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
            match find_unescaped_single_char(&src[i + 1..], b'*') {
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
