use crate::theme::{Theme, as_hsla};
use crate::view::ScratchpadView;
use gpui::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, Font, FontStyle, FontWeight,
    GlobalElementId, LayoutId, PaintQuad, Pixels, Point, ShapedLine, SharedString,
    StrikethroughStyle, Style, TextRun, UnderlineStyle, Window, fill, point, px, relative, size,
};
use scratchpad_core::{Block, BlockKind, InlineMarks, MatchSpan, Position};
use std::ops::Range;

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
}

pub struct EditorPrepaint {
    layout: EditorLayoutSnapshot,
    quads: Vec<PaintQuad>,
    markers: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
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

        let mut quads: Vec<PaintQuad> = Vec::new();
        let mut markers: Vec<(Point<Pixels>, ShapedLine, Pixels)> = Vec::new();
        let mut laid_out: Vec<LaidOutBlock> = Vec::with_capacity(doc.blocks().len());

        let base_font = Font {
            family: SharedString::from("Segoe UI Variable Text"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };
        let mono_font = Font {
            family: SharedString::from("Cascadia Mono"),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            ..Default::default()
        };

        let mut cursor_y = bounds.top() - px(scroll_y);

        for (idx, block) in doc.blocks().iter().enumerate() {
            let (font_size, line_h, top_margin, bottom_margin, base_weight, left_gutter) =
                block_metrics(&block.kind);
            if idx > 0 {
                cursor_y += px(top_margin);
            }

            let block_top = cursor_y;
            let text_x = bounds.left() + px(left_gutter);
            let mut checkbox_hit_rect = None;

            match block.kind {
                BlockKind::HorizontalRule => {
                    let rule_y = block_top + px(line_h * 0.5);
                    quads.push(fill(
                        Bounds::new(
                            point(bounds.left(), rule_y),
                            size(bounds.size.width, px(1.0)),
                        ),
                        theme.hr_color,
                    ));
                }
                BlockKind::Blockquote => {
                    quads.push(fill(
                        Bounds::new(
                            point(bounds.left() + px(2.0), block_top + px(2.0)),
                            size(px(3.0), px(line_h - 4.0)),
                        ),
                        theme.quote_bar,
                    ));
                }
                BlockKind::BulletList { indent } => {
                    let dot_x = bounds.left() + px(indent as f32 * 20.0 + 6.0);
                    let dot_y = block_top + px((line_h - 5.0) * 0.5);
                    quads.push(fill(
                        Bounds::new(point(dot_x, dot_y), size(px(5.0), px(5.0))),
                        theme.text_muted,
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
                        px(13.0),
                        &[run],
                        None,
                    );
                    let mx = bounds.left() + px(indent as f32 * 20.0 + 2.0);
                    markers.push((point(mx, block_top + px(1.0)), shaped_num, px(line_h)));
                }
                BlockKind::Checklist { indent, checked } => {
                    let box_x = bounds.left() + px(indent as f32 * 20.0 + 2.0);
                    let box_y = block_top + px((line_h - 14.0) * 0.5);
                    checkbox_hit_rect = Some(Bounds::new(
                        point(box_x - px(4.0), box_y - px(4.0)),
                        size(px(22.0), px(22.0)),
                    ));
                    if checked {
                        quads.push(fill(
                            Bounds::new(point(box_x, box_y), size(px(14.0), px(14.0))),
                            theme.accent,
                        ));
                        // Minimal inner tick bar
                        quads.push(fill(
                            Bounds::new(
                                point(box_x + px(3.0), box_y + px(6.0)),
                                size(px(8.0), px(2.0)),
                            ),
                            theme.bg,
                        ));
                    } else {
                        // Crisp 1px hollow checkbox border
                        let border_c = theme.text_muted;
                        quads.push(fill(
                            Bounds::new(point(box_x, box_y), size(px(14.0), px(1.0))),
                            border_c,
                        ));
                        quads.push(fill(
                            Bounds::new(point(box_x, box_y + px(13.0)), size(px(14.0), px(1.0))),
                            border_c,
                        ));
                        quads.push(fill(
                            Bounds::new(point(box_x, box_y), size(px(1.0), px(14.0))),
                            border_c,
                        ));
                        quads.push(fill(
                            Bounds::new(point(box_x + px(13.0), box_y), size(px(1.0), px(14.0))),
                            border_c,
                        ));
                    }
                }
                _ => {}
            }

            let is_placeholder = doc.is_empty() && idx == 0;
            let (display_text, runs) = if is_placeholder {
                let placeholder = SharedString::from("Start typing…  (# heading, - [ ] task, **bold**, Ctrl+Alt+Space to toggle)");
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
                let marked_for_block = marked.as_ref().and_then(|(b, r)| (*b == idx).then(|| r.clone()));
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

            let shaped = window.text_system().shape_line(
                display_text,
                px(font_size),
                &runs,
                None,
            );

            // Selection quad for this block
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

            // Caret quad
            if show_caret && selection.is_collapsed() && selection.head.block == idx {
                let caret_off = if is_placeholder {
                    0
                } else {
                    selection.head.offset.min(block.text.len())
                };
                let caret_x = text_x + shaped.x_for_index(caret_off);
                quads.push(fill(
                    Bounds::new(point(caret_x, block_top + px(1.0)), size(px(2.0), px(line_h - 2.0))),
                    theme.caret,
                ));
            }

            let block_bounds = Bounds::new(
                point(bounds.left(), block_top),
                size(bounds.size.width, px(line_h)),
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

        EditorPrepaint {
            layout: EditorLayoutSnapshot {
                canvas_bounds: bounds,
                blocks: laid_out,
            },
            quads,
            markers,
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

        self.view.update(cx, |view, _| {
            view.last_layout = prepaint.layout.clone();
        });
    }
}

fn block_metrics(kind: &BlockKind) -> (f32, f32, f32, f32, FontWeight, f32) {
    match *kind {
        BlockKind::Heading(1) => (20.0, 26.0, 12.0, 6.0, FontWeight::SEMIBOLD, 0.0),
        BlockKind::Heading(2) => (17.0, 23.0, 10.0, 4.0, FontWeight::SEMIBOLD, 0.0),
        BlockKind::Heading(_) => (15.0, 21.0, 8.0, 2.0, FontWeight::SEMIBOLD, 0.0),
        BlockKind::BulletList { indent } => (14.0, 22.0, 1.0, 3.0, FontWeight::NORMAL, indent as f32 * 20.0 + 20.0),
        BlockKind::NumberedList { indent } => (14.0, 22.0, 1.0, 3.0, FontWeight::NORMAL, indent as f32 * 20.0 + 24.0),
        BlockKind::Checklist { indent, .. } => (14.0, 22.0, 1.0, 3.0, FontWeight::NORMAL, indent as f32 * 20.0 + 24.0),
        BlockKind::Blockquote => (14.0, 22.0, 4.0, 4.0, FontWeight::NORMAL, 15.0),
        BlockKind::HorizontalRule => (14.0, 18.0, 6.0, 6.0, FontWeight::NORMAL, 0.0),
        BlockKind::Paragraph => (14.0, 22.0, 2.0, 6.0, FontWeight::NORMAL, 0.0),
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
        let span = block.spans.iter().find(|sp| sp.range.start <= s && sp.range.end >= e);
        let marks = span.map_or(InlineMarks::NONE, |sp| sp.marks);
        let has_link = span.is_some_and(|sp| sp.link.is_some());
        let is_marked = marked_range.is_some_and(|mr| s >= mr.start && e <= mr.end);

        let mut font = if marks.contains(InlineMarks::CODE) {
            mono_font.clone()
        } else {
            base_font.clone()
        };
        font.weight = if marks.contains(InlineMarks::BOLD) {
            FontWeight::BOLD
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

        // Highlight find matches
        for (m_idx, m) in find_matches.iter().enumerate() {
            if m.block == block_idx && s >= m.range.start && e <= m.range.end {
                bg = Some(as_hsla(if m_idx == active_find_idx {
                    theme.find_active_bg
                } else {
                    theme.find_match_bg
                }));
                if m_idx == active_find_idx {
                    color = theme.text_primary;
                }
                break;
            }
        }

        let underline = if is_marked || has_link {
            Some(UnderlineStyle {
                color: Some(as_hsla(if has_link { theme.link_color } else { theme.accent })),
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
