use crate::theme::{Theme, as_hsla};
use crate::view::ScratchpadView;
use gpui::{
    App, Bounds, ContentMask, Corners, Element, ElementId, ElementInputHandler, Entity, Font,
    FontStyle, FontWeight, GlobalElementId, LayoutId, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, StrikethroughStyle, Style, TextRun, UnderlineStyle, Window, fill, point, px,
    quad, relative, size,
};
use scratchpad_core::{Block, BlockKind, InlineMarks, MatchSpan, Position};
use scratchpad_storage::AppSettings;
use std::ops::Range;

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

#[derive(Clone)]
pub struct LaidOutBlock {
    pub block_index: usize,
    pub bounds: Bounds<Pixels>,
    pub text_origin: Point<Pixels>,
    pub line_height: Pixels,
    pub shaped: ShapedLine,
    pub checkbox_hit_rect: Option<Bounds<Pixels>>,
}

#[derive(Default, Clone)]
pub struct EditorLayoutSnapshot {
    pub canvas_bounds: Bounds<Pixels>,
    pub blocks: Vec<LaidOutBlock>,
}

impl EditorLayoutSnapshot {
    pub fn hit_test_checkbox(&self, pt: Point<Pixels>) -> Option<usize> {
        for b in &self.blocks {
            if let Some(rect) = b.checkbox_hit_rect
                && rect.contains(&pt)
            {
                return Some(b.block_index);
            }
        }
        None
    }

    pub fn hit_test_position(&self, pt: Point<Pixels>) -> Position {
        if self.blocks.is_empty() {
            return Position::new(0, 0);
        }
        let target = self
            .blocks
            .iter()
            .find(|b| pt.y >= b.bounds.top() && pt.y <= b.bounds.bottom())
            .or_else(|| {
                if pt.y < self.blocks[0].bounds.top() {
                    self.blocks.first()
                } else {
                    self.blocks.last()
                }
            })
            .unwrap();
        let rel_x = (pt.x - target.text_origin.x).max(px(0.0));
        let idx = target.shaped.closest_index_for_x(rel_x);
        Position::new(target.block_index, idx)
    }

    pub fn caret_bounds(&self, pos: Position) -> Option<Bounds<Pixels>> {
        let b = self.blocks.get(pos.block)?;
        let x = b.text_origin.x + b.shaped.x_for_index(pos.offset.min(b.shaped.text.len()));
        Some(Bounds::new(
            point(x, b.text_origin.y),
            size(px(2.0), b.line_height),
        ))
    }
}

pub struct WysiwygEditorElement {
    pub view: Entity<ScratchpadView>,
    pub theme: Theme,
    pub typography: EditorTypography,
}

pub struct EditorPrepaint {
    layout: EditorLayoutSnapshot,
    quads: Vec<PaintQuad>,
    markers: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    scrollbar: Option<PaintQuad>,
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
        _inspector_id: Option<&gpui::InspectorElementId>,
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
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let doc = view.workspace.active();
        let selection = doc.selection();
        let (sel_start, sel_end) = selection.ordered();
        let marked = doc.marked_range();
        let find_matches = view.find_matches.clone();
        let active_find_idx = view.active_find_index;
        let show_caret = view.focus_handle.is_focused(window) && !view.has_open_popover();
        let scroll_y = view.scroll_y;
        let theme = self.theme;
        let typo = &self.typography;

        let avail_w = f32::from(bounds.size.width);
        let (content_left, content_width) =
            if typo.content_max_width > 0.0 && avail_w > typo.content_max_width {
                let inset = ((avail_w - typo.content_max_width) * 0.5).floor();
                (bounds.left() + px(inset), px(typo.content_max_width))
            } else {
                (bounds.left(), bounds.size.width)
            };

        let mut quads: Vec<PaintQuad> = Vec::new();
        let mut markers: Vec<(Point<Pixels>, ShapedLine, Pixels)> = Vec::new();
        let mut laid_out: Vec<LaidOutBlock> = Vec::with_capacity(doc.blocks().len());

