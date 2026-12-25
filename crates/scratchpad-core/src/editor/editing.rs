use super::spans::{
    apply_link_to_block_range, apply_mark_to_block_range, autolink_block_bare_urls,
    block_range_fully_has_mark, clear_spans_in_range, enclosing_link_range, is_safe_url,
    same_block_family,
};
use super::{ApplyLinkOutcome, EditOutcome, Position, Selection, SlotDocument};
use crate::markdown::{
    from_markdown, is_closing_code_fence, normalize_line_endings, parse_code_fence,
};
use crate::model::{
    Block, BlockKind, InlineMarks, MAX_LIST_INDENT, clamp_to_grapheme_boundary,
    next_grapheme_boundary, next_word_boundary, prev_grapheme_boundary, prev_word_boundary,
};

impl SlotDocument {
    pub fn insert_text(&mut self, raw: &str) -> EditOutcome {
        self.insert_text_internal(raw, true, true)
    }

    pub(super) fn insert_text_internal(
        &mut self,
        raw: &str,
        run_triggers: bool,
        preserve_active_marks: bool,
    ) -> EditOutcome {
        if raw.len() > crate::MAX_DOC_BYTES.saturating_add(self.selected_raw_bytes()) {
            return EditOutcome::limit_exceeded();
        }
        let text = normalize_line_endings(raw);
        self.insert_normalized_internal(&text, run_triggers, preserve_active_marks)
    }

