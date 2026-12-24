use super::spans::{apply_link_to_block_range, is_safe_url, trim_autolink_trailing_punct};
use super::{Position, Selection, SlotDocument};
use crate::markdown::{parse_footnote_def_prefix, parse_numbered_prefix};
use crate::model::{BlockKind, InlineMarks};
use std::ops::Range;

impl SlotDocument {
    pub(super) fn try_apply_live_triggers(&mut self, block_idx: usize) -> bool {
        if matches!(self.blocks[block_idx].kind, BlockKind::CodeBlock { .. }) {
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
        if current_kind != BlockKind::Paragraph && !is_heading && bullet_indent.is_none() {
            return false;
        }
        let caret = self.selection.head.offset;
        let text = &self.blocks[block_idx].text;
        if caret == 0 || caret > text.len() || text.as_bytes()[caret - 1] != b' ' {
            return false;
        }
        let prefix = &text[..caret];
        let matched: Option<(BlockKind, usize)> = if let Some(indent) = bullet_indent {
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
                _ => None,
            }
        } else {
            match prefix {
                "# " => Some((BlockKind::Heading(1), 2)),
                "## " => Some((BlockKind::Heading(2), 3)),
                "### " => Some((BlockKind::Heading(3), 4)),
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
                "> " => Some((BlockKind::Blockquote, 2)),
                ": " if block_idx > 0
                    && (matches!(
                        self.blocks[block_idx - 1].kind,
                        BlockKind::Paragraph if !self.blocks[block_idx - 1].text.is_empty()
                    ) || self.blocks[block_idx - 1].kind == BlockKind::DefinitionDesc) =>
                {
                    Some((BlockKind::DefinitionDesc, 2))
                }
                other => {
                    if let Some((id, rest)) = parse_footnote_def_prefix(other)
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
        if self.active_marks.contains(InlineMarks::CODE) {
            return false;
        }
        let before = &text[..caret];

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

        // Delimited inline marks: **bold**, ~~strike~~, ==highlight==, `code`, *italic*, ~sub~, ^sup^
        let rules: [(&str, InlineMarks); 7] = [
            ("**", InlineMarks::BOLD),
            ("~~", InlineMarks::STRIKETHROUGH),
            ("==", InlineMarks::HIGHLIGHT),
            ("`", InlineMarks::CODE),
            ("*", InlineMarks::ITALIC),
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
            if delim == "~" && before.ends_with("~~") {
                continue;
            }
            let search_end = before.len() - delim.len();
            let Some(open_pos) = before[..search_end].rfind(delim) else {
                continue;
            };
            if delim == "*" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'*' {
                continue;
            }
            if delim == "~" && open_pos > 0 && before.as_bytes()[open_pos - 1] == b'~' {
                continue;
            }
            let overlaps_code = self.blocks[block_idx].spans.iter().any(|sp| {
                sp.range.start < caret
                    && sp.range.end > open_pos
                    && sp.marks.contains(InlineMarks::CODE)
            });
            if overlaps_code {
                continue;
            }
            let inner = &before[open_pos + delim.len()..search_end];
            if inner.is_empty()
                || (matches!(delim, "*" | "==" | "~" | "^")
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
