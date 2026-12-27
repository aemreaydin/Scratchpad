use super::spans::{
    apply_link_to_block_range, is_safe_image_source, is_safe_url, trim_autolink_trailing_punct,
};
use super::{Position, Selection, SlotDocument};
use crate::markdown::{
    MAX_EMOJI_SHORTCODE_BYTES, emoji_glyph, is_valid_emoji_shortcode_byte,
    parse_footnote_def_prefix, parse_numbered_prefix,
};
use crate::model::{BlockKind, CalloutKind, InlineEmoji, InlineImage, InlineMarks};
use std::ops::Range;

impl SlotDocument {
    pub(super) fn try_apply_live_triggers(&mut self, block_idx: usize) -> bool {
        if self.blocks[block_idx].kind.is_raw_text() {
            return false;
        }
        if self.try_block_trigger(block_idx) {
            return true;
        }
        let caret = self.selection.head.offset;
        if self.try_inline_trigger(block_idx, caret) {
            return true;
        }
        if caret > 0 && self.blocks[block_idx].text.as_bytes().get(caret - 1) == Some(&b' ') {
            return self.try_autolink_trailing_url(block_idx, caret - 1);
        }
        false
    }

    fn try_block_trigger(&mut self, block_idx: usize) -> bool {
        let current_kind = self.blocks[block_idx].kind.clone();
        let is_heading = matches!(current_kind, BlockKind::Heading(_));
        let bullet_indent = match current_kind {
            BlockKind::BulletList { indent } => Some(indent),
            _ => None,
        };
        let quote_depth = match current_kind {
            BlockKind::Blockquote { depth } => Some(depth),
            _ => None,
        };
        if current_kind != BlockKind::Paragraph
            && !is_heading
            && bullet_indent.is_none()
            && quote_depth.is_none()
        {
            return false;
        }
        let caret = self.selection.head.offset;
        let text = &self.blocks[block_idx].text;
        if caret == 0 || caret > text.len() || text.as_bytes()[caret - 1] != b' ' {
            return false;
        }
        let prefix = &text[..caret];
        let matched: Option<(BlockKind, usize)> = if let Some(depth) = quote_depth {
            if prefix == "> " && depth < crate::MAX_BLOCKQUOTE_DEPTH {
                Some((BlockKind::Blockquote { depth: depth + 1 }, 2))
            } else if depth == 1
                && let Some(inner) = prefix.strip_prefix("[!").and_then(|s| s.strip_suffix("] "))
                && let Some(ck) = CalloutKind::from_tag(inner)
            {
                Some((BlockKind::Callout { kind: ck }, prefix.len()))
            } else {
                None
            }
        } else if let Some(indent) = bullet_indent {
            match prefix {
                "[ ] " => Some((
                    BlockKind::Checklist {
                        indent,
                        checked: false,
                    },
                    4,
                )),
                "[] " => Some((
                    BlockKind::Checklist {
                        indent,
                        checked: false,
                    },
                    3,
                )),
                "[x] " | "[X] " => Some((
                    BlockKind::Checklist {
                        indent,
                        checked: true,
                    },
                    4,
                )),
                _ => None,
            }
        } else if is_heading {
            match prefix {
                "# " => Some((BlockKind::Heading(1), 2)),
                "## " => Some((BlockKind::Heading(2), 3)),
                "### " => Some((BlockKind::Heading(3), 4)),
                "#### " => Some((BlockKind::Heading(4), 5)),
                "##### " => Some((BlockKind::Heading(5), 6)),
                "###### " => Some((BlockKind::Heading(6), 7)),
                _ => None,
            }
        } else {
            match prefix {
                "# " => Some((BlockKind::Heading(1), 2)),
                "## " => Some((BlockKind::Heading(2), 3)),
                "### " => Some((BlockKind::Heading(3), 4)),
                "#### " => Some((BlockKind::Heading(4), 5)),
                "##### " => Some((BlockKind::Heading(5), 6)),
                "###### " => Some((BlockKind::Heading(6), 7)),
                "- " | "* " | "+ " => Some((BlockKind::BulletList { indent: 0 }, 2)),
                "[ ] " => Some((
                    BlockKind::Checklist {
                        indent: 0,
                        checked: false,
                    },
                    4,
                )),
                "[x] " | "[X] " => Some((
                    BlockKind::Checklist {
                        indent: 0,
                        checked: true,
                    },
                    4,
                )),
                "[] " => Some((
                    BlockKind::Checklist {
                        indent: 0,
                        checked: false,
                    },
                    3,
                )),
                "- [ ] " | "* [ ] " | "+ [ ] " => Some((
                    BlockKind::Checklist {
                        indent: 0,
                        checked: false,
                    },
                    6,
                )),
                "- [x] " | "- [X] " | "* [x] " | "* [X] " | "+ [x] " | "+ [X] " => Some((
                    BlockKind::Checklist {
                        indent: 0,
                        checked: true,
                    },
                    6,
                )),
                "> " => Some((BlockKind::Blockquote { depth: 1 }, 2)),
                ">> " => Some((BlockKind::Blockquote { depth: 2 }, 3)),
                ">>> " => Some((BlockKind::Blockquote { depth: 3 }, 4)),
                ">>>> " => Some((BlockKind::Blockquote { depth: 4 }, 5)),
                ">>>>> " => Some((BlockKind::Blockquote { depth: 5 }, 6)),
                ">>>>>> " => Some((BlockKind::Blockquote { depth: 6 }, 7)),
                ": " if block_idx > 0
                    && (matches!(
                        self.blocks[block_idx - 1].kind,
                        BlockKind::Paragraph if !self.blocks[block_idx - 1].text.is_empty()
                    ) || self.blocks[block_idx - 1].kind == BlockKind::DefinitionDesc) =>
                {
                    Some((BlockKind::DefinitionDesc, 2))
                }
                other => {
                    if let Some(after_gt) = other.strip_prefix("> [!")
                        && let Some(inner) = after_gt.strip_suffix("] ")
                        && let Some(ck) = CalloutKind::from_tag(inner)
                    {
                        Some((BlockKind::Callout { kind: ck }, other.len()))
                    } else if let Some((id, rest)) = parse_footnote_def_prefix(other)
                        && rest.is_empty()
                    {
                        Some((BlockKind::FootnoteDef { id: id.to_owned() }, other.len()))
                    } else {
                        parse_numbered_prefix(other)
                            .filter(|rest| rest.is_empty())
                            .map(|_| (BlockKind::NumberedList { indent: 0 }, other.len()))
                    }
                }
            }
        };

        let Some((new_kind, strip_len)) = matched else {
            return false;
        };

        // Second undo snapshot enables 1-step Ctrl+Z revert back to literal trigger text.
        let edit = self.begin_checked_edit(32);
        self.blocks[block_idx].kind = new_kind;
        self.blocks[block_idx].text.replace_range(0..strip_len, "");
        self.blocks[block_idx].update_footnote_refs_for_replace(0..strip_len, 0);
        self.blocks[block_idx].update_spans_for_replace(0..strip_len, 0, InlineMarks::NONE, None);
        self.recompute_block_counts(block_idx);
        self.selection = Selection::collapsed(Position::new(block_idx, 0));
        self.active_marks = InlineMarks::NONE;
        self.commit_or_rollback(edit)
    }

