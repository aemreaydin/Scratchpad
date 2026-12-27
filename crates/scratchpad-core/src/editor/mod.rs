mod editing;
mod ime;
mod invariants;
mod navigation;
mod spans;
mod triggers;

pub use spans::{is_safe_image_source, is_safe_url, normalize_link_ref_label};

use crate::markdown::{from_markdown, to_markdown, to_plain_text};
use crate::model::{
    Block, BlockKind, InlineMarks, Position, Selection, clamp_to_grapheme_boundary,
};
use std::ops::Range;

const MAX_UNDO_ENTRIES: usize = 256;
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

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
        self.repair_structural_invariants();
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

    pub(super) fn estimate_blocks_bytes(blocks: &[Block]) -> usize {
        let mut total = blocks.len().saturating_mul(16);
        for b in blocks {
            total = total.saturating_add(b.text.len().saturating_mul(2));
            for sp in &b.spans {
                total = total
                    .saturating_add(24 + sp.link.as_ref().map_or(0, |u| u.len().saturating_mul(2)));
            }
            for r in &b.footnote_refs {
                total = total.saturating_add(r.id.len() + 4);
            }
            for img in &b.images {
                total = total.saturating_add(
                    img.alt.len()
                        + img.url.len().saturating_mul(2)
                        + img.title.as_ref().map_or(0, |t| t.len() + 4)
                        + 8,
                );
            }
            for em in &b.emojis {
                total = total.saturating_add(em.shortcode.len() + 4);
            }
            match &b.kind {
                BlockKind::TableRow { alignments, .. } => {
                    total = total.saturating_add(alignments.len().saturating_mul(12));
                }
                BlockKind::Callout { .. } => {
                    total = total.saturating_add(20);
                }
                BlockKind::LinkRefDef { label, title } => {
                    total = total.saturating_add(
                        label.len() + title.as_ref().map_or(0, |t| t.len() + 4) + 12,
                    );
                }
                _ => {}
            }
        }
        total
    }

    fn estimated_serialized_bytes(&self) -> usize {
        Self::estimate_blocks_bytes(&self.blocks)
    }

    /// Repairs cross-block structural invariants (`TableRow` header/column runs, `FootnoteCont`
    /// parent runs, raw-text/hard-break cleanup) after mutations.
    pub(super) fn repair_structural_invariants(&mut self) {
        let len = self.blocks.len();
        for i in 0..len {
            if let BlockKind::TableRow {
                is_header,
                ref alignments,
            } = self.blocks[i].kind
            {
                let cols = alignments.len();
                let matches_prev = i > 0
                    && matches!(
                        &self.blocks[i - 1].kind,
                        BlockKind::TableRow { alignments: pa, .. } if pa.len() == cols
                    );
                if !is_header
                    && !matches_prev
                    && let BlockKind::TableRow {
                        ref mut is_header, ..
                    } = self.blocks[i].kind
                {
                    *is_header = true;
                }
            }
            if let BlockKind::FootnoteCont { ref id } = self.blocks[i].kind {
                let id_owned = id.clone();
                let valid_prev = i > 0
                    && (matches!(&self.blocks[i - 1].kind, BlockKind::FootnoteDef { id: p } | BlockKind::FootnoteCont { id: p } if p == &id_owned)
                        || (self.blocks[i - 1].kind == BlockKind::Paragraph
                            && self.blocks[i - 1].text.is_empty()
                            && i >= 2
                            && matches!(&self.blocks[i - 2].kind, BlockKind::FootnoteDef { id: p } | BlockKind::FootnoteCont { id: p } if p == &id_owned)));
                if !valid_prev {
                    let already_defined = self.blocks[..i].iter().any(
                        |b| matches!(&b.kind, BlockKind::FootnoteDef { id: p } if p == &id_owned),
                    );
                    if already_defined {
                        self.blocks[i].kind = BlockKind::Paragraph;
                    } else {
                        self.blocks[i].kind = BlockKind::FootnoteDef { id: id_owned };
                    }
                }
            }
            if self.blocks[i].hard_break
                && (!self.blocks[i].kind.allows_hard_break()
                    || self.blocks[i].text.is_empty()
                    || i + 1 >= len)
            {
                self.blocks[i].hard_break = false;
            }
        }
    }

    fn delete_selection_no_undo(&mut self) {
        if self.selection.is_collapsed() {
            return;
        }
        let (start, end) = self.selection.ordered();
        if start.block == end.block {
            let b = start.block;
            let range = self.blocks[b].expand_range_for_atomic_ranges(start.offset..end.offset);
            if matches!(self.blocks[b].kind, BlockKind::TableRow { .. })
                && self.blocks[b].text[range.clone()].contains('\t')
            {
                // Preserve `\t` cell separators: delete non-tab segments from right to left.
                let tabs: Vec<usize> = self.blocks[b].text.as_bytes()[range.clone()]
                    .iter()
                    .enumerate()
                    .filter_map(|(rel, &ch)| (ch == b'\t').then_some(range.start + rel))
                    .collect();
                let mut segs = Vec::with_capacity(tabs.len() + 1);
                let mut cur = range.start;
                for t in tabs {
                    if cur < t {
                        segs.push(cur..t);
                    }
                    cur = t + 1;
                }
                if cur < range.end {
                    segs.push(cur..range.end);
                }
                for seg in segs.into_iter().rev() {
                    self.blocks[b].text.replace_range(seg.clone(), "");
                    self.blocks[b].update_atomic_ranges_for_replace(seg.clone(), 0);
                    self.blocks[b].update_spans_for_replace(seg, 0, InlineMarks::NONE, None);
                }
                self.recompute_block_counts(b);
                self.selection = Selection::collapsed(Position::new(b, range.start));
                return;
            }
            self.blocks[b].text.replace_range(range.clone(), "");
            self.blocks[b].update_atomic_ranges_for_replace(range.clone(), 0);
            self.blocks[b].update_spans_for_replace(range.clone(), 0, InlineMarks::NONE, None);
            self.recompute_block_counts(b);
            self.selection = Selection::collapsed(Position::new(b, range.start));
            return;
        }

        // Preserve right suffix of end block, remove intermediate blocks, merge into start block.
        let end_off = self.blocks[end.block]
            .expand_range_for_atomic_ranges(0..end.offset)
            .end;
        let end_len = self.blocks[end.block].text.len();
        let right_tail_text = self.blocks[end.block].text[end_off..].to_owned();
        let right_tail_spans = self.blocks[end.block].slice_spans(end_off..end_len);
        let right_tail_fns = self.blocks[end.block].slice_footnote_refs(end_off..end_len);
        let right_tail_imgs = self.blocks[end.block].slice_images(end_off..end_len);
        let right_tail_ems = self.blocks[end.block].slice_emojis(end_off..end_len);
        let mut tail_block = Block {
            kind: BlockKind::Paragraph,
            text: right_tail_text,
            spans: right_tail_spans,
            footnote_refs: right_tail_fns,
            images: right_tail_imgs,
            emojis: right_tail_ems,
            hard_break: false,
            word_count: 0,
            char_count: 0,
        };

        for b in ((start.block + 1)..=end.block).rev() {
            self.remove_block(b);
        }

        let sb = start.block;
        let old_len = self.blocks[sb].text.len();
        let start_off = self.blocks[sb]
            .expand_range_for_atomic_ranges(start.offset..old_len)
            .start;
        if matches!(self.blocks[sb].kind, BlockKind::TableRow { .. }) {
            // Demote start block to Paragraph when a multi-block selection exits a TableRow.
            self.blocks[sb].kind = BlockKind::Paragraph;
            self.blocks[sb].text = self.blocks[sb].text.replace('\t', " ");
        }
        if tail_block.text.contains('\t') {
            tail_block.text = tail_block.text.replace('\t', " ");
        }
        self.blocks[sb].text.truncate(start_off);
        self.blocks[sb].update_atomic_ranges_for_replace(start_off..old_len, 0);
        self.blocks[sb].update_spans_for_replace(start_off..old_len, 0, InlineMarks::NONE, None);
        if self.blocks[sb].kind == BlockKind::HorizontalRule {
            self.blocks[sb].kind = BlockKind::Paragraph;
        }
        self.blocks[sb].append_from(&tail_block);
        self.recompute_block_counts(sb);
        self.repair_structural_invariants();
        self.selection = Selection::collapsed(Position::new(sb, start_off));
    }

    fn split_block_at(&mut self, block_idx: usize, offset: usize, next_kind: BlockKind) {
        let len = self.blocks[block_idx].text.len();
        let off = self.blocks[block_idx].snap_out_of_atomic_range(clamp_to_grapheme_boundary(
            &self.blocks[block_idx].text,
            offset,
        ));
        let right_text = self.blocks[block_idx].text[off..].to_owned();
        let right_spans = self.blocks[block_idx].slice_spans(off..len);
        let right_fns = self.blocks[block_idx].slice_footnote_refs(off..len);
        let right_imgs = self.blocks[block_idx].slice_images(off..len);
        let right_ems = self.blocks[block_idx].slice_emojis(off..len);

        self.blocks[block_idx].text.truncate(off);
        self.blocks[block_idx].update_atomic_ranges_for_replace(off..len, 0);
        self.blocks[block_idx].update_spans_for_replace(off..len, 0, InlineMarks::NONE, None);
        self.recompute_block_counts(block_idx);

        let mut next_block = Block {
            kind: next_kind,
            text: right_text,
            spans: right_spans,
            footnote_refs: right_fns,
            images: right_imgs,
            emojis: right_ems,
            hard_break: false,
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
        // Enforce total undo heap budget while always retaining at least the newest entry.
        let mut total_bytes: usize = self
            .undo_stack
            .iter()
            .map(|e| Self::estimate_blocks_bytes(&e.blocks))
            .sum();
        while self.undo_stack.len() > 1 && total_bytes > MAX_UNDO_BYTES {
            let removed = self.undo_stack.remove(0);
            total_bytes = total_bytes.saturating_sub(Self::estimate_blocks_bytes(&removed.blocks));
        }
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
            .snap_out_of_atomic_range(clamp_to_grapheme_boundary(&self.blocks[b].text, pos.offset));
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
