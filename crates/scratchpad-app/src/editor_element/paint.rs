use super::layout::{EditorLayoutSnapshot, LaidOutBlock, build_visual_rows};
use super::runs::{block_metrics, block_transition_gap, build_block_runs, is_definition_term};
use super::{
    EditorPrepaint, MIN_WRAP_WIDTH, PaintedBlockLine, WysiwygEditorElement, link_modifier_held,
    to_gpui_cursor,
};
use crate::syntax::{LexState, SyntaxLang, TokenSpan};
use crate::theme::as_hsla;
use gpui_kit::{
    App, Bounds, ContentMask, Corners, DispatchPhase, Element, ElementId, ElementInputHandler,
    Font, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, LayoutId, LineCap,
    LineJoin, MouseMoveEvent, MouseUpEvent, PaintQuad, Path, PathBuilder, PathStyle, Pixels, Point,
    ShapedLine, SharedString, StrokeOptions, Style, TextAlign, TextRun, Window, WrappedLineLayout,
    fill, point, px, quad, relative, size,
};
use scratchpad_core::{BlockKind, EditorHitRegion, InlineMarks};
use std::sync::Arc;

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