    fn try_inline_trigger(&mut self, block_idx: usize, caret: usize) -> bool {
        let text = &self.blocks[block_idx].text;
        if caret == 0 || caret > text.len() {
            return false;
        }
        if self.active_marks.is_exclusive() {
            return false;
        }
        let before = &text[..caret];

        // Image trigger: ![alt](url) (checked BEFORE [label](url))
        if before.ends_with(')')
            && let Some(open_paren) = before.rfind("](")
            && let Some(open_img) = before[..open_paren].rfind("![")
        {
            let raw_alt = &before[open_img + 2..open_paren];
            let url = &before[open_paren + 2..before.len() - 1];
            if raw_alt.len() <= crate::MAX_IMAGE_ALT_BYTES
                && is_safe_image_source(url)
                && !url.contains(char::is_whitespace)
                && !self.blocks[block_idx].spans.iter().any(|sp| {
                    sp.range.start < caret && sp.range.end > open_img && sp.marks.is_exclusive()
                })
            {
                let clean_alt = InlineImage::sanitize_alt(raw_alt);
                let display = InlineImage::display_text(&clean_alt);
                let url_owned = url.to_owned();
                let edit = self.begin_checked_edit(crate::MAX_URL_BYTES.saturating_add(128));
                self.blocks[block_idx]
                    .text
                    .replace_range(open_img..caret, &display);
                self.blocks[block_idx]
                    .update_atomic_ranges_for_replace(open_img..caret, display.len());
                self.blocks[block_idx].update_spans_for_replace(
                    open_img..caret,
                    display.len(),
                    InlineMarks::NONE,
                    None,
                );
                let img_range = open_img..(open_img + display.len());
                self.blocks[block_idx].images.push(InlineImage {
                    alt: clean_alt,
                    url: url_owned,
                    title: None,
                    range: img_range.clone(),
                });
                self.blocks[block_idx]
                    .images
                    .sort_unstable_by_key(|im| im.range.start);
                self.blocks[block_idx].normalize_spans();
                self.recompute_block_counts(block_idx);
                self.selection = Selection::collapsed(Position::new(block_idx, img_range.end));
                self.active_marks = InlineMarks::NONE;
                if !self.commit_or_rollback(edit) {
                    return false;
                }
                return true;
            }
        }

        // Link trigger: [label](url)
        if before.ends_with(')')
            && let Some(open_paren) = before.rfind("](")
            && let Some(open_bracket) = before[..open_paren].rfind('[')
        {
            let label = &before[open_bracket + 1..open_paren];
            let url = &before[open_paren + 2..before.len() - 1];
            if !label.is_empty() && is_safe_url(url) && !url.contains(char::is_whitespace) {
                let label_owned = label.to_owned();
                let url_owned = url.to_owned();
                let edit = self.begin_checked_edit(crate::MAX_URL_BYTES.saturating_add(64));
                self.blocks[block_idx]
                    .text
                    .replace_range(open_bracket..caret, &label_owned);
                self.blocks[block_idx]
                    .update_footnote_refs_for_replace(open_bracket..caret, label_owned.len());
                self.blocks[block_idx].update_spans_for_replace(
                    open_bracket..caret,
                    label_owned.len(),
                    InlineMarks::NONE,
                    Some(url_owned),
                );
                self.recompute_block_counts(block_idx);
                self.selection = Selection::collapsed(Position::new(
                    block_idx,
                    open_bracket + label_owned.len(),
                ));
                self.active_marks = InlineMarks::NONE;
                if !self.commit_or_rollback(edit) {
                    return false;
                }
                return true;
            }
        }

        // Skip inline mark triggers inside any whitespace-delimited token containing a URL scheme.
        let tok_start = before.rfind(char::is_whitespace).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
        let active_token = &before[tok_start..];
        let in_url_token = active_token.contains("https://")
            || active_token.contains("http://")
            || active_token.contains("mailto:");

        // Emoji shortcode trigger: :smile:
        if before.ends_with(':') && before.len() >= 3 {
            let search_end = before.len() - 1;
            let search_start = search_end.saturating_sub(MAX_EMOJI_SHORTCODE_BYTES + 1);
            if let Some(rel_colon) = before.as_bytes()[search_start..search_end]
                .iter()
                .rposition(|&b| b == b':')
            {
                let open_pos = search_start + rel_colon;
                let code = &before[open_pos + 1..search_end];
                if !code.is_empty()
                    && code.bytes().all(is_valid_emoji_shortcode_byte)
                    && let Some(glyph) = emoji_glyph(code)
                    && !self.blocks[block_idx].spans.iter().any(|sp| {
                        sp.range.start < caret && sp.range.end > open_pos && sp.marks.is_exclusive()
                    })
                    && !self.blocks[block_idx].has_atomic_range_overlapping(open_pos..caret)
                {
                    let code_owned = code.to_owned();
                    let edit = self.begin_checked_edit(64);
                    self.blocks[block_idx]
                        .text
                        .replace_range(open_pos..caret, glyph);
                    self.blocks[block_idx]
                        .update_atomic_ranges_for_replace(open_pos..caret, glyph.len());
                    self.blocks[block_idx].update_spans_for_replace(
                        open_pos..caret,
                        glyph.len(),
                        InlineMarks::NONE,
                        None,
                    );
                    let em_range = open_pos..(open_pos + glyph.len());
                    self.blocks[block_idx].emojis.push(InlineEmoji {
                        shortcode: code_owned,
                        range: em_range.clone(),
                    });
                    self.blocks[block_idx]
                        .emojis
                        .sort_unstable_by_key(|em| em.range.start);
                    self.blocks[block_idx].normalize_spans();
                    self.recompute_block_counts(block_idx);
                    self.selection = Selection::collapsed(Position::new(block_idx, em_range.end));
                    self.active_marks = InlineMarks::NONE;
                    if !self.commit_or_rollback(edit) {
                        return false;
                    }
                    return true;
                }
            }
        }

        // Delimited inline marks: **bold**, __bold__, ~~strike~~, ==highlight==, `code`, $math$, *italic*, _italic_, ~sub~, ^sup^
        let rules: [(&str, InlineMarks); 10] = [
            ("**", InlineMarks::BOLD),
            ("__", InlineMarks::BOLD),
            ("~~", InlineMarks::STRIKETHROUGH),
            ("==", InlineMarks::HIGHLIGHT),
            ("`", InlineMarks::CODE),
            ("$", InlineMarks::MATH),
            ("*", InlineMarks::ITALIC),
            ("_", InlineMarks::ITALIC),
            ("~", InlineMarks::SUBSCRIPT),
            ("^", InlineMarks::SUPERSCRIPT),
        ];

        for (delim, mark) in rules {
            if in_url_token && delim != "`" {
                continue;
            }
            if !before.ends_with(delim) || before.len() <= delim.len() * 2 {
                continue;
            }
            if delim == "*" && before.ends_with("**") {
                continue;
            }
            if delim == "_" && before.ends_with("__") {
                continue;
            }
            if delim == "~" && before.ends_with("~~") {
                continue;
            }
            if delim == "$" && before.ends_with("$$") {
                continue;
            }
            let search_end = before.len() - delim.len();
            let Some(open_pos) = before[..search_end].rfind(delim) else {
                continue;
            };
            if delim == "*" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'*' {
                continue;
            }
            if delim == "_" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'_' {
                continue;
            }
            if delim == "~" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'~' {
                continue;
            }
            if delim == "$" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'$' {
                continue;
            }
            // Intraword guard for `_` and `__`: opener cannot be preceded by alphanumeric.
            if (delim == "_" || delim == "__")
                && open_pos > 0
                && before[..open_pos]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
            {
                continue;
            }
            let overlaps_exclusive = self.blocks[block_idx].spans.iter().any(|sp| {
                sp.range.start < caret && sp.range.end > open_pos && sp.marks.is_exclusive()
            });
            if overlaps_exclusive {
                continue;
            }
            let inner = &before[open_pos + delim.len()..search_end];
            if inner.is_empty()
                || (matches!(delim, "*" | "_" | "__" | "==" | "~" | "^" | "$")
                    && (inner.starts_with(char::is_whitespace)
                        || inner.ends_with(char::is_whitespace)))
            {
                continue;
            }
            let inner_owned = inner.to_owned();
            let edit = self.begin_checked_edit(crate::MAX_URL_BYTES.saturating_add(64));
            self.blocks[block_idx]
                .text
                .replace_range(open_pos..caret, &inner_owned);
            self.blocks[block_idx]
                .update_footnote_refs_for_replace(open_pos..caret, inner_owned.len());
            self.blocks[block_idx].update_spans_for_replace(
                open_pos..caret,
                inner_owned.len(),
                mark,
                None,
            );
            self.recompute_block_counts(block_idx);
            self.selection =
                Selection::collapsed(Position::new(block_idx, open_pos + inner_owned.len()));
            // Reset sticky marks after closing delimiter so following text is unstyled.
            self.active_marks = InlineMarks::NONE;
            if !self.commit_or_rollback(edit) {
                return false;
            }
            return true;
        }
        false
    }

