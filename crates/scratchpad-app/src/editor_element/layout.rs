use super::CARET_WIDTH;
use gpui_kit::{Bounds, Pixels, Point, WrappedLineLayout, point, px, size};
use scratchpad_core::{EditorHitRegion, LineAffinity, Position, VisualCaret, VisualLayout};
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub struct VisualRow {
    pub byte_start: usize,
    pub byte_end: usize,
    pub start_x: Pixels,
    pub end_x: Pixels,
}

impl VisualRow {
    pub fn width(self) -> Pixels {
        (self.end_x - self.start_x).max(px(0.0))
    }
}

pub(super) fn build_visual_rows(layout: &WrappedLineLayout) -> Vec<VisualRow> {
    let unwrapped = &layout.unwrapped_layout;
    let total_len = unwrapped.len;
    let mut rows = Vec::with_capacity(layout.wrap_boundaries.len() + 1);
    let mut start_idx = 0usize;
    let mut start_x = px(0.0);

    for wb in &layout.wrap_boundaries {
        let Some(run) = unwrapped.runs.get(wb.run_ix) else {
            continue;
        };
        let Some(glyph) = run.glyphs.get(wb.glyph_ix) else {
            continue;
        };
        let end_idx = glyph.index.min(total_len);
        let end_x = glyph.position.x.max(start_x);
        rows.push(VisualRow {
            byte_start: start_idx,
            byte_end: end_idx,
            start_x,
            end_x,
        });
        start_idx = end_idx;
        start_x = end_x;
    }

    rows.push(VisualRow {
        byte_start: start_idx,
        byte_end: total_len,
        start_x,
        end_x: unwrapped.width.max(start_x),
    });
    rows
}

#[derive(Clone)]
pub struct LaidOutBlock {
    pub block_index: usize,
    pub card_bounds: Bounds<Pixels>,
    pub text_origin: Point<Pixels>,
    pub wrap_width: Pixels,
    pub line_height: Pixels,
    pub layout: Arc<WrappedLineLayout>,
    pub rows: Vec<VisualRow>,
    pub is_placeholder: bool,
    pub is_code: bool,
    pub is_hr: bool,
    pub checkbox_hit_rect: Option<Bounds<Pixels>>,
}

impl LaidOutBlock {
    fn effective_len(&self) -> usize {
        if self.is_placeholder {
            0
        } else {
            self.layout.len()
        }
    }

    pub(super) fn row_index_for_offset(&self, offset: usize, affinity: LineAffinity) -> usize {
        if self.rows.len() <= 1 {
            return 0;
        }
        let off = offset.min(self.effective_len());
        for (ix, row) in self.rows.iter().enumerate() {
            if off < row.byte_end {
                return ix;
            }
            if off == row.byte_end {
                let is_last = ix + 1 >= self.rows.len();
                if is_last || affinity == LineAffinity::Upstream {
                    return ix;
                }
                return ix + 1;
            }
        }
        self.rows.len() - 1
    }

    pub(super) fn local_x_for_offset(&self, row_ix: usize, offset: usize) -> Pixels {
        let Some(row) = self.rows.get(row_ix) else {
            return px(0.0);
        };
        let off = offset.clamp(row.byte_start, row.byte_end);
        let raw_x = self.layout.unwrapped_layout.x_for_index(off);
        (raw_x - row.start_x).clamp(px(0.0), self.wrap_width)
    }

    pub(super) fn caret_rect_for(&self, offset: usize, affinity: LineAffinity) -> Bounds<Pixels> {
        let off = if self.is_placeholder {
            0
        } else {
            offset.min(self.layout.len())
        };
        let row_ix = self.row_index_for_offset(off, affinity);
        let local_x = self.local_x_for_offset(row_ix, off);
        let max_caret_x =
            (self.text_origin.x + self.wrap_width - px(CARET_WIDTH)).max(self.text_origin.x);
        let x = (self.text_origin.x + local_x).clamp(self.text_origin.x, max_caret_x);
        let y = self.text_origin.y + self.line_height * row_ix as f32;
        Bounds::new(
            point(x, y + px(1.0)),
            size(px(CARET_WIDTH), (self.line_height - px(2.0)).max(px(1.0))),
        )
    }

