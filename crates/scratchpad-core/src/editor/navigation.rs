use super::{LineAffinity, MatchSpan, Position, Selection, SlotDocument, VisualLayout};
use crate::markdown::{serialize_inline_with_atoms, to_markdown};
use crate::model::{
    Block, clamp_to_grapheme_boundary, next_grapheme_boundary, next_word_boundary,
    prev_grapheme_boundary, prev_word_boundary, word_range_at,
};

impl SlotDocument {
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
        let blk = &self.blocks[clamped.block];
        if matches!(blk.kind, crate::model::BlockKind::TableRow { .. }) {
            let cell = blk.table_cell_range_at(clamped.offset);
            let (lo, hi) = word_range_at(&blk.text[cell.clone()], clamped.offset - cell.start);
            return (
                Position::new(clamped.block, cell.start + lo),
                Position::new(clamped.block, cell.start + hi),
            );
        }
        let (lo, hi) = word_range_at(&blk.text, clamped.offset);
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
            if let Some(r) = self.blocks[pos.block].atomic_range_containing_strict(off) {
                off = r.start;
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
            if let Some(r) = self.blocks[pos.block].atomic_range_containing_strict(off) {
                off = r.end;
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
            if let Some(r) = self.blocks[pos.block].atomic_range_containing_strict(off) {
                off = r.start;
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
            if let Some(r) = self.blocks[pos.block].atomic_range_containing_strict(off) {
                off = r.end;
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
        let pos = self.selection.head;
        let b = pos.block;
        if matches!(
            self.blocks[b].kind,
            crate::model::BlockKind::TableRow { .. }
        ) {
            let cell = self.blocks[b].table_cell_range_at(pos.offset);
            let target = if pos.offset > cell.start {
                cell.start
            } else {
                0
            };
            self.set_cursor(Position::new(b, target), extend);
            return;
        }
        self.set_cursor(Position::new(b, 0), extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let pos = self.selection.head;
        let b = pos.block;
        if matches!(
            self.blocks[b].kind,
            crate::model::BlockKind::TableRow { .. }
        ) {
            let cell = self.blocks[b].table_cell_range_at(pos.offset);
            let target = if pos.offset < cell.end {
                cell.end
            } else {
                self.blocks[b].text.len()
            };
            self.set_cursor(Position::new(b, target), extend);
            return;
        }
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
        let pos = self.selection.head;
        if matches!(
            self.blocks[pos.block].kind,
            crate::model::BlockKind::TableRow { .. }
        ) {
            self.move_line_start(extend);
            return;
        }
        let next = layout.visual_line_start(self.visual_caret());
        self.set_cursor_with_affinity(next.position, extend, next.affinity);
    }

    pub fn move_line_end_visual(&mut self, extend: bool, layout: &dyn VisualLayout) {
        let pos = self.selection.head;
        if matches!(
            self.blocks[pos.block].kind,
            crate::model::BlockKind::TableRow { .. }
        ) {
            self.move_line_end(extend);
            return;
        }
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
            let slice_imgs = b.slice_images(start.offset..end.offset);
            let slice_ems = b.slice_emojis(start.offset..end.offset);
            if slice_spans.is_empty()
                && slice_fns.is_empty()
                && slice_imgs.is_empty()
                && slice_ems.is_empty()
            {
                return Some(slice_text.to_owned());
            }
            let mut out = String::new();
            serialize_inline_with_atoms(
                slice_text,
                &slice_spans,
                &slice_fns,
                &slice_imgs,
                &slice_ems,
                &mut out,
            );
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
            blk.images = block.slice_images(seg_s..seg_e);
            blk.emojis = block.slice_emojis(seg_s..seg_e);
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
            // Byte-offset fast path is only sound when both strings are pure ASCII.
            if block.text.is_ascii() && q_lower.is_ascii() {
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
        matches.retain(|m| {
            let text = &self.blocks[m.block].text;
            clamp_to_grapheme_boundary(text, m.range.start) == m.range.start
                && clamp_to_grapheme_boundary(text, m.range.end) == m.range.end
                && m.range.start < m.range.end
        });
        matches
    }

    pub(super) fn extract_plain_range(&self, start: Position, end: Position) -> String {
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
}