        let base_font = Font {
            family: typo.font_family.clone(),
            weight: typo.base_weight(),
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mono_font = Font {
            family: SharedString::from("Cascadia Mono"),
            weight: typo.base_weight(),
            style: FontStyle::Normal,
            ..Default::default()
        };

        let mut cursor_y = bounds.top() - px(scroll_y);
        let content_start_y = cursor_y;

        for (idx, block) in doc.blocks().iter().enumerate() {
            let (font_size, line_h, top_margin, bottom_margin, base_weight, mut left_gutter) =
                block_metrics(&block.kind, typo);
            if idx > 0 {
                cursor_y += px(top_margin);
            }

            let block_top = cursor_y;
            let mut checkbox_hit_rect = None;

            match block.kind {
                BlockKind::HorizontalRule => {
                    let rule_y = block_top + px((line_h * 0.5).floor());
                    quads.push(fill(
                        Bounds::new(
                            point(content_left, rule_y),
                            size(content_width, px(1.0)),
                        ),
                        theme.hr_color,
                    ));
                }
                BlockKind::Blockquote => {
                    quads.push(fill(
                        Bounds::new(
                            point(content_left + px(2.0), block_top + px(2.0)),
                            size(px(3.0), px(line_h - 4.0)),
                        ),
                        theme.quote_bar,
                    ));
                }
                BlockKind::BulletList { indent } => {
                    let dot_sz = 5.0;
                    let dot_x = content_left + px(indent as f32 * 20.0 + 6.0);
                    let dot_y = block_top + px(((line_h - dot_sz) * 0.5).floor());
                    quads.push(quad(
                        Bounds::new(point(dot_x, dot_y), size(px(dot_sz), px(dot_sz))),
                        Corners::all(px(dot_sz * 0.5)),
                        theme.text_muted,
                        gpui::Edges::default(),
                        gpui::transparent_black(),
                        gpui::BorderStyle::Solid,
                    ));
                }
                BlockKind::NumberedList { indent } => {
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
                BlockKind::Checklist { indent, checked } => {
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
                            gpui::Edges::default(),
                            gpui::transparent_black(),
                            gpui::BorderStyle::Solid,
                        ));
                        quads.push(fill(
                            Bounds::new(
                                point(box_x + px(3.0), box_y + px(((box_size - 2.0) * 0.5).floor())),
                                size(px(box_size - 6.0), px(2.0)),
                            ),
                            theme.accent_text,
                        ));
                    } else {
                        quads.push(quad(
                            Bounds::new(point(box_x, box_y), size(px(box_size), px(box_size))),
                            Corners::all(px(3.0)),
                            gpui::transparent_black(),
                            gpui::Edges::all(px(1.2)),
                            theme.dot_filled,
                            gpui::BorderStyle::Solid,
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
            let is_placeholder = doc.is_empty() && idx == 0;
            let (display_text, runs) = if is_placeholder {
                let placeholder =
                    SharedString::from("Start typing…  (# heading, - [ ] task, **bold**)");
                let run = TextRun {
                    len: placeholder.len(),
                    font: base_font.clone(),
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
                )
            };

            let shaped =
                window
                    .text_system()
                    .shape_line(display_text, px(font_size), &runs, None);

            if !selection.is_collapsed() && idx >= sel_start.block && idx <= sel_end.block {
                let s_off = if idx == sel_start.block {
                    sel_start.offset
                } else {
                    0
                };
                let e_off = if idx == sel_end.block {
                    sel_end.offset
                } else {
                    block.text.len()
                };
                let x1 = text_x + shaped.x_for_index(s_off.min(block.text.len()));
                let x2 = if idx < sel_end.block && e_off == block.text.len() {
                    text_x + shaped.x_for_index(e_off) + px(6.0)
                } else {
                    text_x + shaped.x_for_index(e_off.min(block.text.len()))
                };
                if x2 > x1 {
                    quads.push(fill(
                        Bounds::new(point(x1, block_top), size(x2 - x1, px(line_h))),
                        theme.selection_bg,
                    ));
                }
            }

            if show_caret && selection.is_collapsed() && selection.head.block == idx {
                let caret_off = if is_placeholder {
                    0
                } else {
                    selection.head.offset.min(block.text.len())
                };
                let caret_x = text_x + shaped.x_for_index(caret_off);
                quads.push(fill(
                    Bounds::new(
                        point(caret_x, block_top + px(1.0)),
                        size(px(2.0), px(line_h - 2.0)),
                    ),
                    theme.caret,
                ));
            }

            let block_bounds = Bounds::new(
                point(content_left, block_top),
                size(content_width, px(line_h)),
            );

            laid_out.push(LaidOutBlock {
                block_index: idx,
                bounds: block_bounds,
                text_origin: point(text_x, block_top),
                line_height: px(line_h),
                shaped,
                checkbox_hit_rect,
            });

            cursor_y += px(line_h + bottom_margin);
        }

        // Slim vertical scrollbar thumb when content exceeds viewport.
        let total_content_h = f32::from(cursor_y - content_start_y);
        let viewport_h = f32::from(bounds.size.height).max(1.0);
        let scrollbar = if total_content_h > viewport_h + 2.0 {
            let ratio = (viewport_h / total_content_h).clamp(0.1, 1.0);
            let thumb_h = (viewport_h * ratio).max(24.0);
            let max_scroll = (total_content_h - viewport_h).max(1.0);
            let frac = (scroll_y / max_scroll).clamp(0.0, 1.0);
            let thumb_y = f32::from(bounds.top()) + frac * (viewport_h - thumb_h);
            Some(quad(
                Bounds::new(
                    point(bounds.right() - px(4.0), px(thumb_y)),
                    size(px(3.0), px(thumb_h)),
                ),
                Corners::all(px(1.5)),
                theme.dot_empty,
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ))
        } else {
            None
        };

        EditorPrepaint {
            layout: EditorLayoutSnapshot {
                canvas_bounds: bounds,
                blocks: laid_out,
            },
            quads,
            markers,
            scrollbar,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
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

        let mask = ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            for quad in prepaint.quads.drain(..) {
                window.paint_quad(quad);
            }

            for (origin, shaped_marker, lh) in &prepaint.markers {
                let _ = shaped_marker.paint(*origin, *lh, gpui::TextAlign::Left, None, window, cx);
            }

            for block in &prepaint.layout.blocks {
                if block.bounds.bottom() < bounds.top() || block.bounds.top() > bounds.bottom() {
                    continue;
                }
                let _ = block.shaped.paint(
                    block.text_origin,
                    block.line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }

            if let Some(thumb) = prepaint.scrollbar.take() {
                window.paint_quad(thumb);
            }
        });

        self.view.update(cx, |view, _| {
            view.last_layout = prepaint.layout.clone();
        });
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
        BlockKind::Blockquote => (body, body_lh, 4.0, 4.0, bw, 15.0),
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
) -> (SharedString, Vec<TextRun>) {
    let text = SharedString::from(block.text.clone());
    if text.is_empty() {
        return (text, Vec::new());
    }

    let mut cuts = vec![0usize, text.len()];
    for s in &block.spans {
        cuts.push(s.range.start);
        cuts.push(s.range.end);
    }
    if let Some(mr) = marked_range {
        cuts.push(mr.start.min(text.len()));
        cuts.push(mr.end.min(text.len()));
    }
    for m in find_matches {
        if m.block == block_idx {
            cuts.push(m.range.start.min(text.len()));
            cuts.push(m.range.end.min(text.len()));
        }
    }
    cuts.sort_unstable();
    cuts.dedup();

    let is_checked = matches!(block.kind, BlockKind::Checklist { checked: true, .. });
    let is_quote = block.kind == BlockKind::Blockquote;

    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        let span = block
            .spans
            .iter()
            .find(|sp| sp.range.start <= s && sp.range.end >= e);
        let marks = span.map_or(InlineMarks::NONE, |sp| sp.marks);
        let has_link = span.is_some_and(|sp| sp.link.is_some());
        let is_marked = marked_range.is_some_and(|mr| s >= mr.start && e <= mr.end);

        let mut font = if marks.contains(InlineMarks::CODE) {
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

        let mut color = if is_checked {
            theme.text_checked
        } else if has_link {
            theme.link_color
        } else if is_quote {
            theme.text_muted
        } else {
            theme.text_primary
        };

        let mut bg = if marks.contains(InlineMarks::CODE) {
            Some(as_hsla(theme.code_bg))
        } else {
            None
        };

        for (m_idx, m) in find_matches.iter().enumerate() {
            if m.block == block_idx && s >= m.range.start && e <= m.range.end {
                if m_idx == active_find_idx {
                    bg = Some(as_hsla(theme.find_active_bg));
                    color = theme.find_active_text;
                } else {
                    bg = Some(as_hsla(theme.find_match_bg));
                    color = theme.find_match_text;
                }
                break;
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