    pub(super) fn span_rects(&self, start_off: usize, end_off: usize) -> Vec<Bounds<Pixels>> {
        if self.is_placeholder || start_off >= end_off {
            return Vec::new();
        }
        let block_len = self.effective_len();
        let s_off = start_off.min(block_len);
        let e_off = end_off.min(block_len);
        if s_off >= e_off {
            return Vec::new();
        }
        let right_limit = self.text_origin.x + self.wrap_width;
        let mut rects = Vec::new();
        for (row_ix, row) in self.rows.iter().enumerate() {
            if e_off <= row.byte_start {
                break;
            }
            if s_off >= row.byte_end {
                continue;
            }
            let lo = s_off.max(row.byte_start);
            let hi = e_off.min(row.byte_end);
            let x1 = (self.text_origin.x + self.local_x_for_offset(row_ix, lo))
                .clamp(self.text_origin.x, right_limit);
            let x2 = (self.text_origin.x + self.local_x_for_offset(row_ix, hi))
                .clamp(self.text_origin.x, right_limit);
            if x2 > x1 {
                let y = self.text_origin.y + self.line_height * row_ix as f32;
                rects.push(Bounds::new(point(x1, y), size(x2 - x1, self.line_height)));
            }
        }
        rects
    }

    pub(super) fn closest_offset_on_row(
        &self,
        row_ix: usize,
        rel_x: Pixels,
    ) -> (usize, LineAffinity) {
        if self.is_placeholder || self.rows.is_empty() {
            return (0, LineAffinity::Downstream);
        }
        let clamped_row = row_ix.min(self.rows.len() - 1);
        let row = self.rows[clamped_row];
        let clamped_rel_x = rel_x.max(px(0.0));
        let row_w = row.width();
        if clamped_rel_x >= row_w {
            let affinity = if clamped_row + 1 < self.rows.len() {
                LineAffinity::Upstream
            } else {
                LineAffinity::Downstream
            };
            return (row.byte_end, affinity);
        }
        let target_x = row.start_x + clamped_rel_x;
        let idx = self
            .layout
            .unwrapped_layout
            .closest_index_for_x(target_x)
            .clamp(row.byte_start, row.byte_end);
        let affinity = if idx == row.byte_end && clamped_row + 1 < self.rows.len() {
            LineAffinity::Upstream
        } else {
            LineAffinity::Downstream
        };
        (idx, affinity)
    }
}

#[derive(Default, Clone)]
pub struct EditorLayoutSnapshot {
    pub canvas_bounds: Bounds<Pixels>,
    pub total_content_height: f32,
    pub blocks: Vec<LaidOutBlock>,
    pub scrollbar_rect: Option<Bounds<Pixels>>,
}

impl EditorLayoutSnapshot {
    pub fn max_scroll(&self) -> f32 {
        let viewport_h = f32::from(self.canvas_bounds.size.height).max(1.0);
        (self.total_content_height - viewport_h).max(0.0)
    }

    pub fn hit_test_checkbox(&self, pt: Point<Pixels>) -> Option<usize> {
        if !self.canvas_bounds.contains(&pt) {
            return None;
        }
        for b in &self.blocks {
            if let Some(rect) = b.checkbox_hit_rect
                && rect.contains(&pt)
            {
                return Some(b.block_index);
            }
        }
        None
    }

    fn resolve_target_block(&self, pt_y: Pixels) -> Option<(&LaidOutBlock, i8)> {
        let first = self.blocks.first()?;
        if pt_y < first.card_bounds.top() {
            return Some((first, -1));
        }
        let last = self.blocks.last()?;
        if pt_y > last.card_bounds.bottom() {
            return Some((last, 1));
        }
        for (i, b) in self.blocks.iter().enumerate() {
            if pt_y >= b.card_bounds.top() && pt_y <= b.card_bounds.bottom() {
                return Some((b, 0));
            }
            if let Some(next) = self.blocks.get(i + 1)
                && pt_y > b.card_bounds.bottom()
                && pt_y < next.card_bounds.top()
            {
                let mid = (b.card_bounds.bottom() + next.card_bounds.top()) * 0.5;
                if pt_y < mid {
                    return Some((b, 2));
                } else {
                    return Some((next, -2));
                }
            }
        }
        Some((last, 1))
    }

    pub fn hit_test_position_with_affinity(&self, pt: Point<Pixels>) -> (Position, LineAffinity) {
        let Some((target, edge)) = self.resolve_target_block(pt.y) else {
            return (Position::new(0, 0), LineAffinity::Downstream);
        };
        if edge == -1 || edge == -2 {
            return (
                Position::new(target.block_index, 0),
                LineAffinity::Downstream,
            );
        }
        if edge == 1 || edge == 2 {
            return (
                Position::new(target.block_index, target.effective_len()),
                LineAffinity::Downstream,
            );
        }
        let lh = f32::from(target.line_height).max(1.0);
        let rel_y = f32::from(pt.y - target.text_origin.y).max(0.0);
        let row_ix = (rel_y / lh).floor() as usize;
        let rel_x = pt.x - target.text_origin.x;
        let (idx, affinity) = target.closest_offset_on_row(row_ix, rel_x);
        (Position::new(target.block_index, idx), affinity)
    }

    pub fn hit_test_position(&self, pt: Point<Pixels>) -> Position {
        self.hit_test_position_with_affinity(pt).0
    }

