mod layout;
mod math_render;
mod paint;
mod runs;
#[cfg(test)]
mod tests;

pub use layout::{EditorLayoutSnapshot, LaidOutBlock, TableCellLayout, VisualRow};

use crate::theme::Theme;
use crate::view::ScratchpadView;
use gpui_kit::{
    Bounds, CursorStyle, Entity, FontWeight, Hitbox, Hsla, Modifiers, PaintQuad, Path, Pixels,
    Point, ShapedLine, SharedString, TextAlign, WrappedLine,
};
use scratchpad_core::{EditorCursor, EditorHitRegion};
use scratchpad_storage::AppSettings;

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

pub struct WysiwygEditorElement {
    pub view: Entity<ScratchpadView>,
    pub theme: Theme,
    pub typography: EditorTypography,
}

pub(super) struct PaintedBlockLine {
    origin: Point<Pixels>,
    line_height: Pixels,
    wrap_width: Pixels,
    text_align: TextAlign,
    block_bounds: Bounds<Pixels>,
    wrapped: WrappedLine,
}

pub struct EditorPrepaint {
    layout: EditorLayoutSnapshot,
    quads: Vec<PaintQuad>,
    paths: Vec<(Path, Hsla)>,
    markers: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    clipped_markers: Vec<(Bounds<Pixels>, Point<Pixels>, ShapedLine, Pixels)>,
    painted_lines: Vec<PaintedBlockLine>,
    scrollbar: Option<PaintQuad>,
    canvas_hitbox: Hitbox,
    region_hitboxes: Vec<(EditorHitRegion, Hitbox)>,
}
