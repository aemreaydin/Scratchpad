use crate::syntax::{HighlightToken, LexState, SyntaxLang, TokenSpan};
use crate::theme::{Theme, as_hsla};
use crate::view::ScratchpadView;
use gpui_kit::{
    App, Bounds, ContentMask, Corners, CursorStyle, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, Font, FontStyle, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, LayoutId, LineCap, LineJoin, Modifiers, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Path, PathBuilder, PathStyle, Pixels, Point, ShapedLine, SharedString,
    StrikethroughStyle, StrokeOptions, Style, TextAlign, TextRun, UnderlineStyle, Window,
    WrappedLine, WrappedLineLayout, fill, point, px, quad, relative, size,
};
use scratchpad_core::{
    Block, BlockKind, EditorCursor, EditorHitRegion, InlineMarks, LineAffinity, MatchSpan,
    Position, VisualCaret, VisualLayout,
};

pub const fn to_gpui_cursor(cursor: EditorCursor) -> CursorStyle {
    match cursor {
        EditorCursor::Arrow => CursorStyle::Arrow,
        EditorCursor::IBeam => CursorStyle::IBeam,
        EditorCursor::PointingHand => CursorStyle::PointingHand,
        EditorCursor::Move => CursorStyle::ClosedHand,
    }
}

pub const fn link_modifier_held(mods: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        mods.platform
    } else {
        mods.control
    }
}
use scratchpad_storage::AppSettings;
use std::ops::Range;
use std::sync::Arc;

const MIN_WRAP_WIDTH: f32 = 48.0;
const CARET_WIDTH: f32 = 2.0;

#[derive(Debug, Clone)]
pub struct EditorTypography {
    pub font_family: SharedString,
    pub font_size: f32,
    pub font_weight: u16,
    pub content_max_width: f32,
}

impl From<&AppSettings> for EditorTypography {
    fn from(s: &AppSettings) -> Self {
        let clean = s.clone().sanitized();
        Self {
            font_family: SharedString::from(clean.font_family),
            font_size: clean.font_size,
            font_weight: clean.font_weight,
            content_max_width: clean.content_max_width,
        }
    }
}

impl EditorTypography {
    pub fn body_line_height(&self) -> f32 {
        (self.font_size * 1.57).round().max(self.font_size + 4.0)
    }

    fn base_weight(&self) -> FontWeight {
        FontWeight(self.font_weight as f32)
    }

    fn heading_weight(&self) -> FontWeight {
        FontWeight((self.font_weight.saturating_add(200)).min(800) as f32)
    }
}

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

