use super::{EditOutcome, Position, Selection, SlotDocument};
use crate::model::{clamp_to_grapheme_boundary, utf8_to_utf16, utf16_to_utf8};
use std::ops::Range;

impl SlotDocument {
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
        let start = self.clamp_position(self.global_utf16_to_pos(range.start));
        let end = self.clamp_position(self.global_utf16_to_pos(range.end));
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
        let start = self.clamp_position(self.global_utf16_to_pos(range.start));
        let end = self.clamp_position(self.global_utf16_to_pos(range.end));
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
        let raw_start = self.selection.ordered().0;
        let start_pos = Position::new(
            raw_start.block,
            self.blocks[raw_start.block]
                .expand_range_for_footnote_refs(raw_start.offset..raw_start.offset)
                .start,
        );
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
                    let s = self.clamp_position(Position::new(block_idx, s)).offset;
                    let e = self.clamp_position(Position::new(block_idx, e)).offset;
                    self.selection = Selection {
                        anchor: Position::new(block_idx, s),
                        head: Position::new(block_idx, e),
                    };
                }
            }
        }
        outcome
    }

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

    pub(super) fn selected_raw_bytes(&self) -> usize {
        if self.selection.is_collapsed() {
            return 0;
        }
        let (start, end) = self.selection.ordered();
        self.byte_len_between(start, end)
    }
}
