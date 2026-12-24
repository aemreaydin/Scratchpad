use super::parse_inline::parse_inline_with_footnotes;
use super::serialize::needs_leading_block_escape;
use crate::model::{Block, BlockKind, MAX_LIST_INDENT, is_valid_footnote_id};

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
