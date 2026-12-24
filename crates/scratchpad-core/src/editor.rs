use crate::markdown::{
    from_markdown, is_closing_code_fence, normalize_line_endings, parse_code_fence,
    parse_footnote_def_prefix, parse_numbered_prefix, serialize_inline_with_footnotes, to_markdown,
    to_plain_text,
};
use crate::model::{
    Block, BlockKind, InlineMarks, InlineSpan, MAX_LIST_INDENT, Position, Selection,
    clamp_to_grapheme_boundary, is_valid_footnote_id, next_grapheme_boundary, next_word_boundary,
    prev_grapheme_boundary, prev_word_boundary, utf8_to_utf16, utf16_to_utf8, word_range_at,
};
use std::ops::Range;

const MAX_UNDO_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchSpan {
    pub block: usize,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditOutcome {
    pub mutated: bool,
    pub trigger_fired: bool,
    pub limit_exceeded: bool,
}

impl EditOutcome {
    pub const fn unchanged() -> Self {
        Self {
            mutated: false,
            trigger_fired: false,
            limit_exceeded: false,
        }
    }

    pub const fn mutated(trigger_fired: bool) -> Self {
        Self {
            mutated: true,
            trigger_fired,
            limit_exceeded: false,
        }
    }

    pub const fn limit_exceeded() -> Self {
        Self {
            mutated: false,
            trigger_fired: false,
            limit_exceeded: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyLinkOutcome {
    Applied,
    InvalidUrl,
    NotAllowedInContext,
    LimitExceeded,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LineAffinity {
    Upstream,
    #[default]
    Downstream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualCaret {
    pub position: Position,
    pub affinity: LineAffinity,
}

/// Minimal GPUI-free layout query seam for visual wrapped-line caret movement.
pub trait VisualLayout {
    fn visual_line_up(
        &self,
        caret: VisualCaret,
        target_x: Option<f32>,
    ) -> Option<(VisualCaret, f32)>;
    fn visual_line_down(
        &self,
        caret: VisualCaret,
        target_x: Option<f32>,
    ) -> Option<(VisualCaret, f32)>;
    fn visual_line_start(&self, caret: VisualCaret) -> VisualCaret;
    fn visual_line_end(&self, caret: VisualCaret) -> VisualCaret;
}

#[derive(Debug, Clone)]
struct UndoEntry {
    blocks: Vec<Block>,
    selection: Selection,
    active_marks: InlineMarks,
}

#[derive(Debug, Clone)]
pub struct SlotDocument {
    blocks: Vec<Block>,
    selection: Selection,
    caret_affinity: LineAffinity,
    preferred_x: Option<f32>,
    active_marks: InlineMarks,
    marked_range: Option<(usize, Range<usize>)>,
    total_words: usize,
    total_chars: usize,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    dirty: bool,
}

impl Default for SlotDocument {
    fn default() -> Self {
        Self::new()
    }
}

impl SlotDocument {
    pub fn new() -> Self {
        Self {
            blocks: vec![Block::paragraph("")],
            selection: Selection::collapsed(Position::new(0, 0)),
            caret_affinity: LineAffinity::Downstream,
            preferred_x: None,
            active_marks: InlineMarks::NONE,
            marked_range: None,
            total_words: 0,
            total_chars: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
        }
    }

    pub fn from_markdown(md: &str) -> Self {
        let blocks = from_markdown(md);
        let total_words = blocks.iter().map(|b| b.word_count).sum();
        let total_chars = blocks.iter().map(|b| b.char_count).sum();
        let last_block = blocks.len().saturating_sub(1);
        let last_offset = blocks[last_block].text.len();
        let pos = Position::new(last_block, last_offset);
        let active_marks = blocks[last_block].marks_at(last_offset);
        Self {
            blocks,
            selection: Selection::collapsed(pos),
            caret_affinity: LineAffinity::Downstream,
            preferred_x: None,
            active_marks,
            marked_range: None,
            total_words,
            total_chars,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
        }
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn caret_affinity(&self) -> LineAffinity {
        self.caret_affinity
    }

    pub fn visual_caret(&self) -> VisualCaret {
        VisualCaret {
            position: self.selection.head,
            affinity: self.caret_affinity,
        }
    }

    pub fn clear_preferred_x(&mut self) {
        self.preferred_x = None;
    }

    pub fn preferred_x(&self) -> Option<f32> {
        self.preferred_x
    }

    pub fn active_marks(&self) -> InlineMarks {
        self.active_marks
    }

    pub fn marked_range(&self) -> Option<(usize, Range<usize>)> {
        self.marked_range.clone()
    }

    pub fn word_count(&self) -> usize {
        self.total_words
    }

    pub fn char_count(&self) -> usize {
        self.total_chars
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.len() == 1
            && self.blocks[0].kind == BlockKind::Paragraph
            && self.blocks[0].text.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    pub fn to_markdown(&self) -> String {
        to_markdown(&self.blocks)
    }

    pub fn to_plain_text(&self) -> String {
        to_plain_text(&self.blocks)
    }

    pub fn numbered_index_for(&self, block_idx: usize) -> usize {
        let Some(Block {
            kind: BlockKind::NumberedList { indent },
            ..
        }) = self.blocks.get(block_idx)
        else {
            return 1;
        };
        let target_indent = *indent;
        let mut count = 1usize;
        let mut i = block_idx;
        while i > 0 {
            i -= 1;
            match self.blocks[i].kind {
                BlockKind::NumberedList { indent } if indent == target_indent => count += 1,
                BlockKind::NumberedList { indent } if indent > target_indent => continue,
                _ => break,
            }
        }
        count
    }

    pub fn link_at_caret(&self) -> Option<&str> {
        let pos = self.selection.head;
        self.blocks.get(pos.block)?.link_at(pos.offset)
    }

    pub fn footnote_ref_at(&self, pos: Position) -> Option<&str> {
        self.blocks.get(pos.block)?.footnote_ref_at(pos.offset)
    }

    pub fn footnote_ref_at_caret(&self) -> Option<&str> {
        self.footnote_ref_at(self.selection.head)
    }

    pub fn find_footnote_def(&self, id: &str) -> Option<usize> {
        self.blocks
            .iter()
            .position(|b| matches!(&b.kind, BlockKind::FootnoteDef { id: def_id } if def_id == id))
    }

    /// Global UTF-16 selection offset across blocks (each block boundary counts as 1 `\n` code unit)
    /// for GPUI `EntityInputHandler` IME interoperability.
    pub fn global_utf16_selection(&self) -> (Range<usize>, bool) {
        let (start, end) = self.selection.ordered();
        let reversed = self.selection.anchor > self.selection.head;
        (
            self.pos_to_global_utf16(start)..self.pos_to_global_utf16(end),
            reversed,
        )
    }

    pub fn global_utf16_marked_range(&self) -> Option<Range<usize>> {
        let (block, range) = self.marked_range.as_ref()?;
        let s = self.pos_to_global_utf16(Position::new(*block, range.start));
        let e = self.pos_to_global_utf16(Position::new(*block, range.end));
        Some(s..e)
    }

    pub fn pos_to_global_utf16(&self, pos: Position) -> usize {
        let mut total = 0;
        for (idx, block) in self.blocks.iter().enumerate() {
            if idx == pos.block {
                return total + utf8_to_utf16(&block.text, pos.offset);
            }
            total += block.text.encode_utf16().count() + 1;
        }
        total
    }

    pub fn global_utf16_to_pos(&self, utf16_offset: usize) -> Position {
        let mut remaining = utf16_offset;
        for (idx, block) in self.blocks.iter().enumerate() {
            let block_u16 = block.text.encode_utf16().count();
            if remaining <= block_u16 {
                let raw = utf16_to_utf8(&block.text, remaining);
                let offset = clamp_to_grapheme_boundary(&block.text, raw);
                return Position::new(idx, offset);
            }
            remaining = remaining.saturating_sub(block_u16 + 1);
        }
        let last = self.blocks.len() - 1;
        Position::new(last, self.blocks[last].text.len())
    }

    pub fn text_for_global_utf16_range(&self, range: Range<usize>) -> (String, Range<usize>) {
        let start = self.global_utf16_to_pos(range.start);
        let end = self.global_utf16_to_pos(range.end);
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let actual = self.pos_to_global_utf16(lo)..self.pos_to_global_utf16(hi);
        (self.extract_plain_range(lo, hi), actual)
    }

    pub fn set_selection_from_global_utf16(&mut self, range: Range<usize>, reversed: bool) {
        self.marked_range = None;
        self.preferred_x = None;
        let start = self.global_utf16_to_pos(range.start);
        let end = self.global_utf16_to_pos(range.end);
        self.selection = if reversed {
            Selection {
                anchor: end,
                head: start,
            }
        } else {
            Selection {
                anchor: start,
                head: end,
            }
        };
        self.sync_active_marks();
    }

    pub fn replace_global_utf16_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
    ) -> EditOutcome {
        self.apply_ime_replace(range_utf16, new_text, None)
    }

    pub fn replace_and_mark_global_utf16_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf16: Option<Range<usize>>,
    ) -> EditOutcome {
        let marked = if new_text.is_empty() {
            None
        } else {
            Some(new_selected_utf16)
        };
        self.apply_ime_replace(range_utf16, new_text, marked)
    }

    pub fn unmark_text(&mut self) {
        self.marked_range = None;
    }

    fn apply_ime_replace(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        mark_after: Option<Option<Range<usize>>>,
    ) -> EditOutcome {
        let range_bytes = range_utf16
            .as_ref()
            .map(|r| {
                let s = self.global_utf16_to_pos(r.start);
                let e = self.global_utf16_to_pos(r.end);
                self.byte_len_between(s, e)
            })
            .unwrap_or_else(|| self.selected_raw_bytes());
        if new_text.len() > crate::MAX_DOC_BYTES.saturating_add(range_bytes) {
            return EditOutcome::limit_exceeded();
        }
        if let Some(r) = range_utf16 {
            self.set_selection_from_global_utf16(r, false);
        } else if let Some((block, ref mrange)) = self.marked_range.clone() {
            self.selection = Selection {
                anchor: Position::new(block, mrange.start),
                head: Position::new(block, mrange.end),
            };
        }
        self.marked_range = None;

        let is_marking = mark_after.is_some();
        let start_pos = self.selection.ordered().0;
        let outcome = if is_marking {
            self.insert_text_internal(new_text, false, true)
        } else {
            self.insert_text(new_text)
        };

        if let Some(sel_u16_opt) = mark_after {
            let block_idx = start_pos.block.min(self.blocks.len() - 1);
            let start_off =
                clamp_to_grapheme_boundary(&self.blocks[block_idx].text, start_pos.offset);
            let end_off = self
                .selection
                .head
                .offset
                .min(self.blocks[block_idx].text.len());
            if start_off < end_off && self.selection.head.block == block_idx {
                self.marked_range = Some((block_idx, start_off..end_off));
                if let Some(rel_u16) = sel_u16_opt {
                    let marked_slice = &self.blocks[block_idx].text[start_off..end_off];
                    let s = start_off + utf16_to_utf8(marked_slice, rel_u16.start);
                    let e = start_off + utf16_to_utf8(marked_slice, rel_u16.end);
                    let s = clamp_to_grapheme_boundary(&self.blocks[block_idx].text, s);
                    let e = clamp_to_grapheme_boundary(&self.blocks[block_idx].text, e);
                    self.selection = Selection {
                        anchor: Position::new(block_idx, s),
                        head: Position::new(block_idx, e),
                    };
                }
            }
        }
        outcome
    }

    pub fn insert_text(&mut self, raw: &str) -> EditOutcome {
        self.insert_text_internal(raw, true, true)
    }

    fn insert_text_internal(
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
            for (k, mut blk) in parsed.into_iter().enumerate() {
                blk.normalize_spans();
                blk.recompute_counts();
                self.total_words += blk.word_count;
                self.total_chars += blk.char_count;
                self.blocks.insert(b + 1 + k, blk);
            }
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

            for (k, mut blk) in iter.enumerate() {
                blk.normalize_spans();
                blk.recompute_counts();
                self.total_words += blk.word_count;
                self.total_chars += blk.char_count;
                self.blocks.insert(b + 1 + k, blk);
                last_idx = b + 1 + k;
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
            if matches!(self.blocks[b].kind, BlockKind::CodeBlock { .. })
                || self.blocks[b].kind == BlockKind::HorizontalRule
            {
                return ApplyLinkOutcome::NotAllowedInContext;
            }
            let off = clamp_to_grapheme_boundary(&self.blocks[b].text, self.selection.head.offset);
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
        let has_eligible_segment = self.blocks[start.block..=end.block]
            .iter()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
            .any(|(b, block)| {
                if block.kind == BlockKind::HorizontalRule
                    || matches!(block.kind, BlockKind::CodeBlock { .. })
                {
                    return false;
                }
                let seg_start = if b == start.block { start.offset } else { 0 };
                let seg_end = if b == end.block {
                    end.offset
                } else {
                    block.text.len()
                };
                seg_start < seg_end
            });
        if !has_eligible_segment {
            return ApplyLinkOutcome::NotAllowedInContext;
        }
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

    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.capture_undo_entry();
        self.redo_stack.push(current);
        self.restore_undo_entry(entry);
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.capture_undo_entry();
        self.undo_stack.push(current);
        self.restore_undo_entry(entry);
        self.dirty = true;
        true
    }

    // --- Navigation & Selection ---

    pub fn set_cursor(&mut self, pos: Position, extend: bool) {
        self.set_cursor_with_affinity(pos, extend, LineAffinity::Downstream);
    }

    pub fn set_cursor_with_affinity(
        &mut self,
        pos: Position,
        extend: bool,
        affinity: LineAffinity,
    ) {
        self.marked_range = None;
        self.preferred_x = None;
        self.caret_affinity = affinity;
        let clamped = self.clamp_position(pos);
        if extend {
            self.selection.head = clamped;
        } else {
            self.selection = Selection::collapsed(clamped);
        }
        self.sync_active_marks();
    }

    pub fn set_selection_range(
        &mut self,
        anchor: Position,
        head: Position,
        affinity: LineAffinity,
    ) {
        self.marked_range = None;
        self.preferred_x = None;
        self.caret_affinity = affinity;
        self.selection = Selection {
            anchor: self.clamp_position(anchor),
            head: self.clamp_position(head),
        };
        self.sync_active_marks();
    }

    pub fn word_range_at(&self, pos: Position) -> (Position, Position) {
        let clamped = self.clamp_position(pos);
        let (lo, hi) = word_range_at(&self.blocks[clamped.block].text, clamped.offset);
        (
            Position::new(clamped.block, lo),
            Position::new(clamped.block, hi),
        )
    }

    pub fn block_range(&self, block_idx: usize) -> (Position, Position) {
        let idx = block_idx.min(self.blocks.len() - 1);
        (
            Position::new(idx, 0),
            Position::new(idx, self.blocks[idx].text.len()),
        )
    }

    pub fn doc_range(&self) -> (Position, Position) {
        let last = self.blocks.len() - 1;
        (
            Position::new(0, 0),
            Position::new(last, self.blocks[last].text.len()),
        )
    }

    pub fn collapse_selection(&mut self) -> bool {
        if self.selection.is_collapsed() {
            return false;
        }
        self.preferred_x = None;
        self.selection = Selection::collapsed(self.selection.head);
        self.sync_active_marks();
        true
    }

    pub fn select_all(&mut self) {
        self.marked_range = None;
        self.preferred_x = None;
        self.caret_affinity = LineAffinity::Downstream;
        let last = self.blocks.len() - 1;
        self.selection = Selection {
            anchor: Position::new(0, 0),
            head: Position::new(last, self.blocks[last].text.len()),
        };
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend && !self.selection.is_collapsed() {
            let (start, _) = self.selection.ordered();
            self.set_cursor(start, false);
            return;
        }
        let pos = self.selection.head;
        let target = if pos.offset > 0 {
            let mut off = prev_grapheme_boundary(&self.blocks[pos.block].text, pos.offset);
            if let Some(r) = self.blocks[pos.block].footnote_ref_containing_strict(off) {
                off = r.range.start;
            }
            Position::new(pos.block, off)
        } else if pos.block > 0 {
            let prev_b = pos.block - 1;
            Position::new(prev_b, self.blocks[prev_b].text.len())
        } else {
            pos
        };
        self.set_cursor(target, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && !self.selection.is_collapsed() {
            let (_, end) = self.selection.ordered();
            self.set_cursor(end, false);
            return;
        }
        let pos = self.selection.head;
        let block_len = self.blocks[pos.block].text.len();
        let target = if pos.offset < block_len {
            let mut off = next_grapheme_boundary(&self.blocks[pos.block].text, pos.offset);
            if let Some(r) = self.blocks[pos.block].footnote_ref_containing_strict(off) {
                off = r.range.end;
            }
            Position::new(pos.block, off)
        } else if pos.block + 1 < self.blocks.len() {
            Position::new(pos.block + 1, 0)
        } else {
            pos
        };
        self.set_cursor(target, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let pos = self.selection.head;
        let target = if pos.offset > 0 {
            let mut off = prev_word_boundary(&self.blocks[pos.block].text, pos.offset);
            if let Some(r) = self.blocks[pos.block].footnote_ref_containing_strict(off) {
                off = r.range.start;
            }
            Position::new(pos.block, off)
        } else if pos.block > 0 {
            let prev_b = pos.block - 1;
            Position::new(prev_b, self.blocks[prev_b].text.len())
        } else {
            pos
        };
        self.set_cursor(target, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let pos = self.selection.head;
        let block_len = self.blocks[pos.block].text.len();
        let target = if pos.offset < block_len {
            let mut off = next_word_boundary(&self.blocks[pos.block].text, pos.offset);
            if let Some(r) = self.blocks[pos.block].footnote_ref_containing_strict(off) {
                off = r.range.end;
            }
            Position::new(pos.block, off)
        } else if pos.block + 1 < self.blocks.len() {
            Position::new(pos.block + 1, 0)
        } else {
            pos
        };
        self.set_cursor(target, extend);
    }

    pub fn move_up(&mut self, extend: bool) {
        let pos = self.selection.head;
        let target = if pos.block > 0 {
            let prev_b = pos.block - 1;
            let off = clamp_to_grapheme_boundary(&self.blocks[prev_b].text, pos.offset);
            Position::new(prev_b, off)
        } else {
            Position::new(0, 0)
        };
        self.set_cursor(target, extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        let pos = self.selection.head;
        let target = if pos.block + 1 < self.blocks.len() {
            let next_b = pos.block + 1;
            let off = clamp_to_grapheme_boundary(&self.blocks[next_b].text, pos.offset);
            Position::new(next_b, off)
        } else {
            let last = self.blocks.len() - 1;
            Position::new(last, self.blocks[last].text.len())
        };
        self.set_cursor(target, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        self.set_cursor(Position::new(self.selection.head.block, 0), extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let b = self.selection.head.block;
        self.set_cursor(Position::new(b, self.blocks[b].text.len()), extend);
    }

    pub fn move_up_visual(&mut self, extend: bool, layout: &dyn VisualLayout) {
        let caret = self.visual_caret();
        if let Some((next, x)) = layout.visual_line_up(caret, self.preferred_x) {
            let sticky_x = self.preferred_x.unwrap_or(x);
            self.set_cursor_with_affinity(next.position, extend, next.affinity);
            self.preferred_x = Some(sticky_x);
        } else {
            self.set_cursor_with_affinity(Position::new(0, 0), extend, LineAffinity::Downstream);
        }
    }

    pub fn move_down_visual(&mut self, extend: bool, layout: &dyn VisualLayout) {
        let caret = self.visual_caret();
        if let Some((next, x)) = layout.visual_line_down(caret, self.preferred_x) {
            let sticky_x = self.preferred_x.unwrap_or(x);
            self.set_cursor_with_affinity(next.position, extend, next.affinity);
            self.preferred_x = Some(sticky_x);
        } else {
            let last = self.blocks.len() - 1;
            self.set_cursor_with_affinity(
                Position::new(last, self.blocks[last].text.len()),
                extend,
                LineAffinity::Downstream,
            );
        }
    }

    pub fn move_line_start_visual(&mut self, extend: bool, layout: &dyn VisualLayout) {
        let next = layout.visual_line_start(self.visual_caret());
        self.set_cursor_with_affinity(next.position, extend, next.affinity);
    }

    pub fn move_line_end_visual(&mut self, extend: bool, layout: &dyn VisualLayout) {
        let next = layout.visual_line_end(self.visual_caret());
        self.set_cursor_with_affinity(next.position, extend, next.affinity);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.set_cursor(Position::new(0, 0), extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        let last = self.blocks.len() - 1;
        self.set_cursor(Position::new(last, self.blocks[last].text.len()), extend);
    }

    pub fn selected_markdown(&self) -> Option<String> {
        if self.selection.is_collapsed() {
            return None;
        }
        let (start, end) = self.selection.ordered();
        if start.block == end.block {
            let b = &self.blocks[start.block];
            let slice_text = &b.text[start.offset..end.offset];
            let slice_spans = b.slice_spans(start.offset..end.offset);
            let slice_fns = b.slice_footnote_refs(start.offset..end.offset);
            if slice_spans.is_empty() && slice_fns.is_empty() {
                return Some(slice_text.to_owned());
            }
            let mut out = String::new();
            serialize_inline_with_footnotes(slice_text, &slice_spans, &slice_fns, &mut out);
            return Some(out);
        }
        let mut sub_blocks = Vec::new();
        for (b, block) in self.blocks[start.block..=end.block]
            .iter()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            let seg_s = if b == start.block { start.offset } else { 0 };
            let seg_e = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            let mut blk = Block::new(block.kind.clone(), &block.text[seg_s..seg_e]);
            blk.spans = block.slice_spans(seg_s..seg_e);
            blk.footnote_refs = block.slice_footnote_refs(seg_s..seg_e);
            blk.normalize_spans();
            sub_blocks.push(blk);
        }
        Some(to_markdown(&sub_blocks))
    }

    pub fn selected_plain_text(&self) -> Option<String> {
        if self.selection.is_collapsed() {
            return None;
        }
        let (start, end) = self.selection.ordered();
        Some(self.extract_plain_range(start, end))
    }

    pub fn find_matches(&self, query: &str) -> Vec<MatchSpan> {
        if query.is_empty() {
            return Vec::new();
        }
        let q_lower = query.to_lowercase();
        let mut matches = Vec::new();
        for (b_idx, block) in self.blocks.iter().enumerate() {
            if block.text.is_empty() {
                continue;
            }
            let lower = block.text.to_lowercase();
            // Only map byte ranges directly when ASCII/length-preserving; fallback char-by-char otherwise.
            if lower.len() == block.text.len() {
                let mut from = 0;
                while let Some(rel) = lower[from..].find(&q_lower) {
                    let s = from + rel;
                    let e = s + q_lower.len();
                    if block.text.is_char_boundary(s) && block.text.is_char_boundary(e) {
                        matches.push(MatchSpan {
                            block: b_idx,
                            range: s..e,
                        });
                    }
                    from = e.max(from + 1);
                }
            } else {
                // Non-length-preserving Unicode casefold fallback (e.g. Turkish İ -> i\u{307} / ß)
                let orig_chars: Vec<(usize, char)> = block.text.char_indices().collect();
                let q_chars: Vec<char> = q_lower.chars().collect();
                let mut i = 0;
                while i < orig_chars.len() {
                    let mut orig_idx = i;
                    let mut q_idx = 0;
                    let mut ok = true;
                    while q_idx < q_chars.len() {
                        if orig_idx >= orig_chars.len() {
                            ok = false;
                            break;
                        }
                        for lc in orig_chars[orig_idx].1.to_lowercase() {
                            if q_chars.get(q_idx) != Some(&lc) {
                                ok = false;
                                break;
                            }
                            q_idx += 1;
                        }
                        if !ok {
                            break;
                        }
                        orig_idx += 1;
                    }
                    if ok && q_idx == q_chars.len() {
                        let s = orig_chars[i].0;
                        let e = orig_chars
                            .get(orig_idx)
                            .map_or(block.text.len(), |&(b, _)| b);
                        matches.push(MatchSpan {
                            block: b_idx,
                            range: s..e,
                        });
                        i = orig_idx.max(i + 1);
                    } else {
                        i += 1;
                    }
                }
            }
        }
        matches
    }

    // --- Live Markdown Input Triggers ---

    fn try_apply_live_triggers(&mut self, block_idx: usize) -> bool {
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

    fn try_autolink_trailing_url_no_undo(&mut self, block_idx: usize, word_end: usize) -> bool {
        let Some((range, url_owned)) = self.find_trailing_autolink_candidate(block_idx, word_end)
        else {
            return false;
        };
        apply_link_to_block_range(&mut self.blocks[block_idx], range, &url_owned);
        true
    }

    // --- Internal helpers ---

    fn byte_len_between(&self, a: Position, b: Position) -> usize {
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return 0;
        }
        if start.block == end.block {
            return end.offset.saturating_sub(start.offset);
        }
        let mut total = 0usize;
        for (i, blk) in self
            .blocks
            .iter()
            .enumerate()
            .take(end.block.min(self.blocks.len() - 1) + 1)
            .skip(start.block)
        {
            let s = if i == start.block {
                start.offset.min(blk.text.len())
            } else {
                0
            };
            let e = if i == end.block {
                end.offset.min(blk.text.len())
            } else {
                blk.text.len()
            };
            total = total.saturating_add(e.saturating_sub(s));
            if i < end.block {
                total = total.saturating_add(1);
            }
        }
        total
    }

    fn selected_raw_bytes(&self) -> usize {
        if self.selection.is_collapsed() {
            return 0;
        }
        let (start, end) = self.selection.ordered();
        self.byte_len_between(start, end)
    }

    fn begin_checked_edit(&mut self, worst_extra: usize) -> CheckedEdit {
        if self
            .estimated_serialized_bytes()
            .saturating_add(worst_extra)
            <= crate::MAX_DOC_BYTES
        {
            self.push_undo();
            return CheckedEdit { snapshot: None };
        }
        CheckedEdit {
            snapshot: Some(CheckedEditSnapshot {
                entry: self.capture_undo_entry(),
                extra_undo: None,
                prev_dirty: self.dirty,
                prev_marked: self.marked_range.clone(),
            }),
        }
    }

    fn push_secondary_undo(&mut self, edit: &mut CheckedEdit) {
        if let Some(ref mut snap) = edit.snapshot {
            snap.extra_undo = Some(self.capture_undo_entry());
        } else {
            self.push_undo();
        }
    }

    fn commit_or_rollback(&mut self, edit: CheckedEdit) -> bool {
        let Some(snap) = edit.snapshot else {
            return true;
        };
        if self.to_markdown().len() <= crate::MAX_DOC_BYTES {
            self.push_undo_entry(snap.entry);
            if let Some(extra) = snap.extra_undo {
                self.push_undo_entry(extra);
            }
            true
        } else {
            self.restore_undo_entry(snap.entry);
            self.dirty = snap.prev_dirty;
            self.marked_range = snap.prev_marked;
            false
        }
    }

    fn estimated_serialized_bytes(&self) -> usize {
        let mut total = self.blocks.len().saturating_mul(12);
        for b in &self.blocks {
            total = total.saturating_add(b.text.len().saturating_mul(2));
            for sp in &b.spans {
                total = total
                    .saturating_add(24 + sp.link.as_ref().map_or(0, |u| u.len().saturating_mul(2)));
            }
            for r in &b.footnote_refs {
                total = total.saturating_add(r.id.len() + 4);
            }
        }
        total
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

    fn delete_selection_no_undo(&mut self) {
        if self.selection.is_collapsed() {
            return;
        }
        let (start, end) = self.selection.ordered();
        if start.block == end.block {
            let b = start.block;
            let range = self.blocks[b].expand_range_for_footnote_refs(start.offset..end.offset);
            self.blocks[b].text.replace_range(range.clone(), "");
            self.blocks[b].update_footnote_refs_for_replace(range.clone(), 0);
            self.blocks[b].update_spans_for_replace(range.clone(), 0, InlineMarks::NONE, None);
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, range.start));
            return;
        }

        // Preserve right suffix of end block, remove intermediate blocks, merge into start block.
        let end_off = self.blocks[end.block]
            .expand_range_for_footnote_refs(0..end.offset)
            .end;
        let end_len = self.blocks[end.block].text.len();
        let right_tail_text = self.blocks[end.block].text[end_off..].to_owned();
        let right_tail_spans = self.blocks[end.block].slice_spans(end_off..end_len);
        let right_tail_fns = self.blocks[end.block].slice_footnote_refs(end_off..end_len);
        let tail_block = Block {
            kind: BlockKind::Paragraph,
            text: right_tail_text,
            spans: right_tail_spans,
            footnote_refs: right_tail_fns,
            word_count: 0,
            char_count: 0,
        };

        for b in ((start.block + 1)..=end.block).rev() {
            self.remove_block(b);
        }

        let sb = start.block;
        let old_len = self.blocks[sb].text.len();
        let start_off = self.blocks[sb]
            .expand_range_for_footnote_refs(start.offset..old_len)
            .start;
        self.blocks[sb].text.truncate(start_off);
        self.blocks[sb].update_footnote_refs_for_replace(start_off..old_len, 0);
        self.blocks[sb].update_spans_for_replace(start_off..old_len, 0, InlineMarks::NONE, None);
        if self.blocks[sb].kind == BlockKind::HorizontalRule {
            self.blocks[sb].kind = BlockKind::Paragraph;
        }
        self.blocks[sb].append_from(&tail_block);
        self.recompute_block_counts(sb);
        self.selection = Selection::collapsed(Position::new(sb, start_off));
    }

    fn split_block_at(&mut self, block_idx: usize, offset: usize, next_kind: BlockKind) {
        let len = self.blocks[block_idx].text.len();
        let off = self.blocks[block_idx].snap_out_of_footnote_ref(clamp_to_grapheme_boundary(
            &self.blocks[block_idx].text,
            offset,
        ));
        let right_text = self.blocks[block_idx].text[off..].to_owned();
        let right_spans = self.blocks[block_idx].slice_spans(off..len);
        let right_fns = self.blocks[block_idx].slice_footnote_refs(off..len);

        self.blocks[block_idx].text.truncate(off);
        self.blocks[block_idx].update_footnote_refs_for_replace(off..len, 0);
        self.blocks[block_idx].update_spans_for_replace(off..len, 0, InlineMarks::NONE, None);
        self.recompute_block_counts(block_idx);

        let mut next_block = Block {
            kind: next_kind,
            text: right_text,
            spans: right_spans,
            footnote_refs: right_fns,
            word_count: 0,
            char_count: 0,
        };
        next_block.normalize_spans();
        next_block.recompute_counts();
        self.total_words += next_block.word_count;
        self.total_chars += next_block.char_count;
        self.blocks.insert(block_idx + 1, next_block);
    }

    fn remove_block(&mut self, block_idx: usize) -> Block {
        let removed = self.blocks.remove(block_idx);
        self.total_words = self.total_words.saturating_sub(removed.word_count);
        self.total_chars = self.total_chars.saturating_sub(removed.char_count);
        removed
    }

    fn recompute_block_counts(&mut self, block_idx: usize) {
        let old_w = self.blocks[block_idx].word_count;
        let old_c = self.blocks[block_idx].char_count;
        self.blocks[block_idx].recompute_counts();
        self.total_words = self.total_words - old_w + self.blocks[block_idx].word_count;
        self.total_chars = self.total_chars - old_c + self.blocks[block_idx].char_count;
    }

    fn extract_plain_range(&self, start: Position, end: Position) -> String {
        if start.block == end.block {
            return self.blocks[start.block].text[start.offset..end.offset].to_owned();
        }
        let mut out = String::new();
        for (b, block) in self.blocks[start.block..=end.block]
            .iter()
            .enumerate()
            .map(|(i, blk)| (start.block + i, blk))
        {
            if b > start.block {
                out.push('\n');
            }
            let s = if b == start.block { start.offset } else { 0 };
            let e = if b == end.block {
                end.offset
            } else {
                block.text.len()
            };
            out.push_str(&block.text[s..e]);
        }
        out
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

    fn push_undo(&mut self) {
        self.preferred_x = None;
        self.caret_affinity = LineAffinity::Downstream;
        let entry = self.capture_undo_entry();
        self.push_undo_entry(entry);
    }

    fn push_undo_entry(&mut self, entry: UndoEntry) {
        if self.undo_stack.len() >= MAX_UNDO_ENTRIES {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(entry);
        self.redo_stack.clear();
    }

    fn capture_undo_entry(&self) -> UndoEntry {
        UndoEntry {
            blocks: self.blocks.clone(),
            selection: self.selection,
            active_marks: self.active_marks,
        }
    }

    fn restore_undo_entry(&mut self, entry: UndoEntry) {
        self.blocks = entry.blocks;
        self.selection = entry.selection;
        self.active_marks = entry.active_marks;
        self.marked_range = None;
        self.preferred_x = None;
        self.caret_affinity = LineAffinity::Downstream;
        self.total_words = self.blocks.iter().map(|b| b.word_count).sum();
        self.total_chars = self.blocks.iter().map(|b| b.char_count).sum();
        self.clamp_selection();
    }

    fn clamp_position(&self, pos: Position) -> Position {
        let b = pos.block.min(self.blocks.len() - 1);
        let off = self.blocks[b]
            .snap_out_of_footnote_ref(clamp_to_grapheme_boundary(&self.blocks[b].text, pos.offset));
        Position::new(b, off)
    }

    fn clamp_selection(&mut self) {
        self.selection.anchor = self.clamp_position(self.selection.anchor);
        self.selection.head = self.clamp_position(self.selection.head);
    }

    fn sync_active_marks(&mut self) {
        let pos = self.selection.head;
        self.active_marks = self.blocks[pos.block].marks_at(pos.offset);
    }

    /// Runtime invariant verification used by unit and property-based tests.
    pub fn assert_invariants(&self) {
        assert!(!self.blocks.is_empty(), "blocks must never be empty");
        let mut expected_words = 0usize;
        let mut expected_chars = 0usize;

        for (i, block) in self.blocks.iter().enumerate() {
            if block.kind == BlockKind::HorizontalRule {
                assert!(block.text.is_empty(), "HR block {i} must have empty text");
                assert!(block.spans.is_empty(), "HR block {i} must have no spans");
                assert!(
                    block.footnote_refs.is_empty(),
                    "HR block {i} must have no footnote refs"
                );
            }
            if matches!(block.kind, BlockKind::CodeBlock { .. }) {
                assert!(
                    block.spans.is_empty(),
                    "CodeBlock {i} must have no inline spans"
                );
                assert!(
                    block.footnote_refs.is_empty(),
                    "CodeBlock {i} must have no footnote refs"
                );
            }
            if let BlockKind::FootnoteDef { ref id } = block.kind {
                assert!(
                    is_valid_footnote_id(id),
                    "invalid FootnoteDef id {id:?} in block {i}"
                );
            }
            let mut prev_fn_end = 0usize;
            for r in &block.footnote_refs {
                assert!(
                    is_valid_footnote_id(&r.id),
                    "invalid FootnoteRef id {:?} in block {i}",
                    r.id
                );
                assert!(
                    r.range.start < r.range.end && r.range.end <= block.text.len(),
                    "footnote ref range OOB in block {i}"
                );
                assert!(
                    block.text.is_char_boundary(r.range.start)
                        && block.text.is_char_boundary(r.range.end),
                    "footnote ref not on UTF-8 boundary in block {i}"
                );
                assert!(
                    r.range.start >= prev_fn_end,
                    "overlapping/unsorted footnote refs in block {i}"
                );
                assert_eq!(
                    &block.text[r.range.clone()],
                    format!("[{}]", r.id),
                    "footnote ref text mismatch in block {i}"
                );
                prev_fn_end = r.range.end;
            }
            let mut prev_end = 0usize;
            for span in &block.spans {
                assert!(span.range.start < span.range.end, "empty span in block {i}");
                assert!(span.range.end <= block.text.len(), "span OOB in block {i}");
                assert!(
                    block.text.is_char_boundary(span.range.start)
                        && block.text.is_char_boundary(span.range.end),
                    "span not on UTF-8 char boundary in block {i}"
                );
                assert!(
                    span.range.start >= prev_end,
                    "overlapping/unsorted spans in block {i}"
                );
                assert!(!span.is_unstyled(), "unstyled span in block {i}");
                if span.marks.contains(InlineMarks::CODE) {
                    assert_eq!(span.marks, InlineMarks::CODE);
                    assert!(span.link.is_none());
                    assert!(
                        !block.has_footnote_ref_overlapping(span.range.clone()),
                        "CODE overlaps FootnoteRef in block {i}"
                    );
                }
                if span.link.is_some() {
                    assert!(
                        !block.has_footnote_ref_overlapping(span.range.clone()),
                        "Link overlaps FootnoteRef in block {i}"
                    );
                }
                assert!(
                    !(span.marks.contains(InlineMarks::SUBSCRIPT)
                        && span.marks.contains(InlineMarks::SUPERSCRIPT)),
                    "mutually exclusive sub/sup marks both set in block {i}"
                );
                prev_end = span.range.end;
            }
            let w = block.text.split_whitespace().count();
            let c = unicode_segmentation::UnicodeSegmentation::graphemes(block.text.as_str(), true)
                .count();
            assert_eq!(block.word_count, w, "word count drift in block {i}");
            assert_eq!(block.char_count, c, "char count drift in block {i}");
            expected_words += w;
            expected_chars += c;
        }
        assert_eq!(self.total_words, expected_words, "total_words drift");
        assert_eq!(self.total_chars, expected_chars, "total_chars drift");

        for pos in [self.selection.anchor, self.selection.head] {
            assert!(pos.block < self.blocks.len(), "selection block OOB");
            assert!(
                pos.offset <= self.blocks[pos.block].text.len(),
                "selection offset OOB"
            );
            assert_eq!(
                clamp_to_grapheme_boundary(&self.blocks[pos.block].text, pos.offset),
                pos.offset,
                "selection offset not on grapheme boundary"
            );
            assert!(
                self.blocks[pos.block]
                    .footnote_ref_containing_strict(pos.offset)
                    .is_none(),
                "selection offset inside atomic FootnoteRef"
            );
        }
        if let Some((b_idx, ref mr)) = self.marked_range {
            assert!(b_idx < self.blocks.len(), "marked_range block OOB");
            let text = &self.blocks[b_idx].text;
            assert!(
                mr.start <= mr.end && mr.end <= text.len(),
                "marked_range OOB"
            );
            assert!(
                text.is_char_boundary(mr.start) && text.is_char_boundary(mr.end),
                "marked_range not on UTF-8 char boundary"
            );
        }
    }
}

/// Iteratively trims trailing sentence punctuation and unmatched closing parens per GFM §6.9.1.
pub(crate) fn trim_autolink_trailing_punct(mut s: &str) -> &str {
    loop {
        let prev_len = s.len();
        s = s.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        while s.ends_with(')') {
            let opens = s.bytes().filter(|&b| b == b'(').count();
            let closes = s.bytes().filter(|&b| b == b')').count();
            if closes > opens {
                s = &s[..s.len() - 1];
            } else {
                break;
            }
        }
        if s.len() == prev_len {
            break;
        }
    }
    s
}

pub fn is_safe_url(url: &str) -> bool {
    if url.is_empty()
        || url.len() > crate::MAX_URL_BYTES
        || url
            .chars()
            .any(|c| c == '\0' || c.is_control() || c.is_whitespace())
    {
        return false;
    }
    for prefix in ["https://", "http://", "mailto:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return !rest.is_empty();
        }
    }
    false
}

struct CheckedEditSnapshot {
    entry: UndoEntry,
    extra_undo: Option<UndoEntry>,
    prev_dirty: bool,
    prev_marked: Option<(usize, Range<usize>)>,
}

struct CheckedEdit {
    snapshot: Option<CheckedEditSnapshot>,
}

fn block_range_fully_has_mark(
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

fn enclosing_link_range(block: &Block, offset: usize) -> Option<Range<usize>> {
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

fn autolink_block_bare_urls(block: &mut Block) {
    if matches!(block.kind, BlockKind::CodeBlock { .. }) || block.kind == BlockKind::HorizontalRule
    {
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
        let blocked = block.has_footnote_ref_overlapping(tok_start..url_end)
            || block.spans.iter().any(|sp| {
                sp.range.start < url_end
                    && sp.range.end > tok_start
                    && (sp.marks.contains(InlineMarks::CODE) || sp.link.is_some())
            });
        if !blocked {
            ranges_to_link.push((tok_start..url_end, trimmed.to_owned()));
        }
    }
    for (r, url) in ranges_to_link {
        apply_link_to_block_range(block, r, &url);
    }
}

fn same_block_family(a: &BlockKind, b: &BlockKind) -> bool {
    match (a, b) {
        (BlockKind::Paragraph, BlockKind::Paragraph)
        | (BlockKind::Blockquote, BlockKind::Blockquote)
        | (BlockKind::DefinitionDesc, BlockKind::DefinitionDesc)
        | (BlockKind::HorizontalRule, BlockKind::HorizontalRule)
        | (BlockKind::BulletList { .. }, BlockKind::BulletList { .. })
        | (BlockKind::NumberedList { .. }, BlockKind::NumberedList { .. })
        | (BlockKind::Checklist { .. }, BlockKind::Checklist { .. }) => true,
        (BlockKind::Heading(x), BlockKind::Heading(y)) => x == y,
        (BlockKind::FootnoteDef { id: x }, BlockKind::FootnoteDef { id: y }) => x == y,
        (BlockKind::CodeBlock { .. }, BlockKind::CodeBlock { .. }) => true,
        _ => false,
    }
}

fn apply_mark_to_block_range(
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
    if enable && mark == InlineMarks::CODE {
        for r in &block.footnote_refs {
            boundaries.push(r.range.start);
            boundaries.push(r.range.end);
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

        if s >= range.start && e <= range.end {
            if enable {
                if mark == InlineMarks::CODE {
                    if !block.has_footnote_ref_overlapping(s..e) {
                        marks = InlineMarks::CODE;
                        link = None;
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
            });
        }
    }
    block.spans = rebuilt;
    block.normalize_spans();
}

fn apply_link_to_block_range(block: &mut Block, range: Range<usize>, url: &str) {
    let mut boundaries = vec![range.start, range.end];
    for s in &block.spans {
        boundaries.push(s.range.start);
        boundaries.push(s.range.end);
    }
    for r in &block.footnote_refs {
        boundaries.push(r.range.start);
        boundaries.push(r.range.end);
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
        if s >= range.start && e <= range.end && !block.has_footnote_ref_overlapping(s..e) {
            marks = marks.difference(InlineMarks::CODE);
            link = Some(url.to_owned());
        }
        if !marks.is_empty() || link.is_some() {
            rebuilt.push(InlineSpan {
                range: s..e,
                marks,
                link,
            });
        }
    }
    block.spans = rebuilt;
    block.normalize_spans();
}

fn clear_spans_in_range(block: &mut Block, range: Range<usize>) {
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
                });
            }
            if span.range.end > range.end {
                next.push(InlineSpan {
                    range: range.end..span.range.end,
                    marks: span.marks,
                    link: span.link,
                });
            }
        }
    }
    block.spans = next;
    block.normalize_spans();
}