fn build_visual_rows(layout: &WrappedLineLayout) -> Vec<VisualRow> {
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

    fn row_index_for_offset(&self, offset: usize, affinity: LineAffinity) -> usize {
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

    fn local_x_for_offset(&self, row_ix: usize, offset: usize) -> Pixels {
        let Some(row) = self.rows.get(row_ix) else {
            return px(0.0);
        };
        let off = offset.clamp(row.byte_start, row.byte_end);
        let raw_x = self.layout.unwrapped_layout.x_for_index(off);
        (raw_x - row.start_x).clamp(px(0.0), self.wrap_width)
    }

    fn caret_rect_for(&self, offset: usize, affinity: LineAffinity) -> Bounds<Pixels> {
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

    fn span_rects(&self, start_off: usize, end_off: usize) -> Vec<Bounds<Pixels>> {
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

    fn closest_offset_on_row(&self, row_ix: usize, rel_x: Pixels) -> (usize, LineAffinity) {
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
    ) -> Option<String> {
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
        get_link(Position::new(target.block_index, idx)).map(str::to_owned)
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

pub struct WysiwygEditorElement {
    pub view: Entity<ScratchpadView>,
    pub theme: Theme,
    pub typography: EditorTypography,
}

struct PaintedBlockLine {
    block_index: usize,
    origin: Point<Pixels>,
    line_height: Pixels,
    wrap_width: Pixels,
    block_bounds: Bounds<Pixels>,
    wrapped: WrappedLine,
}

pub struct EditorPrepaint {
    layout: EditorLayoutSnapshot,
    quads: Vec<PaintQuad>,
    paths: Vec<(Path, Hsla)>,
    markers: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    painted_lines: Vec<PaintedBlockLine>,
    scrollbar: Option<PaintQuad>,
    canvas_hitbox: Hitbox,
    region_hitboxes: Vec<(EditorHitRegion, Hitbox)>,
}

impl Element for WysiwygEditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let doc = view.workspace.active();
        let selection = doc.selection();
        let caret_affinity = doc.caret_affinity();
        let (sel_start, sel_end) = selection.ordered();
        let marked = doc.marked_range();
        let find_matches = view.find_matches.clone();
        let active_find_idx = view.active_find_index;
        let show_caret = view.focus_handle.is_focused(window) && !view.has_open_popover();
        let scroll_y = view.scroll_y;
        let theme = self.theme.clone();
        let typo = &self.typography;

        let avail_w = f32::from(bounds.size.width).max(1.0);
        let (content_left, content_width) =
            if typo.content_max_width > 0.0 && avail_w > typo.content_max_width {
                let inset = ((avail_w - typo.content_max_width) * 0.5).floor();
                (bounds.left() + px(inset), px(typo.content_max_width))
            } else {
                (bounds.left(), px(avail_w))
            };

        let mut code_bg_quads: Vec<PaintQuad> = Vec::new();
        let mut quads: Vec<PaintQuad> = Vec::new();
        let mut paths: Vec<(Path, Hsla)> = Vec::new();
        let mut markers: Vec<(Point<Pixels>, ShapedLine, Pixels)> = Vec::new();
        let mut painted_lines: Vec<PaintedBlockLine> = Vec::with_capacity(doc.blocks().len());
        let mut laid_out: Vec<LaidOutBlock> = Vec::with_capacity(doc.blocks().len());

        #[cfg(target_os = "macos")]
        const MONO_FONT_FAMILY: &str = "Menlo";
        #[cfg(not(target_os = "macos"))]
        const MONO_FONT_FAMILY: &str = "Cascadia Mono";

        let base_font = Font {
            family: typo.font_family.clone(),
            weight: typo.base_weight(),
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mono_font = Font {
            family: SharedString::from(MONO_FONT_FAMILY),
            weight: typo.base_weight(),
            style: FontStyle::Normal,
            ..Default::default()
        };

        let mut cursor_y = bounds.top() - px(scroll_y);
        let content_start_y = cursor_y;

        let blocks = doc.blocks();
        let mut highlight_cache = view.highlight_cache.lock();
        highlight_cache.truncate(blocks.len());
        let mut prev_code_lang: Option<(Option<&str>, SyntaxLang)> = None;
        let mut lex_state = LexState::Normal;

        for (idx, block) in blocks.iter().enumerate() {
            let (
                font_size,
                line_h,
                mut top_margin,
                mut bottom_margin,
                mut base_weight,
                mut left_gutter,
            ) = block_metrics(&block.kind, typo);
            if is_definition_term(blocks, idx) {
                base_weight = FontWeight((base_weight.0 + 150.0).clamp(550.0, 700.0));
                bottom_margin = 1.0;
            }
            let code_lang = match &block.kind {
                BlockKind::CodeBlock { language } => Some(language),
                _ => None,
            };
            let syntax_tokens: Option<Arc<[TokenSpan]>> = if let Some(lang_opt) = code_lang {
                let lang_ref = lang_opt.as_deref();
                let lang = match prev_code_lang {
                    Some((prev_ref, cached_lang)) if prev_ref == lang_ref => cached_lang,
                    _ => {
                        lex_state = LexState::Normal;
                        let parsed = SyntaxLang::from_tag(lang_ref);
                        prev_code_lang = Some((lang_ref, parsed));
                        parsed
                    }
                };
                let (toks, next_state) =
                    highlight_cache.get_or_compute(idx, lang, &block.text, lex_state);
                lex_state = next_state;
                Some(toks)
            } else {
                prev_code_lang = None;
                lex_state = LexState::Normal;
                None
            };
            let is_code_first = code_lang.is_some_and(|lang| {
                idx == 0
                    || !matches!(&blocks[idx - 1].kind, BlockKind::CodeBlock { language: prev } if prev == lang)
            });
            let is_code_last = code_lang.is_some_and(|lang| {
                idx + 1 >= blocks.len()
                    || !matches!(&blocks[idx + 1].kind, BlockKind::CodeBlock { language: next } if next == lang)
            });
            if code_lang.is_some() {
                if !is_code_first {
                    top_margin = 0.0;
                }
                if !is_code_last {
                    bottom_margin = 0.0;
                }
            }
            let is_quote = block.kind == BlockKind::Blockquote;
            let is_quote_first =
                is_quote && (idx == 0 || blocks[idx - 1].kind != BlockKind::Blockquote);
            let is_quote_last = is_quote
                && (idx + 1 >= blocks.len() || blocks[idx + 1].kind != BlockKind::Blockquote);
            if idx > 0 {
                cursor_y +=
                    px(top_margin + block_transition_gap(&blocks[idx - 1].kind, &block.kind));
            }

            let block_top = cursor_y;
            let mut checkbox_hit_rect = None;

            match &block.kind {
                BlockKind::HorizontalRule => {
                    let rule_y = block_top + px((line_h * 0.5).floor());
                    quads.push(fill(
                        Bounds::new(point(content_left, rule_y), size(content_width, px(1.0))),
                        theme.hr_color,
                    ));
                }
                BlockKind::BulletList { indent } => {
                    let indent = *indent;
                    let dot_sz = 5.0;
                    let dot_x = content_left + px(indent as f32 * 20.0 + 6.0);
                    let dot_y = block_top + px(((line_h - dot_sz) * 0.5).floor());
                    quads.push(quad(
                        Bounds::new(point(dot_x, dot_y), size(px(dot_sz), px(dot_sz))),
                        Corners::all(px(dot_sz * 0.5)),
                        theme.text_muted,
                        gpui_kit::Edges::default(),
                        gpui_kit::transparent_black(),
                        gpui_kit::BorderStyle::Solid,
                    ));
                }
                BlockKind::NumberedList { indent } => {
                    let indent = *indent;
                    let num_label = format!("{}.", doc.numbered_index_for(idx));
                    let run = TextRun {
                        len: num_label.len(),
                        font: base_font.clone(),
                        color: as_hsla(theme.text_muted),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_num = window.text_system().shape_line(
                        SharedString::from(num_label),
                        px(typo.font_size),
                        &[run],
                        None,
                    );
                    let min_gutter = f32::from(shaped_num.width) + indent as f32 * 20.0 + 8.0;
                    if min_gutter > left_gutter {
                        left_gutter = min_gutter.ceil();
                    }
                    let mx = content_left + px(indent as f32 * 20.0 + 2.0);
                    markers.push((point(mx, block_top), shaped_num, px(line_h)));
                }
                BlockKind::FootnoteDef { id } => {
                    let label = format!("[{id}]");
                    let marker_sz = (typo.font_size * 0.85).round().max(10.0);
                    let run = TextRun {
                        len: label.len(),
                        font: base_font.clone(),
                        color: as_hsla(theme.text_muted),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_label = window.text_system().shape_line(
                        SharedString::from(label),
                        px(marker_sz),
                        &[run],
                        None,
                    );
                    let min_gutter = f32::from(shaped_label.width) + 8.0;
                    if min_gutter > left_gutter {
                        left_gutter = min_gutter.ceil();
                    }
                    let mx = content_left + px(2.0);
                    markers.push((point(mx, block_top), shaped_label, px(line_h)));
                }
                BlockKind::Checklist { indent, checked } => {
                    let (indent, checked) = (*indent, *checked);
                    let box_size = typo.font_size.clamp(13.0, 20.0).round();
                    let box_x = content_left + px(indent as f32 * 20.0 + 2.0);
                    let box_y = block_top + px(((line_h - box_size) * 0.5).floor());
                    checkbox_hit_rect = Some(Bounds::new(
                        point(box_x - px(4.0), box_y - px(4.0)),
                        size(px(box_size + 8.0), px(box_size + 8.0)),
                    ));
                    if checked {
                        quads.push(quad(
                            Bounds::new(point(box_x, box_y), size(px(box_size), px(box_size))),
                            Corners::all(px(3.0)),
                            theme.accent,
                            gpui_kit::Edges::default(),
                            gpui_kit::transparent_black(),
                            gpui_kit::BorderStyle::Solid,
                        ));
                        let mut builder =
                            PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                                line_width: (box_size * 0.14).clamp(1.6, 2.4),
                                line_cap: LineCap::Round,
                                line_join: LineJoin::Round,
                                ..Default::default()
                            }));
                        builder.move_to(point(
                            box_x + px(box_size * 0.22),
                            box_y + px(box_size * 0.52),
                        ));
                        builder.line_to(point(
                            box_x + px(box_size * 0.42),
                            box_y + px(box_size * 0.72),
                        ));
                        builder.line_to(point(
                            box_x + px(box_size * 0.78),
                            box_y + px(box_size * 0.30),
                        ));
                        if let Ok(path) = builder.build() {
                            paths.push((path, as_hsla(theme.accent_text)));
                        }
                    } else {
                        quads.push(quad(
                            Bounds::new(point(box_x, box_y), size(px(box_size), px(box_size))),
                            Corners::all(px(3.0)),
                            gpui_kit::transparent_black(),
                            gpui_kit::Edges::all(px(1.2)),
                            theme.dot_filled,
                            gpui_kit::BorderStyle::Solid,
                        ));
                    }
                    let min_gutter = indent as f32 * 20.0 + box_size + 10.0;
                    if min_gutter > left_gutter {
                        left_gutter = min_gutter;
                    }
                }
                _ => {}
            }

            let text_x = content_left + px(left_gutter);
            let effective_wrap_width =
                px((f32::from(content_width) - left_gutter).max(MIN_WRAP_WIDTH));
            let placeholder_text = if doc.is_empty() && idx == 0 {
                Some("Start typing…  (# heading, - [ ] task, **bold**)")
            } else if block.text.is_empty() {
                match block.kind {
                    BlockKind::Heading(1) => Some("Heading 1"),
                    BlockKind::Heading(2) => Some("Heading 2"),
                    BlockKind::Heading(3) => Some("Heading 3"),
                    _ => None,
                }
            } else {
                None
            };
            let is_placeholder = placeholder_text.is_some();
            let (display_text, runs) = if let Some(text) = placeholder_text {
                let placeholder = SharedString::from(text);
                let run = TextRun {
                    len: placeholder.len(),
                    font: Font {
                        weight: base_weight,
                        ..base_font.clone()
                    },
                    color: as_hsla(theme.text_placeholder),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                (placeholder, vec![run])
            } else {
                let marked_for_block = marked
                    .as_ref()
                    .and_then(|(b, r)| (*b == idx).then(|| r.clone()));
                build_block_runs(
                    block,
                    &base_font,
                    &mono_font,
                    base_weight,
                    &theme,
                    marked_for_block.as_ref(),
                    &find_matches,
                    active_find_idx,
                    idx,
                    syntax_tokens.as_deref().unwrap_or(&[]),
                )
            };

            let wrapped_opt = window
                .text_system()
                .shape_text(
                    display_text,
                    px(font_size),
                    &runs,
                    Some(effective_wrap_width),
                    None,
                )
                .ok()
                .and_then(|mut lines| lines.drain(..).next());

            let layout_arc = wrapped_opt
                .as_ref()
                .map(|w| {
                    Arc::new(WrappedLineLayout {
                        unwrapped_layout: w.unwrapped_layout.clone(),
                        wrap_boundaries: w.wrap_boundaries.clone(),
                        wrap_width: w.wrap_width,
                    })
                })
                .unwrap_or_else(|| Arc::new(WrappedLineLayout::default()));
            let rows = build_visual_rows(&layout_arc);
            let row_count = rows.len().max(1);
            let block_h = px(line_h) * row_count as f32;

            if is_quote {
                let bar_top = if is_quote_first {
                    block_top + px(2.0)
                } else {
                    block_top - px(2.0)
                };
                let bar_bottom = if is_quote_last {
                    block_top + block_h - px(2.0)
                } else {
                    block_top + block_h + px(2.0)
                };
                quads.push(fill(
                    Bounds::new(
                        point(content_left + px(2.0), bar_top),
                        size(px(3.0), (bar_bottom - bar_top).max(px(4.0))),
                    ),
                    theme.quote_bar,
                ));
            }
            let mut card_bounds =
                Bounds::new(point(content_left, block_top), size(content_width, block_h));
            if let Some(lang_opt) = code_lang {
                let pad_top = if is_code_first { 6.0 } else { 0.0 };
                let pad_bot = if is_code_last { 6.0 } else { 0.0 };
                let r_top = if is_code_first { 6.0 } else { 0.0 };
                let r_bot = if is_code_last { 6.0 } else { 0.0 };
                card_bounds = Bounds::new(
                    point(content_left, block_top - px(pad_top)),
                    size(content_width, block_h + px(pad_top + pad_bot)),
                );
                code_bg_quads.push(quad(
                    card_bounds,
                    Corners {
                        top_left: px(r_top),
                        top_right: px(r_top),
                        bottom_right: px(r_bot),
                        bottom_left: px(r_bot),
                    },
                    theme.code_bg,
                    gpui_kit::Edges::default(),
                    gpui_kit::transparent_black(),
                    gpui_kit::BorderStyle::Solid,
                ));
                if is_code_first && let Some(lang_label) = lang_opt.as_deref() {
                    let label_run = TextRun {
                        len: lang_label.len(),
                        font: mono_font.clone(),
                        color: as_hsla(theme.text_muted),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(lang_label.to_owned()),
                        px(10.5),
                        &[label_run],
                        None,
                    );
                    let lx = content_left + content_width - shaped.width - px(8.0);
                    markers.push((point(lx, block_top - px(1.0)), shaped, px(14.0)));
                }
            }

            let block_bounds =
                Bounds::new(point(content_left, block_top), size(content_width, block_h));
            let lob = LaidOutBlock {
                block_index: idx,
                card_bounds,
                text_origin: point(text_x, block_top),
                wrap_width: effective_wrap_width,
                line_height: px(line_h),
                layout: layout_arc,
                rows,
                is_placeholder,
                is_code: code_lang.is_some(),
                is_hr: block.kind == BlockKind::HorizontalRule,
                checkbox_hit_rect,
            };

            if show_caret && selection.is_collapsed() && selection.head.block == idx {
                quads.push(fill(
                    lob.caret_rect_for(selection.head.offset, caret_affinity),
                    theme.caret,
                ));
            }

            // Pass 1: paint inline `code_bg` and `highlight_bg` as explicit quads BEFORE
            // selection quads so translucent `selection_bg` composites cleanly above them.
            if code_lang.is_none()
                && !is_placeholder
                && block_bounds.bottom() >= bounds.top()
                && block_bounds.top() <= bounds.bottom()
            {
                for span in &block.spans {
                    let bg_color = if span.marks.contains(InlineMarks::CODE) {
                        theme.code_bg
                    } else if span.marks.contains(InlineMarks::HIGHLIGHT) {
                        theme.highlight_bg
                    } else {
                        continue;
                    };
                    for r in lob.span_rects(span.range.start, span.range.end) {
                        code_bg_quads.push(fill(r, bg_color));
                    }
                }
            }

            if let Some(wrapped) = wrapped_opt {
                painted_lines.push(PaintedBlockLine {
                    block_index: idx,
                    origin: point(text_x, block_top),
                    line_height: px(line_h),
                    wrap_width: effective_wrap_width,
                    block_bounds,
                    wrapped,
                });
            }

            laid_out.push(lob);
            cursor_y += block_h + px(bottom_margin);
        }

        let total_content_height = f32::from(cursor_y - content_start_y);
        drop(highlight_cache);
        let mut snapshot = EditorLayoutSnapshot {
            canvas_bounds: bounds,
            total_content_height,
            blocks: laid_out,
            scrollbar_rect: None,
        };

        if !selection.is_collapsed() {
            let sel_rects = snapshot.selection_rects(sel_start, sel_end);
            for (insert_at, r) in sel_rects.into_iter().enumerate() {
                quads.insert(insert_at, fill(r, theme.selection_bg));
            }
        }
        if !code_bg_quads.is_empty() {
            code_bg_quads.extend(quads);
            quads = code_bg_quads;
        }

        // Slim vertical scrollbar thumb when content exceeds viewport.
        let viewport_h = f32::from(bounds.size.height).max(1.0);
        let max_scroll = snapshot.max_scroll();
        let (scrollbar, scrollbar_rect) = if total_content_height > viewport_h + 2.0 {
            let ratio = (viewport_h / total_content_height).clamp(0.1, 1.0);
            let thumb_h = (viewport_h * ratio).max(24.0);
            let frac = (scroll_y / max_scroll.max(1.0)).clamp(0.0, 1.0);
            let thumb_y = f32::from(bounds.top()) + frac * (viewport_h - thumb_h);
            let thumb_rect = Bounds::new(
                point(bounds.right() - px(4.0), px(thumb_y)),
                size(px(3.0), px(thumb_h)),
            );
            let q = quad(
                thumb_rect,
                Corners::all(px(1.5)),
                theme.dot_empty,
                gpui_kit::Edges::default(),
                gpui_kit::transparent_black(),
                gpui_kit::BorderStyle::Solid,
            );
            let hit_rect = Bounds::new(
                point(bounds.right() - px(8.0), px(thumb_y)),
                size(px(8.0), px(thumb_h)),
            );
            (Some(q), Some(hit_rect))
        } else {
            (None, None)
        };
        snapshot.scrollbar_rect = scrollbar_rect;

        // Insert hitboxes in bottom-to-top priority order so cursor styles match classify_point.
        let canvas_hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut region_hitboxes: Vec<(EditorHitRegion, Hitbox)> = Vec::new();
        for lob in &snapshot.blocks {
            if lob.is_hr {
                let clipped = lob.card_bounds.intersect(&bounds);
                if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                    region_hitboxes.push((
                        EditorHitRegion::HorizontalRule {
                            block: lob.block_index,
                        },
                        window.insert_hitbox(clipped, HitboxBehavior::Normal),
                    ));
                }
            }
        }
        if link_modifier_held(&window.modifiers()) {
            for lob in &snapshot.blocks {
                if lob.is_code || lob.is_hr || lob.is_placeholder {
                    continue;
                }
                if lob.card_bounds.bottom() < bounds.top()
                    || lob.card_bounds.top() > bounds.bottom()
                {
                    continue;
                }
                let b_idx = lob.block_index;
                let Some(block) = doc.blocks().get(b_idx) else {
                    continue;
                };
                for span in &block.spans {
                    if span.link.is_none() {
                        continue;
                    }
                    for r in lob.span_rects(span.range.start, span.range.end) {
                        let clipped = r.intersect(&bounds);
                        if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                            region_hitboxes.push((
                                EditorHitRegion::Link { block: b_idx },
                                window.insert_hitbox(clipped, HitboxBehavior::Normal),
                            ));
                        }
                    }
                }
                for fn_ref in &block.footnote_refs {
                    for r in lob.span_rects(fn_ref.range.start, fn_ref.range.end) {
                        let clipped = r.intersect(&bounds);
                        if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                            region_hitboxes.push((
                                EditorHitRegion::FootnoteRef { block: b_idx },
                                window.insert_hitbox(clipped, HitboxBehavior::Normal),
                            ));
                        }
                    }
                }
            }
        }
        for lob in &snapshot.blocks {
            if let Some(rect) = lob.checkbox_hit_rect {
                let clipped = rect.intersect(&bounds);
                if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                    region_hitboxes.push((
                        EditorHitRegion::Checkbox {
                            block: lob.block_index,
                        },
                        window.insert_hitbox(clipped, HitboxBehavior::Normal),
                    ));
                }
            }
        }
        if let Some(sb) = scrollbar_rect {
            let clipped = sb.intersect(&bounds);
            if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                region_hitboxes.push((
                    EditorHitRegion::Scrollbar,
                    window.insert_hitbox(clipped, HitboxBehavior::Normal),
                ));
            }
        }

        EditorPrepaint {
            layout: snapshot,
            quads,
            paths,
            markers,
            painted_lines,
            scrollbar,
            canvas_hitbox,
            region_hitboxes,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        window.set_cursor_style(
            to_gpui_cursor(EditorHitRegion::Text.cursor()),
            &prepaint.canvas_hitbox,
        );
        for (region, hitbox) in &prepaint.region_hitboxes {
            window.set_cursor_style(to_gpui_cursor(region.cursor()), hitbox);
        }

        let move_view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                move_view.update(cx, |view, cx| {
                    view.handle_global_mouse_move(event, window, cx);
                });
            }
        });
        let up_view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                up_view.update(cx, |view, cx| {
                    view.handle_global_mouse_up(event, window, cx);
                });
            }
        });

        let mask = ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            for quad in prepaint.quads.drain(..) {
                window.paint_quad(quad);
            }

            for (path, color) in prepaint.paths.drain(..) {
                window.paint_path(path, color);
            }

            for (origin, shaped_marker, lh) in &prepaint.markers {
                let _ = shaped_marker.paint(*origin, *lh, TextAlign::Left, None, window, cx);
            }

            for line in &prepaint.painted_lines {
                if line.block_bounds.bottom() < bounds.top()
                    || line.block_bounds.top() > bounds.bottom()
                {
                    continue;
                }
                let clip_right = (line.origin.x + line.wrap_width).min(bounds.right());
                let clip_bounds = Bounds::new(
                    point(line.origin.x, bounds.top()),
                    size(
                        (clip_right - line.origin.x).max(px(0.0)),
                        bounds.size.height,
                    ),
                );
                let _ = line.block_index;
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: clip_bounds,
                    }),
                    |window| {
                        let _ = line.wrapped.paint_background(
                            line.origin,
                            line.line_height,
                            TextAlign::Left,
                            Some(Bounds::new(
                                line.origin,
                                size(line.wrap_width, line.block_bounds.size.height),
                            )),
                            window,
                            cx,
                        );
                        let _ = line.wrapped.paint(
                            line.origin,
                            line.line_height,
                            TextAlign::Left,
                            Some(Bounds::new(
                                line.origin,
                                size(line.wrap_width, line.block_bounds.size.height),
                            )),
                            window,
                            cx,
                        );
                    },
                );
            }

            if let Some(thumb) = prepaint.scrollbar.take() {
                window.paint_quad(thumb);
            }
        });

        let max_scroll = prepaint.layout.max_scroll();
        let new_snapshot = prepaint.layout.clone();
        self.view.update(cx, |view, cx| {
            let mut changed = false;
            if view.pending_scroll_to_caret {
                view.pending_scroll_to_caret = false;
                let doc = view.workspace.active();
                if let Some(caret_rect) =
                    new_snapshot.caret_bounds(doc.selection().head, doc.caret_affinity())
                {
                    let top = f32::from(bounds.top());
                    let bottom = f32::from(bounds.bottom());
                    let c_top = f32::from(caret_rect.top());
                    let c_bottom = f32::from(caret_rect.bottom());
                    let pad = 6.0;
                    if c_top < top + pad {
                        let next = (view.scroll_y - (top + pad - c_top)).max(0.0);
                        if (next - view.scroll_y).abs() > 0.5 {
                            view.scroll_y = next;
                            changed = true;
                        }
                    } else if c_bottom > bottom - pad {
                        let next = (view.scroll_y + (c_bottom - (bottom - pad))).min(max_scroll);
                        if (next - view.scroll_y).abs() > 0.5 {
                            view.scroll_y = next;
                            changed = true;
                        }
                    }
                }
            }
            if view.scroll_y > max_scroll {
                view.scroll_y = max_scroll;
                changed = true;
            }
            view.last_layout = new_snapshot;
            if changed {
                cx.notify();
            }
        });
    }
}