    /// Modifier-independent link URL query for hover preview in the micro-footer.
    pub fn link_at_point<'a>(
        &self,
        pt: Point<Pixels>,
        get_link: impl Fn(Position) -> Option<&'a str>,
    ) -> Option<&'a str> {
        if !self.canvas_bounds.contains(&pt) {
            return None;
        }
        if let Some(sb) = self.scrollbar_rect
            && sb.contains(&pt)
        {
            return None;
        }
        if self.hit_test_checkbox(pt).is_some() {
            return None;
        }
        let (target, edge) = self.resolve_target_block(pt.y)?;
        if edge != 0 || target.is_hr || target.is_code || target.is_placeholder {
            return None;
        }
        let lh = f32::from(target.line_height).max(1.0);
        let rel_y = f32::from(pt.y - target.text_origin.y);
        if rel_y < 0.0 {
            return None;
        }
        let row_ix = (rel_y / lh).floor() as usize;
        let row = target.rows.get(row_ix)?;
        let rel_x = pt.x - target.text_origin.x;
        if rel_x < px(0.0) || rel_x > row.width() {
            return None;
        }
        let (idx, _) = target.closest_offset_on_row(row_ix, rel_x);
        get_link(Position::new(target.block_index, idx))
    }

    /// Single source of truth classifying a point into its hit region and text position.
    pub fn classify_point(
        &self,
        pt: Point<Pixels>,
        ctrl_held: bool,
        has_footnote_at: impl Fn(Position) -> bool,
        has_link_at: impl Fn(Position) -> bool,
    ) -> (EditorHitRegion, Position, LineAffinity) {
        let (pos, affinity) = self.hit_test_position_with_affinity(pt);
        if !self.canvas_bounds.contains(&pt) {
            return (EditorHitRegion::Outside, pos, affinity);
        }
        if let Some(sb) = self.scrollbar_rect
            && sb.contains(&pt)
        {
            return (EditorHitRegion::Scrollbar, pos, affinity);
        }
        if let Some(block) = self.hit_test_checkbox(pt) {
            return (
                EditorHitRegion::Checkbox { block },
                Position::new(block, 0),
                LineAffinity::Downstream,
            );
        }
        let Some((target, edge)) = self.resolve_target_block(pt.y) else {
            return (EditorHitRegion::EmptyCanvas, pos, affinity);
        };
        if edge != 0 {
            let region = if edge == 1 || edge == -1 {
                EditorHitRegion::EmptyCanvas
            } else {
                EditorHitRegion::GutterOrMargin
            };
            return (region, pos, affinity);
        }
        if target.is_hr {
            return (
                EditorHitRegion::HorizontalRule {
                    block: target.block_index,
                },
                pos,
                affinity,
            );
        }
        let lh = f32::from(target.line_height).max(1.0);
        let rel_y = f32::from(pt.y - target.text_origin.y);
        let row_ix = (rel_y.max(0.0) / lh).floor() as usize;
        let row_opt = target.rows.get(row_ix);
        let in_row_glyphs = !target.is_placeholder
            && rel_y >= 0.0
            && row_opt.is_some_and(|r| {
                let rel_x = pt.x - target.text_origin.x;
                rel_x >= px(0.0) && rel_x <= r.width()
            });
        if in_row_glyphs {
            if ctrl_held && has_footnote_at(pos) {
                return (
                    EditorHitRegion::FootnoteRef {
                        block: target.block_index,
                    },
                    pos,
                    affinity,
                );
            }
            if ctrl_held && has_link_at(pos) {
                return (
                    EditorHitRegion::Link {
                        block: target.block_index,
                    },
                    pos,
                    affinity,
                );
            }
            let region = if target.is_code {
                EditorHitRegion::CodeText
            } else {
                EditorHitRegion::Text
            };
            (region, pos, affinity)
        } else {
            (EditorHitRegion::GutterOrMargin, pos, affinity)
        }
    }

    pub fn caret_bounds(&self, pos: Position, affinity: LineAffinity) -> Option<Bounds<Pixels>> {
        let b = self.blocks.get(pos.block)?;
        Some(b.caret_rect_for(pos.offset, affinity))
    }

    /// Computes clamped visual selection rectangles shared between painting and IME bounds queries.
    pub fn selection_rects(&self, start: Position, end: Position) -> Vec<Bounds<Pixels>> {
        let (sel_start, sel_end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        if sel_start == sel_end {
            return Vec::new();
        }
        let mut rects = Vec::new();
        for b in &self.blocks {
            if b.block_index < sel_start.block || b.block_index > sel_end.block {
                continue;
            }
            let block_len = b.effective_len();
            let s_off = if b.block_index == sel_start.block {
                sel_start.offset.min(block_len)
            } else {
                0
            };
            let e_off = if b.block_index == sel_end.block {
                sel_end.offset.min(block_len)
            } else {
                block_len
            };
            let right_limit = b.text_origin.x + b.wrap_width;
            let row_count = b.rows.len();

            for (row_ix, row) in b.rows.iter().enumerate() {
                let is_last_row = row_ix + 1 >= row_count;
                let extends_past_row = e_off > row.byte_end;
                let extends_past_block = b.block_index < sel_end.block && is_last_row;

                if e_off < row.byte_start || s_off > row.byte_end {
                    continue;
                }
                if s_off == row.byte_end && !extends_past_block {
                    continue;
                }
                if e_off == row.byte_start && s_off < e_off {
                    continue;
                }

                let lo = s_off.max(row.byte_start);
                let hi = e_off.min(row.byte_end);
                let x1 = (b.text_origin.x + b.local_x_for_offset(row_ix, lo))
                    .clamp(b.text_origin.x, right_limit);
                let mut x2 = (b.text_origin.x + b.local_x_for_offset(row_ix, hi))
                    .clamp(b.text_origin.x, right_limit);
                if extends_past_row || extends_past_block {
                    x2 = (x2 + px(6.0)).min(right_limit);
                }
                if x2 > x1 {
                    let y = b.text_origin.y + b.line_height * row_ix as f32;
                    rects.push(Bounds::new(point(x1, y), size(x2 - x1, b.line_height)));
                }
            }
        }
        rects
    }
}