    fn insert_normalized_internal(
        &mut self,
        text: &str,
        run_triggers: bool,
        preserve_active_marks: bool,
    ) -> EditOutcome {
        if text.is_empty() && self.selection.is_collapsed() {
            return EditOutcome::unchanged();
        }
        if text.len() > crate::MAX_DOC_BYTES.saturating_add(self.selected_raw_bytes()) {
            return EditOutcome::limit_exceeded();
        }

        let worst_extra = text.len().saturating_mul(2).saturating_add(64);
        let edit = self.begin_checked_edit(worst_extra);
        self.marked_range = None;
        self.delete_selection_no_undo();

        let lines: Vec<&str> = text.split('\n').collect();
        if lines.len() == 1 {
            let b = self.selection.head.block;
            if self.blocks[b].kind == BlockKind::HorizontalRule {
                self.blocks[b].kind = BlockKind::Paragraph;
            }
            let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
            let replace_range = self.blocks[b].expand_range_for_footnote_refs(off..off);
            let marks = if preserve_active_marks {
                self.active_marks
            } else {
                InlineMarks::NONE
            };
            let insert_len = lines[0].len();
            self.blocks[b]
                .text
                .replace_range(replace_range.clone(), lines[0]);
            self.blocks[b].update_footnote_refs_for_replace(replace_range.clone(), insert_len);
            self.blocks[b].update_spans_for_replace(replace_range.clone(), insert_len, marks, None);
            self.recompute_block_counts(b);
            let new_off =
                clamp_to_grapheme_boundary(&self.blocks[b].text, replace_range.start + insert_len);
            self.selection = Selection::collapsed(Position::new(b, new_off));
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;

            let trigger_fired = if run_triggers {
                self.try_apply_live_triggers(b)
            } else {
                false
            };
            self.sync_active_marks();
            return EditOutcome::mutated(trigger_fired);
        }

        // Multi-line insertion: preserve CodeBlock language on continuation lines 2..N.
        let mut cur_block = self.selection.head.block;
        let mut cur_off =
            clamp_to_grapheme_boundary(&self.blocks[cur_block].text, self.selection.head.offset);
        let cont_kind = match &self.blocks[cur_block].kind {
            BlockKind::CodeBlock { language } => BlockKind::CodeBlock {
                language: language.clone(),
            },
            _ => BlockKind::Paragraph,
        };
        for (i, part) in lines.iter().enumerate() {
            if i > 0 {
                self.split_block_at(cur_block, cur_off, cont_kind.clone());
                cur_block += 1;
                cur_off = 0;
            }
            if !part.is_empty() {
                if self.blocks[cur_block].kind == BlockKind::HorizontalRule {
                    self.blocks[cur_block].kind = BlockKind::Paragraph;
                }
                let rr = self.blocks[cur_block].expand_range_for_footnote_refs(cur_off..cur_off);
                self.blocks[cur_block].text.replace_range(rr.clone(), part);
                self.blocks[cur_block].update_footnote_refs_for_replace(rr.clone(), part.len());
                self.blocks[cur_block].update_spans_for_replace(
                    rr.clone(),
                    part.len(),
                    InlineMarks::NONE,
                    None,
                );
                self.recompute_block_counts(cur_block);
                cur_off =
                    clamp_to_grapheme_boundary(&self.blocks[cur_block].text, rr.start + part.len());
            }
        }
        self.selection = Selection::collapsed(Position::new(cur_block, cur_off));
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    /// Plain-text paste: wraps non-code selections with pasted URLs, parses Markdown (`<= 512 KiB`)
    /// outside code contexts with safe left/right block splicing, or falls back to literal paste.
    pub fn paste_plain_text(&mut self, clipboard: &str) -> EditOutcome {
        // Fast pre-allocation guard before normalize_line_endings.
        if clipboard.len() > crate::MAX_DOC_BYTES.saturating_add(self.selected_raw_bytes()) {
            return EditOutcome::limit_exceeded();
        }
        let trimmed = clipboard.trim();
        if !self.selection.is_collapsed()
            && is_safe_url(trimmed)
            && !trimmed.contains(char::is_whitespace)
            && !self.is_selection_in_code_or_hr_only()
        {
            match self.apply_link_checked(trimmed) {
                ApplyLinkOutcome::Applied => return EditOutcome::mutated(true),
                ApplyLinkOutcome::LimitExceeded => return EditOutcome::limit_exceeded(),
                ApplyLinkOutcome::InvalidUrl | ApplyLinkOutcome::NotAllowedInContext => {}
            }
        }

        let normalized = normalize_line_endings(clipboard);
        if normalized.is_empty()
            || normalized.len() > crate::MAX_MARKDOWN_PASTE_BYTES
            || self.is_in_code_for_paste()
        {
            return self.insert_normalized_internal(&normalized, false, true);
        }

        let mut parsed = from_markdown(&normalized);
        if parsed.is_empty() {
            return self.insert_normalized_internal(&normalized, false, true);
        }
        for block in &mut parsed {
            autolink_block_bare_urls(block);
        }

        // Exact post-edit MAX_DOC_BYTES enforcement via atomic rollback when near the cap.
        let worst_extra = normalized.len().saturating_mul(2).saturating_add(64);
        let edit = self.begin_checked_edit(worst_extra);
        self.marked_range = None;
        self.delete_selection_no_undo();

        let b = self.selection.head.block;
        let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
        let len = self.blocks[b].text.len();
        let left_non_empty = off > 0;
        let right_non_empty = off < len;

        let right_part = if right_non_empty {
            let mut rt = Block::new(BlockKind::Paragraph, &self.blocks[b].text[off..]);
            rt.spans = self.blocks[b].slice_spans(off..len);
            rt.footnote_refs = self.blocks[b].slice_footnote_refs(off..len);
            rt.normalize_spans();
            self.blocks[b].text.truncate(off);
            self.blocks[b].update_footnote_refs_for_replace(off..len, 0);
            self.blocks[b].update_spans_for_replace(off..len, 0, InlineMarks::NONE, None);
            self.recompute_block_counts(b);
            Some(rt)
        } else {
            None
        };

        let first_is_para = parsed[0].kind == BlockKind::Paragraph;
        let mut last_idx = b;

        if left_non_empty && !first_is_para {
            // Keep left prefix in its current block and insert pasted blocks after it.
            let insert_count = parsed.len();
            for blk in &mut parsed {
                blk.normalize_spans();
                blk.recompute_counts();
                self.total_words += blk.word_count;
                self.total_chars += blk.char_count;
            }
            self.blocks.splice((b + 1)..(b + 1), parsed);
            last_idx = b + insert_count;
        } else {
            let mut iter = parsed.into_iter();
            let first = iter.next().unwrap();
            if !left_non_empty
                && (first.kind != BlockKind::Paragraph
                    || self.blocks[b].kind == BlockKind::HorizontalRule)
            {
                self.blocks[b].kind = first.kind.clone();
            }
            self.blocks[b].append_from(&first);
            self.recompute_block_counts(b);

            let mut rest: Vec<Block> = iter.collect();
            if !rest.is_empty() {
                let insert_count = rest.len();
                for blk in &mut rest {
                    blk.normalize_spans();
                    blk.recompute_counts();
                    self.total_words += blk.word_count;
                    self.total_chars += blk.char_count;
                }
                self.blocks.splice((b + 1)..(b + 1), rest);
                last_idx = b + insert_count;
            }
        }

        let caret_pos = Position::new(last_idx, self.blocks[last_idx].text.len());
        if let Some(rt) = right_part {
            if self.blocks[last_idx].kind == BlockKind::HorizontalRule
                || matches!(self.blocks[last_idx].kind, BlockKind::CodeBlock { .. })
            {
                let mut trailing = rt;
                trailing.recompute_counts();
                self.total_words += trailing.word_count;
                self.total_chars += trailing.char_count;
                self.blocks.insert(last_idx + 1, trailing);
            } else {
                self.blocks[last_idx].append_from(&rt);
                self.recompute_block_counts(last_idx);
            }
        }

        self.selection = Selection::collapsed(caret_pos);
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(true)
    }

    pub fn paste_raw_text(&mut self, clipboard: &str) -> EditOutcome {
        self.insert_text_internal(clipboard, false, false)
    }

    pub fn insert_newline(&mut self) -> EditOutcome {
        let mut edit =
            self.begin_checked_edit(crate::MAX_URL_BYTES.saturating_mul(2).saturating_add(64));
        self.marked_range = None;
        self.delete_selection_no_undo();

        let b = self.selection.head.block;
        let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);

        // Code fence trigger: ``` or ```lang (+ ~~~ / ~~~lang) + Enter on a plain paragraph.
        if self.blocks[b].kind == BlockKind::Paragraph
            && let Some((_, _, language)) = parse_code_fence(&self.blocks[b].text)
        {
            self.push_secondary_undo(&mut edit);
            self.blocks[b].kind = BlockKind::CodeBlock { language };
            self.blocks[b].clear_content();
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, 0));
            self.active_marks = InlineMarks::NONE;
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;
            return EditOutcome::mutated(true);
        }

        // Typing a closing fence (``` or ~~~) + Enter exits a code block back to Paragraph.
        if matches!(self.blocks[b].kind, BlockKind::CodeBlock { .. })
            && (is_closing_code_fence(&self.blocks[b].text, '`', 3)
                || is_closing_code_fence(&self.blocks[b].text, '~', 3))
        {
            self.push_secondary_undo(&mut edit);
            self.blocks[b].kind = BlockKind::Paragraph;
            self.blocks[b].clear_content();
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, 0));
            self.active_marks = InlineMarks::NONE;
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;
            return EditOutcome::mutated(true);
        }

        // Horizontal rule trigger: `---` + Enter on a plain paragraph
        if self.blocks[b].kind == BlockKind::Paragraph && self.blocks[b].text == "---" {
            // Push second undo snapshot so Ctrl+Z once reverts HR back to `---`.
            self.push_secondary_undo(&mut edit);
            self.blocks[b].kind = BlockKind::HorizontalRule;
            self.blocks[b].clear_content();
            self.recompute_block_counts(b);
            self.blocks.insert(b + 1, Block::paragraph(""));
            self.selection = Selection::collapsed(Position::new(b + 1, 0));
            self.active_marks = InlineMarks::NONE;
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;
            return EditOutcome::mutated(true);
        }

        // Empty list/checklist/blockquote item exits the block back to Paragraph.
        if self.blocks[b].text.is_empty()
            && matches!(
                self.blocks[b].kind,
                BlockKind::BulletList { .. }
                    | BlockKind::NumberedList { .. }
                    | BlockKind::Checklist { .. }
                    | BlockKind::Blockquote
                    | BlockKind::DefinitionDesc
            )
        {
            self.blocks[b].kind = BlockKind::Paragraph;
            self.selection = Selection::collapsed(Position::new(b, 0));
            self.active_marks = InlineMarks::NONE;
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;
            return EditOutcome::mutated(false);
        }

        let next_kind = self.blocks[b].kind.continuation();

        // Bare URL auto-link right before Enter (skip inside code blocks).
        if !matches!(self.blocks[b].kind, BlockKind::CodeBlock { .. }) {
            let _ = self.try_autolink_trailing_url_no_undo(b, off);
        }
        let clamped_off =
            clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
        self.split_block_at(b, clamped_off, next_kind);
        self.selection = Selection::collapsed(Position::new(b + 1, 0));
        self.active_marks = InlineMarks::NONE;
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        EditOutcome::mutated(false)
    }

    pub fn insert_soft_break(&mut self) -> EditOutcome {
        // Inside flat-block model, Shift+Enter inserts a clean paragraph continuation without spawning list markers.
        let edit = self.begin_checked_edit(crate::MAX_URL_BYTES.saturating_add(64));
        self.marked_range = None;
        self.delete_selection_no_undo();
        let b = self.selection.head.block;
        let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
        self.split_block_at(b, off, BlockKind::Paragraph);
        self.selection = Selection::collapsed(Position::new(b + 1, 0));
        self.active_marks = InlineMarks::NONE;
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        EditOutcome::mutated(false)
    }

    pub fn backspace(&mut self) -> EditOutcome {
        if !self.selection.is_collapsed() {
            let full_doc = self.selection_covers_entire_doc();
            self.push_undo();
            self.marked_range = None;
            self.delete_selection_no_undo();
            if full_doc {
                self.blocks[0].kind = BlockKind::Paragraph;
            }
            self.dirty = true;
            self.sync_active_marks();
            return EditOutcome::mutated(false);
        }

        let b = self.selection.head.block;
        let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);

        if self.blocks[b].kind == BlockKind::HorizontalRule {
            self.push_undo();
            self.marked_range = None;
            self.blocks[b].kind = BlockKind::Paragraph;
            self.selection = Selection::collapsed(Position::new(b, 0));
            self.dirty = true;
            return EditOutcome::mutated(false);
        }

        if off > 0 {
            let mut prev = prev_grapheme_boundary(&self.blocks[b].text, off);
            if let Some(r) = self.blocks[b].footnote_ref_containing_strict(prev) {
                prev = r.range.start;
            }
            self.push_undo();
            self.marked_range = None;
            self.blocks[b].text.replace_range(prev..off, "");
            self.blocks[b].update_footnote_refs_for_replace(prev..off, 0);
            self.blocks[b].update_spans_for_replace(prev..off, 0, InlineMarks::NONE, None);
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, prev));
            self.dirty = true;
            self.sync_active_marks();
            return EditOutcome::mutated(false);
        }

        // At column 0: demote formatted block to Paragraph before merging upward.
        if self.blocks[b].kind != BlockKind::Paragraph {
            self.push_undo();
            self.marked_range = None;
            self.blocks[b].kind = match self.blocks[b].kind {
                BlockKind::BulletList { indent } if indent > 0 => {
                    BlockKind::BulletList { indent: indent - 1 }
                }
                BlockKind::NumberedList { indent } if indent > 0 => {
                    BlockKind::NumberedList { indent: indent - 1 }
                }
                BlockKind::Checklist { indent, checked } if indent > 0 => BlockKind::Checklist {
                    indent: indent - 1,
                    checked,
                },
                _ => BlockKind::Paragraph,
            };
            self.dirty = true;
            self.sync_active_marks();
            return EditOutcome::mutated(false);
        }

        if b == 0 {
            return EditOutcome::unchanged();
        }

        self.push_undo();
        self.marked_range = None;
        if self.blocks[b - 1].kind == BlockKind::HorizontalRule {
            self.remove_block(b - 1);
            self.selection = Selection::collapsed(Position::new(b - 1, 0));
        } else {
            let join_off = self.blocks[b - 1].text.len();
            let removed = self.remove_block(b);
            self.blocks[b - 1].append_from(&removed);
            self.recompute_block_counts(b - 1);
            self.selection = Selection::collapsed(Position::new(b - 1, join_off));
        }
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    pub fn delete(&mut self) -> EditOutcome {
        if !self.selection.is_collapsed() {
            let full_doc = self.selection_covers_entire_doc();
            self.push_undo();
            self.marked_range = None;
            self.delete_selection_no_undo();
            if full_doc {
                self.blocks[0].kind = BlockKind::Paragraph;
            }
            self.dirty = true;
            self.sync_active_marks();
            return EditOutcome::mutated(false);
        }

        let b = self.selection.head.block;
        let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);

        if self.blocks[b].kind == BlockKind::HorizontalRule {
            self.push_undo();
            self.marked_range = None;
            self.blocks[b].kind = BlockKind::Paragraph;
            self.dirty = true;
            return EditOutcome::mutated(false);
        }

        if off < self.blocks[b].text.len() {
            let mut next = next_grapheme_boundary(&self.blocks[b].text, off);
            if let Some(r) = self.blocks[b].footnote_ref_containing_strict(next) {
                next = r.range.end;
            }
            self.push_undo();
            self.marked_range = None;
            self.blocks[b].text.replace_range(off..next, "");
            self.blocks[b].update_footnote_refs_for_replace(off..next, 0);
            self.blocks[b].update_spans_for_replace(off..next, 0, InlineMarks::NONE, None);
            self.recompute_block_counts(b);
            self.dirty = true;
            self.sync_active_marks();
            return EditOutcome::mutated(false);
        }

        if b + 1 >= self.blocks.len() {
            return EditOutcome::unchanged();
        }

        self.push_undo();
        self.marked_range = None;
        if self.blocks[b + 1].kind == BlockKind::HorizontalRule {
            self.remove_block(b + 1);
        } else {
            let next_block = self.remove_block(b + 1);
            self.blocks[b].append_from(&next_block);
            self.recompute_block_counts(b);
        }
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    pub fn backspace_word(&mut self) -> EditOutcome {
        if !self.selection.is_collapsed() {
            return self.backspace();
        }
        let b = self.selection.head.block;
        let off = self.selection.head.offset;
        if off == 0 {
            return self.backspace();
        }
        let prev = prev_word_boundary(&self.blocks[b].text, off);
        self.push_undo();
        self.marked_range = None;
        self.selection = Selection {
            anchor: Position::new(b, prev),
            head: Position::new(b, off),
        };
        self.delete_selection_no_undo();
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    pub fn delete_word(&mut self) -> EditOutcome {
        if !self.selection.is_collapsed() {
            return self.delete();
        }
        let b = self.selection.head.block;
        let off = self.selection.head.offset;
        if off >= self.blocks[b].text.len() {
            return self.delete();
        }
        let next = next_word_boundary(&self.blocks[b].text, off);
        self.push_undo();
        self.marked_range = None;
        self.selection = Selection {
            anchor: Position::new(b, off),
            head: Position::new(b, next),
        };
        self.delete_selection_no_undo();
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    pub fn toggle_mark(&mut self, mark: InlineMarks) -> bool {
        self.toggle_mark_checked(mark).mutated
    }

    pub fn toggle_mark_checked(&mut self, mark: InlineMarks) -> EditOutcome {
        if self.selection.is_collapsed()
            && matches!(
                self.blocks[self.selection.head.block].kind,
                BlockKind::CodeBlock { .. }
            )
        {
            return EditOutcome::unchanged();
        }
        if self.selection.is_collapsed() {
            if mark == InlineMarks::CODE {
                self.active_marks = if self.active_marks.contains(InlineMarks::CODE) {
                    InlineMarks::NONE
                } else {
                    InlineMarks::CODE
                };
            } else if self.active_marks.contains(mark) {
                self.active_marks = self.active_marks.difference(mark);
            } else {
                self.active_marks = self.active_marks.insert_exclusive(mark);
            }
            return EditOutcome::unchanged();
        }

        let (start, end) = self.selection.ordered();
        let all_have_mark = self.selection_fully_has_mark(start, end, mark);
        let worst_extra = (end.block - start.block + 1).saturating_mul(8);
        let edit = self.begin_checked_edit(worst_extra);
        self.marked_range = None;

        for (b, block) in self.blocks[start.block..=end.block]
            .iter_mut()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            if block.kind == BlockKind::HorizontalRule {
                continue;
            }
            let seg_start = if b == start.block { start.offset } else { 0 };
            let seg_end = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            if seg_start >= seg_end {
                continue;
            }
            apply_mark_to_block_range(block, seg_start..seg_end, mark, !all_have_mark);
        }
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        self.sync_active_marks();
        EditOutcome::mutated(false)
    }

    pub fn clear_inline_formatting(&mut self) -> bool {
        if self.selection.is_collapsed() {
            self.active_marks = InlineMarks::NONE;
            return false;
        }
        let (start, end) = self.selection.ordered();
        self.push_undo();
        self.marked_range = None;
        for (b, block) in self.blocks[start.block..=end.block]
            .iter_mut()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            let seg_start = if b == start.block { start.offset } else { 0 };
            let seg_end = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            if seg_start < seg_end {
                clear_spans_in_range(block, seg_start..seg_end);
            }
        }
        self.active_marks = InlineMarks::NONE;
        self.dirty = true;
        true
    }

    pub fn apply_link(&mut self, url: &str) -> bool {
        self.apply_link_checked(url) == ApplyLinkOutcome::Applied
    }

    pub fn apply_link_checked(&mut self, url: &str) -> ApplyLinkOutcome {
        let trimmed = url.trim();
        if !is_safe_url(trimmed) {
            return ApplyLinkOutcome::InvalidUrl;
        }
        if self.selection.is_collapsed() {
            let b = self.selection.head.block;
            let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
            let inside_inline_code = self.active_marks.contains(InlineMarks::CODE)
                || self.blocks[b].spans.iter().any(|sp| {
                    sp.marks.contains(InlineMarks::CODE)
                        && off > sp.range.start
                        && off < sp.range.end
                });
            if matches!(self.blocks[b].kind, BlockKind::CodeBlock { .. })
                || self.blocks[b].kind == BlockKind::HorizontalRule
                || inside_inline_code
            {
                return ApplyLinkOutcome::NotAllowedInContext;
            }
            if let Some(link_range) = enclosing_link_range(&self.blocks[b], off) {
                let edit = self.begin_checked_edit(trimmed.len().saturating_add(8));
                self.marked_range = None;
                apply_link_to_block_range(&mut self.blocks[b], link_range, trimmed);
                if !self.commit_or_rollback(edit) {
                    return ApplyLinkOutcome::LimitExceeded;
                }
                self.dirty = true;
                return ApplyLinkOutcome::Applied;
            }
            let edit = self.begin_checked_edit(trimmed.len().saturating_mul(2).saturating_add(16));
            self.marked_range = None;
            self.blocks[b].text.insert_str(off, trimmed);
            self.blocks[b].update_footnote_refs_for_replace(off..off, trimmed.len());
            self.blocks[b].update_spans_for_replace(
                off..off,
                trimmed.len(),
                InlineMarks::NONE,
                Some(trimmed.to_owned()),
            );
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, off + trimmed.len()));
            if !self.commit_or_rollback(edit) {
                return ApplyLinkOutcome::LimitExceeded;
            }
            self.dirty = true;
            return ApplyLinkOutcome::Applied;
        }

        if self.is_selection_in_code_or_hr_only() {
            return ApplyLinkOutcome::NotAllowedInContext;
        }
        let (start, end) = self.selection.ordered();
        let extra = (end.block - start.block + 1).saturating_mul(trimmed.len() + 8);
        let edit = self.begin_checked_edit(extra);
        self.marked_range = None;
        for (b, block) in self.blocks[start.block..=end.block]
            .iter_mut()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            if block.kind == BlockKind::HorizontalRule
                || matches!(block.kind, BlockKind::CodeBlock { .. })
            {
                continue;
            }
            let seg_start = if b == start.block { start.offset } else { 0 };
            let seg_end = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            if seg_start < seg_end {
                apply_link_to_block_range(block, seg_start..seg_end, trimmed);
            }
        }
        if !self.commit_or_rollback(edit) {
            return ApplyLinkOutcome::LimitExceeded;
        }
        self.dirty = true;
        ApplyLinkOutcome::Applied
    }

    pub fn toggle_block_kind(&mut self, target: BlockKind) -> bool {
        self.toggle_block_kind_checked(target).mutated
    }

    pub fn toggle_block_kind_checked(&mut self, target: BlockKind) -> EditOutcome {
        let (start, end) = self.selection.ordered();
        let all_match =
            (start.block..=end.block).all(|b| same_block_family(&self.blocks[b].kind, &target));
        let worst_extra = (end.block - start.block + 1).saturating_mul(16);
        let edit = self.begin_checked_edit(worst_extra);
        self.marked_range = None;
        for block in &mut self.blocks[start.block..=end.block] {
            if block.kind == BlockKind::HorizontalRule {
                continue;
            }
            if all_match {
                block.kind = BlockKind::Paragraph;
            } else {
                block.kind = target.clone();
                if matches!(block.kind, BlockKind::CodeBlock { .. }) {
                    block.spans.clear();
                    block.footnote_refs.clear();
                }
            }
        }
        if !self.commit_or_rollback(edit) {
            return EditOutcome::limit_exceeded();
        }
        self.dirty = true;
        EditOutcome::mutated(false)
    }

    pub fn toggle_checklist_checked(&mut self) -> bool {
        let (start, end) = self.selection.ordered();
        let any = self.blocks[start.block..=end.block]
            .iter()
            .any(|blk| matches!(blk.kind, BlockKind::Checklist { .. }));
        if !any {
            return false;
        }
        self.push_undo();
        self.marked_range = None;
        for block in &mut self.blocks[start.block..=end.block] {
            if let BlockKind::Checklist { indent, checked } = block.kind {
                block.kind = BlockKind::Checklist {
                    indent,
                    checked: !checked,
                };
            }
        }
        self.dirty = true;
        true
    }

    pub fn toggle_checklist_at_block(&mut self, block_idx: usize) -> bool {
        let Some(BlockKind::Checklist { indent, checked }) =
            self.blocks.get(block_idx).map(|b| b.kind.clone())
        else {
            return false;
        };
        self.push_undo();
        self.marked_range = None;
        self.blocks[block_idx].kind = BlockKind::Checklist {
            indent,
            checked: !checked,
        };
        self.dirty = true;
        true
    }

    pub fn indent(&mut self) -> bool {
        self.indent_checked().mutated
    }

    pub fn indent_checked(&mut self) -> EditOutcome {
        self.marked_range = None;
        let (start, end) = self.selection.ordered();
        let can_indent = (start.block..=end.block).any(|b| match self.blocks[b].kind {
            BlockKind::BulletList { indent }
            | BlockKind::NumberedList { indent }
            | BlockKind::Checklist { indent, .. } => indent < MAX_LIST_INDENT,
            _ => false,
        });
        let any_list = (start.block..=end.block).any(|b| self.blocks[b].kind.is_list());
        if any_list {
            if !can_indent {
                return EditOutcome::unchanged();
            }
            let edit = self.begin_checked_edit((end.block - start.block + 1).saturating_mul(4));
            for block in &mut self.blocks[start.block..=end.block] {
                match block.kind {
                    BlockKind::BulletList { indent } if indent < MAX_LIST_INDENT => {
                        block.kind = BlockKind::BulletList { indent: indent + 1 };
                    }
                    BlockKind::NumberedList { indent } if indent < MAX_LIST_INDENT => {
                        block.kind = BlockKind::NumberedList { indent: indent + 1 };
                    }
                    BlockKind::Checklist { indent, checked } if indent < MAX_LIST_INDENT => {
                        block.kind = BlockKind::Checklist {
                            indent: indent + 1,
                            checked,
                        };
                    }
                    _ => {}
                }
            }
            if !self.commit_or_rollback(edit) {
                return EditOutcome::limit_exceeded();
            }
            self.dirty = true;
            return EditOutcome::mutated(false);
        }
        self.insert_text_internal("  ", false, true)
    }

    pub fn outdent(&mut self) -> bool {
        self.marked_range = None;
        let (start, end) = self.selection.ordered();
        let changed = self.blocks[start.block..=end.block]
            .iter()
            .any(|blk| blk.kind.indent() > 0 || blk.text.starts_with("  "));
        if !changed {
            return false;
        }
        self.push_undo();
        for b in start.block..=end.block {
            match self.blocks[b].kind {
                BlockKind::BulletList { indent } if indent > 0 => {
                    self.blocks[b].kind = BlockKind::BulletList { indent: indent - 1 };
                }
                BlockKind::NumberedList { indent } if indent > 0 => {
                    self.blocks[b].kind = BlockKind::NumberedList { indent: indent - 1 };
                }
                BlockKind::Checklist { indent, checked } if indent > 0 => {
                    self.blocks[b].kind = BlockKind::Checklist {
                        indent: indent - 1,
                        checked,
                    };
                }
                _ => {
                    if self.blocks[b].text.starts_with("  ") {
                        self.blocks[b].text.replace_range(0..2, "");
                        self.blocks[b].update_footnote_refs_for_replace(0..2, 0);
                        self.blocks[b].update_spans_for_replace(0..2, 0, InlineMarks::NONE, None);
                        self.recompute_block_counts(b);
                        if self.selection.anchor.block == b {
                            self.selection.anchor.offset =
                                self.selection.anchor.offset.saturating_sub(2);
                        }
                        if self.selection.head.block == b {
                            self.selection.head.offset =
                                self.selection.head.offset.saturating_sub(2);
                        }
                    }
                }
            }
        }
        self.clamp_selection();
        self.dirty = true;
        true
    }

    pub fn move_line_up(&mut self) -> bool {
        let (start, end) = self.selection.ordered();
        if start.block == 0 {
            return false;
        }
        self.push_undo();
        self.marked_range = None;
        let above = self.blocks.remove(start.block - 1);
        self.blocks.insert(end.block, above);
        self.selection.anchor.block -= 1;
        self.selection.head.block -= 1;
        self.dirty = true;
        true
    }

    pub fn move_line_down(&mut self) -> bool {
        let (start, end) = self.selection.ordered();
        if end.block + 1 >= self.blocks.len() {
            return false;
        }
        self.push_undo();
        self.marked_range = None;
        let below = self.blocks.remove(end.block + 1);
        self.blocks.insert(start.block, below);
        self.selection.anchor.block += 1;
        self.selection.head.block += 1;
        self.dirty = true;
        true
    }

    pub fn delete_current_line(&mut self) -> bool {
        self.push_undo();
        self.marked_range = None;
        let (start, end) = self.selection.ordered();
        for b in (start.block..=end.block).rev() {
            self.remove_block(b);
        }
        if self.blocks.is_empty() {
            self.blocks.push(Block::paragraph(""));
            self.total_words = 0;
            self.total_chars = 0;
        }
        let target = start.block.min(self.blocks.len() - 1);
        self.selection = Selection::collapsed(Position::new(target, 0));
        self.dirty = true;
        self.sync_active_marks();
        true
    }

    pub fn clear_slot(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.push_undo();
        self.marked_range = None;
        self.blocks = vec![Block::paragraph("")];
        self.total_words = 0;
        self.total_chars = 0;
        self.selection = Selection::collapsed(Position::new(0, 0));
        self.active_marks = InlineMarks::NONE;
        self.dirty = true;
        true
    }

    fn is_in_code_for_paste(&self) -> bool {
        if self.selection.is_collapsed() {
            let b = self.selection.head.block;
            return matches!(self.blocks[b].kind, BlockKind::CodeBlock { .. })
                || self.active_marks.contains(InlineMarks::CODE);
        }
        let (start, end) = self.selection.ordered();
        matches!(self.blocks[start.block].kind, BlockKind::CodeBlock { .. })
            || matches!(self.blocks[end.block].kind, BlockKind::CodeBlock { .. })
            || self.selection_fully_has_mark(start, end, InlineMarks::CODE)
    }

    fn is_selection_in_code_or_hr_only(&self) -> bool {
        let (start, end) = self.selection.ordered();
        for (b, blk) in self
            .blocks
            .iter()
            .enumerate()
            .take(end.block + 1)
            .skip(start.block)
        {
            if matches!(blk.kind, BlockKind::CodeBlock { .. })
                || blk.kind == BlockKind::HorizontalRule
            {
                continue;
            }
            let s = if b == start.block { start.offset } else { 0 };
            let e = if b == end.block {
                end.offset
            } else {
                blk.text.len()
            };
            if s < e && !block_range_fully_has_mark(blk, s, e, InlineMarks::CODE) {
                return false;
            }
        }
        true
    }

    fn selection_covers_entire_doc(&self) -> bool {
        if self.selection.is_collapsed() {
            return false;
        }
        let (start, end) = self.selection.ordered();
        let last = self.blocks.len() - 1;
        start == Position::new(0, 0) && end == Position::new(last, self.blocks[last].text.len())
    }

    fn selection_fully_has_mark(&self, start: Position, end: Position, mark: InlineMarks) -> bool {
        let mut saw_any = false;
        for (b, block) in self.blocks[start.block..=end.block]
            .iter()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            let seg_start = if b == start.block { start.offset } else { 0 };
            let seg_end = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            if seg_start >= seg_end {
                continue;
            }
            saw_any = true;
            if !block_range_fully_has_mark(block, seg_start, seg_end, mark) {
                return false;
            }
        }
        saw_any
    }
}