fn is_list_block(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::BulletList { .. } | BlockKind::NumberedList { .. } | BlockKind::Checklist { .. }
    )
}

fn is_definition_term(blocks: &[Block], idx: usize) -> bool {
    blocks
        .get(idx)
        .is_some_and(|b| b.kind == BlockKind::Paragraph && !b.text.is_empty())
        && blocks
            .get(idx + 1)
            .is_some_and(|next| next.kind == BlockKind::DefinitionDesc)
}

fn block_transition_gap(prev: &BlockKind, curr: &BlockKind) -> f32 {
    if matches!(prev, BlockKind::Heading(_)) || matches!(curr, BlockKind::Heading(_)) {
        return 0.0;
    }
    if *prev == BlockKind::DefinitionDesc && *curr == BlockKind::DefinitionDesc {
        return 0.0;
    }
    if *prev == BlockKind::DefinitionDesc {
        return 4.0;
    }
    let prev_list = is_list_block(prev);
    let curr_list = is_list_block(curr);
    let prev_quote = *prev == BlockKind::Blockquote;
    let curr_quote = *curr == BlockKind::Blockquote;
    if (prev_list && curr_list) || (prev_quote && curr_quote) {
        return 0.0;
    }
    if prev_quote {
        8.0
    } else if prev_list {
        6.0
    } else if curr_list || curr_quote {
        4.0
    } else {
        0.0
    }
}