impl VisualLayout for EditorLayoutSnapshot {
    fn visual_line_up(
        &self,
        caret: VisualCaret,
        target_x: Option<f32>,
    ) -> Option<(VisualCaret, f32)> {
        let block = self.blocks.get(caret.position.block)?;
        let row_ix = block.row_index_for_offset(caret.position.offset, caret.affinity);
        let cur_canvas_x = f32::from(
            block.text_origin.x + block.local_x_for_offset(row_ix, caret.position.offset),
        );
        let desired_canvas_x = target_x.unwrap_or(cur_canvas_x);

        let (dst_block, dst_row_ix) = if row_ix > 0 {
            (block, row_ix - 1)
        } else if caret.position.block > 0 {
            let prev = self.blocks.get(caret.position.block - 1)?;
            (prev, prev.rows.len().saturating_sub(1))
        } else {
            return None;
        };
        let rel_x = px(desired_canvas_x) - dst_block.text_origin.x;
        let (off, affinity) = dst_block.closest_offset_on_row(dst_row_ix, rel_x);
        Some((
            VisualCaret {
                position: Position::new(dst_block.block_index, off),
                affinity,
            },
            cur_canvas_x,
        ))
    }

    fn visual_line_down(
        &self,
        caret: VisualCaret,
        target_x: Option<f32>,
    ) -> Option<(VisualCaret, f32)> {
        let block = self.blocks.get(caret.position.block)?;
        let row_ix = block.row_index_for_offset(caret.position.offset, caret.affinity);
        let cur_canvas_x = f32::from(
            block.text_origin.x + block.local_x_for_offset(row_ix, caret.position.offset),
        );
        let desired_canvas_x = target_x.unwrap_or(cur_canvas_x);

        let (dst_block, dst_row_ix) = if row_ix + 1 < block.rows.len() {
            (block, row_ix + 1)
        } else if caret.position.block + 1 < self.blocks.len() {
            let next = self.blocks.get(caret.position.block + 1)?;
            (next, 0)
        } else {
            return None;
        };
        let rel_x = px(desired_canvas_x) - dst_block.text_origin.x;
        let (off, affinity) = dst_block.closest_offset_on_row(dst_row_ix, rel_x);
        Some((
            VisualCaret {
                position: Position::new(dst_block.block_index, off),
                affinity,
            },
            cur_canvas_x,
        ))
    }

    fn visual_line_start(&self, caret: VisualCaret) -> VisualCaret {
        let Some(block) = self.blocks.get(caret.position.block) else {
            return caret;
        };
        let row_ix = block.row_index_for_offset(caret.position.offset, caret.affinity);
        let start_off = block.rows.get(row_ix).map_or(0, |r| r.byte_start);
        VisualCaret {
            position: Position::new(block.block_index, start_off),
            affinity: LineAffinity::Downstream,
        }
    }

    fn visual_line_end(&self, caret: VisualCaret) -> VisualCaret {
        let Some(block) = self.blocks.get(caret.position.block) else {
            return caret;
        };
        let row_ix = block.row_index_for_offset(caret.position.offset, caret.affinity);
        let is_last = row_ix + 1 >= block.rows.len();
        let end_off = block
            .rows
            .get(row_ix)
            .map_or(block.effective_len(), |r| r.byte_end);
        VisualCaret {
            position: Position::new(block.block_index, end_off),
            affinity: if is_last {
                LineAffinity::Downstream
            } else {
                LineAffinity::Upstream
            },
        }
    }
}