    fn find_trailing_autolink_candidate(
        &self,
        block_idx: usize,
        word_end: usize,
    ) -> Option<(Range<usize>, String)> {
        let text = &self.blocks[block_idx].text;
        if word_end == 0 || word_end > text.len() {
            return None;
        }
        let prefix = &text[..word_end];
        let word_start = prefix.rfind(char::is_whitespace).map_or(0, |i| {
            i + prefix[i..].chars().next().map_or(1, char::len_utf8)
        });
        let raw_token = &text[word_start..word_end];
        let trimmed = trim_autolink_trailing_punct(raw_token);
        if trimmed.is_empty() || !is_safe_url(trimmed) {
            return None;
        }
        let url_end = word_start + trimmed.len();
        // Skip if any span overlapping the URL range carries CODE or an existing link,
        // or if it overlaps an atomic footnote reference.
        let blocked = self.blocks[block_idx].has_footnote_ref_overlapping(word_start..url_end)
            || self.blocks[block_idx].spans.iter().any(|sp| {
                sp.range.start < url_end
                    && sp.range.end > word_start
                    && (sp.marks.contains(InlineMarks::CODE) || sp.link.is_some())
            });
        if blocked {
            return None;
        }
        Some((word_start..url_end, trimmed.to_owned()))
    }

    fn try_autolink_trailing_url(&mut self, block_idx: usize, word_end: usize) -> bool {
        let Some((range, url_owned)) = self.find_trailing_autolink_candidate(block_idx, word_end)
        else {
            return false;
        };
        let edit = self.begin_checked_edit(url_owned.len().saturating_add(8));
        apply_link_to_block_range(&mut self.blocks[block_idx], range, &url_owned);
        self.commit_or_rollback(edit)
    }

    pub(super) fn try_autolink_trailing_url_no_undo(
        &mut self,
        block_idx: usize,
        word_end: usize,
    ) -> bool {
        let Some((range, url_owned)) = self.find_trailing_autolink_candidate(block_idx, word_end)
        else {
            return false;
        };
        apply_link_to_block_range(&mut self.blocks[block_idx], range, &url_owned);
        true
    }
}