fn block_metrics(
    kind: &BlockKind,
    typo: &EditorTypography,
) -> (f32, f32, f32, f32, FontWeight, f32) {
    let body = typo.font_size;
    let body_lh = typo.body_line_height();
    let bw = typo.base_weight();
    let hw = typo.heading_weight();
    match *kind {
        BlockKind::Heading(1) => {
            let sz = (body * 1.43).round();
            (sz, (sz * 1.30).round().max(body_lh), 12.0, 6.0, hw, 0.0)
        }
        BlockKind::Heading(2) => {
            let sz = (body * 1.21).round();
            (sz, (sz * 1.35).round().max(body_lh), 10.0, 4.0, hw, 0.0)
        }
        BlockKind::Heading(_) => {
            let sz = (body * 1.07).round();
            (sz, (sz * 1.40).round().max(body_lh), 8.0, 2.0, hw, 0.0)
        }
        BlockKind::BulletList { indent } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 20.0)
        }
        BlockKind::NumberedList { indent } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 24.0)
        }
        BlockKind::Checklist { indent, .. } => {
            (body, body_lh, 1.0, 3.0, bw, indent as f32 * 20.0 + 24.0)
        }
        BlockKind::Blockquote => (body, body_lh, 2.0, 2.0, bw, 15.0),
        BlockKind::DefinitionDesc => (body, body_lh, 1.0, 4.0, bw, 20.0),
        BlockKind::FootnoteDef { .. } => (body, body_lh, 1.0, 4.0, bw, 28.0),
        BlockKind::CodeBlock { .. } => {
            let sz = (body * 0.90).round().max(11.0);
            (sz, (sz * 1.45).round(), 10.0, 10.0, bw, 10.0)
        }
        BlockKind::HorizontalRule => (body, (body_lh * 0.82).round(), 6.0, 6.0, bw, 0.0),
        BlockKind::Paragraph => (body, body_lh, 2.0, 6.0, bw, 0.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_block_runs(
    block: &Block,
    base_font: &Font,
    mono_font: &Font,
    base_weight: FontWeight,
    theme: &Theme,
    marked_range: Option<&Range<usize>>,
    find_matches: &[MatchSpan],
    active_find_idx: usize,
    block_idx: usize,
    syntax_tokens: &[TokenSpan],
) -> (SharedString, Vec<TextRun>) {
    let text = SharedString::from(block.text.clone());
    if text.is_empty() {
        return (text, Vec::new());
    }

    let is_code_block = matches!(block.kind, BlockKind::CodeBlock { .. });
    let block_matches: Vec<(usize, Range<usize>)> = if find_matches.is_empty() {
        Vec::new()
    } else {
        find_matches
            .iter()
            .enumerate()
            .filter(|(_, m)| m.block == block_idx)
            .map(|(m_idx, m)| {
                (
                    m_idx,
                    m.range.start.min(text.len())..m.range.end.min(text.len()),
                )
            })
            .collect()
    };
    let mut cuts = Vec::with_capacity(
        2 + block.spans.len() * 2
            + block.footnote_refs.len() * 2
            + if is_code_block {
                syntax_tokens.len() * 2
            } else {
                0
            }
            + block_matches.len() * 2,
    );
    cuts.push(0usize);
    cuts.push(text.len());
    for s in &block.spans {
        cuts.push(s.range.start);
        cuts.push(s.range.end);
    }
    for r in &block.footnote_refs {
        cuts.push(r.range.start.min(text.len()));
        cuts.push(r.range.end.min(text.len()));
    }
    if is_code_block {
        for tok in syntax_tokens {
            cuts.push(tok.start.min(text.len()));
            cuts.push(tok.end.min(text.len()));
        }
    }
    if let Some(mr) = marked_range {
        cuts.push(mr.start.min(text.len()));
        cuts.push(mr.end.min(text.len()));
    }
    for (_, r) in &block_matches {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.sort_unstable();
    cuts.dedup();

    let is_checked = matches!(block.kind, BlockKind::Checklist { checked: true, .. });
    let is_quote = block.kind == BlockKind::Blockquote;
    let mut span_ix = 0usize;
    let mut fn_ix = 0usize;
    let mut tok_ix = 0usize;
    let mut match_ix = 0usize;

    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        let span = if is_code_block {
            None
        } else {
            while span_ix < block.spans.len() && block.spans[span_ix].range.end <= s {
                span_ix += 1;
            }
            block
                .spans
                .get(span_ix)
                .filter(|sp| sp.range.start <= s && sp.range.end >= e)
        };
        let is_footnote_ref = if is_code_block {
            false
        } else {
            while fn_ix < block.footnote_refs.len() && block.footnote_refs[fn_ix].range.end <= s {
                fn_ix += 1;
            }
            block
                .footnote_refs
                .get(fn_ix)
                .is_some_and(|r| r.range.start <= s && r.range.end >= e)
        };
        let marks = span.map_or(InlineMarks::NONE, |sp| sp.marks);
        let has_link = !is_code_block && span.is_some_and(|sp| sp.link.is_some());
        let has_highlight = !is_code_block && marks.contains(InlineMarks::HIGHLIGHT);
        let is_marked = marked_range.is_some_and(|mr| s >= mr.start && e <= mr.end);

        let syntax_tok = if is_code_block {
            while tok_ix < syntax_tokens.len() && syntax_tokens[tok_ix].end <= s {
                tok_ix += 1;
            }
            syntax_tokens
                .get(tok_ix)
                .filter(|t| t.start <= s && t.end >= e)
                .map_or(HighlightToken::Plain, |t| t.token)
        } else {
            HighlightToken::Plain
        };

        let mut font = if is_code_block || marks.contains(InlineMarks::CODE) {
            mono_font.clone()
        } else {
            base_font.clone()
        };
        font.weight = if marks.contains(InlineMarks::BOLD) {
            FontWeight((base_weight.0 + 200.0).clamp(700.0, 900.0))
        } else {
            base_weight
        };
        font.style = if marks.contains(InlineMarks::ITALIC) {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        if !is_code_block {
            if is_footnote_ref || marks.contains(InlineMarks::SUPERSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("sups".to_owned(), 1)]));
            } else if marks.contains(InlineMarks::SUBSCRIPT) {
                font.features = gpui_kit::FontFeatures(Arc::new(vec![("subs".to_owned(), 1)]));
            }
        }

        // Foreground precedence:
        // find_active_text > find_match_text > highlight_text > text_checked > link_color
        // > text_muted (quote) > text_primary (code blocks use syntax palette).
        let mut color = if is_code_block {
            theme.syntax.color_for(syntax_tok, theme.text_primary)
        } else if has_highlight {
            theme.highlight_text
        } else if is_checked {
            theme.text_checked
        } else if has_link || is_footnote_ref {
            theme.link_color
        } else if is_quote {
            theme.text_muted
        } else {
            theme.text_primary
        };

        // Pass 3: only find match highlights stay in `TextRun.background_color`.
        // Inline `code_bg` and `highlight_bg` are painted in Pass 1 below `selection_bg`.
        let mut bg = None;

        while match_ix < block_matches.len() && block_matches[match_ix].1.end <= s {
            match_ix += 1;
        }
        if let Some((m_idx, mr)) = block_matches.get(match_ix)
            && s >= mr.start
            && e <= mr.end
        {
            if *m_idx == active_find_idx {
                bg = Some(as_hsla(theme.find_active_bg));
                color = theme.find_active_text;
            } else {
                bg = Some(as_hsla(theme.find_match_bg));
                color = theme.find_match_text;
            }
        }

        let underline = if is_marked || has_link {
            Some(UnderlineStyle {
                color: Some(as_hsla(if is_checked {
                    theme.text_checked
                } else if has_link {
                    color
                } else {
                    theme.accent
                })),
                thickness: px(1.0),
                wavy: false,
            })
        } else {
            None
        };

        let strikethrough = if marks.contains(InlineMarks::STRIKETHROUGH) || is_checked {
            Some(StrikethroughStyle {
                color: Some(as_hsla(color)),
                thickness: px(1.0),
            })
        } else {
            None
        };

        runs.push(TextRun {
            len: e - s,
            font,
            color: as_hsla(color),
            background_color: bg,
            underline,
            strikethrough,
        });
    }

    (text, runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{GlyphId, LineLayout, ShapedGlyph, ShapedGlyphs, ShapedRun, WrapBoundary};

    fn synthetic_wrapped_block(
        block_index: usize,
        text_len: usize,
        glyph_positions: &[(usize, f32)],
        wrap_at_glyphs: &[usize],
        wrap_width: f32,
        origin: (f32, f32),
        line_height: f32,
    ) -> LaidOutBlock {
        let (text_origin_x, text_origin_y) = origin;
        let glyphs: Vec<ShapedGlyph> = glyph_positions
            .iter()
            .map(|&(idx, x)| ShapedGlyph {
                id: GlyphId(idx as u32),
                index: idx,
                position: point(px(x), px(0.0)),
                is_emoji: false,
            })
            .collect();
        let total_w = glyph_positions.last().map_or(0.0, |&(_, x)| x + 8.0);
        let unwrapped = LineLayout {
            font_size: px(14.0),
            width: px(total_w),
            ascent: px(11.0),
            descent: px(3.0),
            runs: vec![ShapedRun {
                font_id: gpui_kit::FontId(0),
                glyphs: ShapedGlyphs::from_vec(glyphs),
            }],
            len: text_len,
        };
        let wrap_boundaries = wrap_at_glyphs
            .iter()
            .map(|&glyph_ix| WrapBoundary {
                run_ix: 0,
                glyph_ix,
            })
            .collect();
        let layout = Arc::new(WrappedLineLayout {
            unwrapped_layout: Arc::new(unwrapped),
            wrap_boundaries,
            wrap_width: Some(px(wrap_width)),
        });
        let rows = build_visual_rows(&layout);
        let block_h = px(line_height) * rows.len().max(1) as f32;
        let block_bounds = Bounds::new(
            point(px(20.0), px(text_origin_y)),
            size(px(wrap_width + (text_origin_x - 20.0)), block_h),
        );
        LaidOutBlock {
            block_index,
            card_bounds: block_bounds,
            text_origin: point(px(text_origin_x), px(text_origin_y)),
            wrap_width: px(wrap_width),
            line_height: px(line_height),
            layout,
            rows,
            is_placeholder: false,
            is_code: false,
            is_hr: false,
            checkbox_hit_rect: None,
        }
    }

    #[test]
    fn wrapped_block_hit_test_affinity_and_clamping_across_widths() {
        let positions: Vec<(usize, f32)> = (0..200).map(|i| (i, i as f32 * 8.0)).collect();
        for width in [360.0f32, 480.0, 580.0, 900.0, 1200.0] {
            let wrap_w = (width - 40.0).max(MIN_WRAP_WIDTH);
            let chars_per_row = (wrap_w / 8.0).floor().max(1.0) as usize;
            let mut wraps = Vec::new();
            let mut g = chars_per_row;
            while g < 200 {
                wraps.push(g);
                g += chars_per_row;
            }
            let block =
                synthetic_wrapped_block(0, 200, &positions, &wraps, wrap_w, (20.0, 14.0), 22.0);
            let snap = EditorLayoutSnapshot {
                canvas_bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(400.0))),
                total_content_height: f32::from(block.card_bounds.size.height),
                blocks: vec![block.clone()],
                scrollbar_rect: None,
            };

            // Clicking far below the last row must clamp to block end, never 0.
            let (below_pos, below_aff) =
                snap.hit_test_position_with_affinity(point(px(width + 50.0), px(9999.0)));
            assert_eq!(below_pos, Position::new(0, 200));
            assert_eq!(below_aff, LineAffinity::Downstream);

            // Wrap boundary affinity distinguishes end of row 0 vs start of row 1.
            if let Some(&first_wrap) = wraps.first() {
                let up = snap
                    .caret_bounds(Position::new(0, first_wrap), LineAffinity::Upstream)
                    .unwrap();
                let down = snap
                    .caret_bounds(Position::new(0, first_wrap), LineAffinity::Downstream)
                    .unwrap();
                assert!(down.top() > up.top());
                assert!(up.right() <= block.text_origin.x + block.wrap_width);
                assert!(down.right() <= block.text_origin.x + block.wrap_width);
            }

            // Selection rects and caret rects never extend past right content edge.
            let rects = snap.selection_rects(Position::new(0, 0), Position::new(0, 200));
            assert_eq!(rects.len(), block.rows.len());
            for r in rects {
                assert!(r.left() >= block.text_origin.x);
                assert!(r.right() <= block.text_origin.x + block.wrap_width);
            }
        }
    }

    #[test]
    fn inter_block_gap_below_canvas_and_classify_point_parity() {
        let positions: Vec<(usize, f32)> = (0..10).map(|i| (i, i as f32 * 8.0)).collect();
        let mut b0 = synthetic_wrapped_block(0, 10, &positions, &[], 300.0, (20.0, 10.0), 20.0);
        let mut b1 = synthetic_wrapped_block(1, 10, &positions, &[], 300.0, (20.0, 50.0), 20.0);
        let mut b2 = synthetic_wrapped_block(2, 10, &positions, &[], 300.0, (20.0, 90.0), 20.0);
        b0.checkbox_hit_rect = Some(Bounds::new(
            point(px(4.0), px(12.0)),
            size(px(14.0), px(14.0)),
        ));
        b1.is_code = true;
        b1.card_bounds = Bounds::new(point(px(20.0), px(44.0)), size(px(300.0), px(32.0)));
        b2.is_hr = true;

        let snap = EditorLayoutSnapshot {
            canvas_bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(200.0))),
            total_content_height: 150.0,
            blocks: vec![b0, b1, b2],
            scrollbar_rect: Some(Bounds::new(
                point(px(392.0), px(10.0)),
                size(px(8.0), px(40.0)),
            )),
        };

        // Margin gap between block 0 (bottom 30) and block 1 card_bounds (top 44) must snap
        // to block 0 end or block 1 start — never teleport to block 2!
        let (gap_top, _) = snap.hit_test_position_with_affinity(point(px(50.0), px(32.0)));
        assert_eq!(gap_top, Position::new(0, 10));
        let (gap_bot, _) = snap.hit_test_position_with_affinity(point(px(50.0), px(42.0)));
        assert_eq!(gap_bot, Position::new(1, 0));

        // Code block top card padding (y=46, inside card_bounds 44..76) hits block 1, not last block.
        let (code_pad_pos, _) = snap.hit_test_position_with_affinity(point(px(50.0), px(46.0)));
        assert_eq!(code_pad_pos.block, 1);

        // Below last block ALWAYS clamps to last block end regardless of X.
        let (below_left, below_aff) =
            snap.hit_test_position_with_affinity(point(px(5.0), px(180.0)));
        assert_eq!(below_left, Position::new(2, 10));
        assert_eq!(below_aff, LineAffinity::Downstream);

        // Off-screen point never toggles checkbox and classifies as Outside.
        assert_eq!(snap.hit_test_checkbox(point(px(10.0), px(-5.0))), None);
        assert_eq!(
            snap.classify_point(point(px(10.0), px(-5.0)), false, |_| false, |_| false)
                .0,
            EditorHitRegion::Outside
        );

        // Classify point parity across every editor region.
        let (r_text, _, _) =
            snap.classify_point(point(px(40.0), px(18.0)), false, |_| false, |_| false);
        assert_eq!(r_text, EditorHitRegion::Text);
        assert_eq!(to_gpui_cursor(r_text.cursor()), CursorStyle::IBeam);

        let (r_fn, _, _) =
            snap.classify_point(point(px(40.0), px(18.0)), true, |_| true, |_| false);
        assert_eq!(r_fn, EditorHitRegion::FootnoteRef { block: 0 });
        assert_eq!(to_gpui_cursor(r_fn.cursor()), CursorStyle::PointingHand);

        let (r_link, _, _) =
            snap.classify_point(point(px(40.0), px(18.0)), true, |_| false, |_| true);
        assert_eq!(r_link, EditorHitRegion::Link { block: 0 });
        assert_eq!(to_gpui_cursor(r_link.cursor()), CursorStyle::PointingHand);

        // Ctrl in right margin past glyphs must NOT classify as Link.
        let (r_margin, _, _) =
            snap.classify_point(point(px(250.0), px(18.0)), true, |_| false, |_| true);
        assert_eq!(r_margin, EditorHitRegion::GutterOrMargin);
        assert_eq!(to_gpui_cursor(r_margin.cursor()), CursorStyle::IBeam);

        let (r_cb, _, _) =
            snap.classify_point(point(px(10.0), px(18.0)), false, |_| false, |_| false);
        assert_eq!(r_cb, EditorHitRegion::Checkbox { block: 0 });
        assert_eq!(to_gpui_cursor(r_cb.cursor()), CursorStyle::PointingHand);

        let (r_code, _, _) =
            snap.classify_point(point(px(40.0), px(58.0)), false, |_| false, |_| false);
        assert_eq!(r_code, EditorHitRegion::CodeText);
        assert_eq!(to_gpui_cursor(r_code.cursor()), CursorStyle::IBeam);

        let (r_hr, _, _) =
            snap.classify_point(point(px(40.0), px(98.0)), false, |_| false, |_| false);
        assert_eq!(r_hr, EditorHitRegion::HorizontalRule { block: 2 });
        assert_eq!(to_gpui_cursor(r_hr.cursor()), CursorStyle::Arrow);

        let (r_sb, _, _) =
            snap.classify_point(point(px(395.0), px(20.0)), false, |_| false, |_| false);
        assert_eq!(r_sb, EditorHitRegion::Scrollbar);
        assert_eq!(to_gpui_cursor(r_sb.cursor()), CursorStyle::Arrow);

        let (r_empty, _, _) =
            snap.classify_point(point(px(40.0), px(180.0)), false, |_| false, |_| false);
        assert_eq!(r_empty, EditorHitRegion::EmptyCanvas);
        assert_eq!(to_gpui_cursor(r_empty.cursor()), CursorStyle::IBeam);
    }

    #[test]
    fn build_block_runs_applies_highlight_sub_sup_precedence_and_pass_split() {
        let theme = Theme::dark();
        let base_font = Font {
            family: SharedString::from("System"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mono_font = Font {
            family: SharedString::from("Menlo"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };

        let mut block = Block::new(BlockKind::Paragraph, "hi cd lk sb sp");
        block.spans = vec![
            scratchpad_core::InlineSpan {
                range: 0..2,
                marks: InlineMarks::HIGHLIGHT,
                link: Some("https://example.com".to_owned()),
            },
            scratchpad_core::InlineSpan {
                range: 3..5,
                marks: InlineMarks::CODE,
                link: None,
            },
            scratchpad_core::InlineSpan {
                range: 6..8,
                marks: InlineMarks::NONE,
                link: Some("https://example.com".to_owned()),
            },
            scratchpad_core::InlineSpan {
                range: 9..11,
                marks: InlineMarks::SUBSCRIPT,
                link: None,
            },
            scratchpad_core::InlineSpan {
                range: 12..14,
                marks: InlineMarks::SUPERSCRIPT,
                link: None,
            },
        ];
        let find_matches = vec![
            MatchSpan {
                block: 0,
                range: 0..1,
            },
            MatchSpan {
                block: 0,
                range: 1..2,
            },
        ];
        let (_text, runs) = build_block_runs(
            &block,
            &base_font,
            &mono_font,
            FontWeight::NORMAL,
            &theme,
            None,
            &find_matches,
            0,
            0,
            &[],
        );

        // Pass 3: find_active_text / find_active_bg beats highlight_text
        assert_eq!(runs[0].color, as_hsla(theme.find_active_text));
        assert_eq!(
            runs[0].background_color,
            Some(as_hsla(theme.find_active_bg))
        );
        // Pass 3: find_match_text / find_match_bg beats highlight_text
        assert_eq!(runs[1].color, as_hsla(theme.find_match_text));
        assert_eq!(runs[1].background_color, Some(as_hsla(theme.find_match_bg)));

        // Highlight without find match: highlight_text beats link_color, bg is None (Pass 1 quad).
        let mut hl_only = Block::new(BlockKind::Paragraph, "hi");
        hl_only.spans = vec![scratchpad_core::InlineSpan {
            range: 0..2,
            marks: InlineMarks::HIGHLIGHT,
            link: Some("https://example.com".to_owned()),
        }];
        let (_, hl_runs) = build_block_runs(
            &hl_only,
            &base_font,
            &mono_font,
            FontWeight::NORMAL,
            &theme,
            None,
            &[],
            0,
            0,
            &[],
        );
        assert_eq!(hl_runs[0].color, as_hsla(theme.highlight_text));
        assert_eq!(hl_runs[0].background_color, None);

        // Checked checklist still loses to highlight_text.
        let mut checked_hl = Block::new(
            BlockKind::Checklist {
                indent: 0,
                checked: true,
            },
            "hi",
        );
        checked_hl.spans = vec![scratchpad_core::InlineSpan {
            range: 0..2,
            marks: InlineMarks::HIGHLIGHT,
            link: None,
        }];
        let (_, ch_runs) = build_block_runs(
            &checked_hl,
            &base_font,
            &mono_font,
            FontWeight::NORMAL,
            &theme,
            None,
            &[],
            0,
            0,
            &[],
        );
        assert_eq!(ch_runs[0].color, as_hsla(theme.highlight_text));
        assert_eq!(ch_runs[0].background_color, None);

        // Inline CODE background_color must be None (painted as Pass 1 quad below selection_bg).
        let code_run = runs
            .iter()
            .find(|r| r.font.family == mono_font.family)
            .unwrap();
        assert_eq!(code_run.background_color, None);

        // Link without highlight uses link_color.
        let link_run = runs.iter().find(|r| r.color == as_hsla(theme.link_color));
        assert!(link_run.is_some());

        // Subscript / Superscript OpenType FontFeatures.
        assert!(runs.iter().any(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(tag, val)| tag == "subs" && *val == 1)
        }));
        assert!(runs.iter().any(|r| {
            r.font
                .features
                .0
                .iter()
                .any(|(tag, val)| tag == "sups" && *val == 1)
        }));
    }

    #[test]
    fn span_rects_computes_single_block_rects_without_full_snapshot_scan() {
        let positions: Vec<(usize, f32)> = (0..20).map(|i| (i, i as f32 * 8.0)).collect();
        let lob = synthetic_wrapped_block(0, 20, &positions, &[10], 80.0, (20.0, 10.0), 20.0);
        let rects = lob.span_rects(6, 14);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].top(), px(10.0));
        assert_eq!(rects[1].top(), px(30.0));
        assert!(lob.span_rects(10, 10).is_empty());
    }

    #[test]
    fn definition_list_metrics_and_term_styling() {
        let typo = EditorTypography::from(&AppSettings::default());
        let (_, _, _, _, desc_weight, desc_gutter) =
            block_metrics(&BlockKind::DefinitionDesc, &typo);
        assert!(desc_gutter >= 18.0, "DefinitionDesc must be indented");
        assert_eq!(desc_weight, typo.base_weight());

        let blocks = vec![
            Block::paragraph("Term"),
            Block::new(BlockKind::DefinitionDesc, "Description"),
        ];
        assert!(is_definition_term(&blocks, 0));
        assert!(!is_definition_term(&blocks, 1));
        let empty_term = vec![
            Block::paragraph(""),
            Block::new(BlockKind::DefinitionDesc, "Orphan"),
        ];
        assert!(!is_definition_term(&empty_term, 0));
    }

    #[test]
    fn footnote_ref_styling_and_def_metrics() {
        let theme = Theme::dark();
        let typo = EditorTypography::from(&AppSettings::default());
        let (_, _, _, _, _, def_gutter) =
            block_metrics(&BlockKind::FootnoteDef { id: "1".to_owned() }, &typo);
        assert!(def_gutter >= 24.0);

        let base_font = Font {
            family: SharedString::from("System"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mono_font = Font {
            family: SharedString::from("Menlo"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mut block = Block::paragraph("See [1].");
        block.footnote_refs = vec![scratchpad_core::FootnoteRef {
            id: "1".to_owned(),
            range: 4..7,
        }];
        let (_, runs) = build_block_runs(
            &block,
            &base_font,
            &mono_font,
            FontWeight::NORMAL,
            &theme,
            None,
            &[],
            0,
            0,
            &[],
        );
        let fn_run = runs
            .iter()
            .find(|r| r.color == as_hsla(theme.link_color))
            .expect("footnote ref should use link_color");
        assert!(
            fn_run
                .font
                .features
                .0
                .iter()
                .any(|(tag, val)| tag == "sups" && *val == 1)
        );
    }

    #[test]
    fn link_at_point_is_ctrl_independent_and_50k_links_fast() {
        use std::time::Instant;

        let positions: Vec<(usize, f32)> = (0..10).map(|i| (i, i as f32 * 8.0)).collect();
        let lob = synthetic_wrapped_block(0, 10, &positions, &[], 300.0, (20.0, 10.0), 20.0);
        let snap = EditorLayoutSnapshot {
            canvas_bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(200.0))),
            total_content_height: 20.0,
            blocks: vec![lob],
            scrollbar_rect: None,
        };
        assert_eq!(
            snap.link_at_point(point(px(40.0), px(18.0)), |_| Some("https://example.com"))
                .as_deref(),
            Some("https://example.com")
        );
        // Past glyph width in right margin returns None.
        assert_eq!(
            snap.link_at_point(point(px(250.0), px(18.0)), |_| Some("https://example.com")),
            None
        );

        // Viewport-culled span_rects handles 50k links swiftly.
        let mut many_pos = Vec::with_capacity(1000);
        for i in 0..1000 {
            many_pos.push((i, (i % 100) as f32 * 8.0));
        }
        let wide_lob = synthetic_wrapped_block(0, 1000, &many_pos, &[], 800.0, (20.0, 10.0), 20.0);
        let t0 = Instant::now();
        for _ in 0..50_000 {
            let _ = wide_lob.span_rects(10, 14);
        }
        assert!(t0.elapsed().as_secs_f32() < 2.0);
    }
}
