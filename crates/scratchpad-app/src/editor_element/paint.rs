use super::layout::{EditorLayoutSnapshot, LaidOutBlock, TableCellLayout, build_visual_rows};
use super::math_render::{layout_display_math, math_color};
use super::runs::{
    block_metrics, block_transition_gap, build_block_runs, build_table_cell_runs,
    is_definition_term, render_block_inline_math,
};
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
use scratchpad_core::{Block, BlockKind, CalloutKind, EditorHitRegion, InlineMarks, TableAlign};
use std::ops::Range;
use std::sync::Arc;

const TABLE_CELL_PAD_X: f32 = 10.0;
const TABLE_CELL_PAD_Y: f32 = 5.0;

fn split_table_cell_ranges(text: &str, cols: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::with_capacity(cols);
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\t' {
            ranges.push(start..i);
            start = i + 1;
        }
    }
    ranges.push(start..bytes.len());
    while ranges.len() < cols {
        let end = bytes.len();
        ranges.push(end..end);
    }
    ranges.truncate(cols);
    ranges
}

#[allow(clippy::too_many_arguments)]
fn compute_table_col_widths(
    blocks: &[Block],
    start_idx: usize,
    cols: usize,
    content_width: f32,
    font_size: f32,
    base_font: &Font,
    mono_font: &Font,
    body_weight: FontWeight,
    heading_weight: FontWeight,
    theme: &crate::theme::Theme,
    window: &mut Window,
) -> Vec<f32> {
    if cols == 0 {
        return Vec::new();
    }
    let mut natural = vec![48.0f32; cols];
    let mut r = start_idx;
    while r < blocks.len() {
        let BlockKind::TableRow {
            is_header,
            ref alignments,
        } = blocks[r].kind
        else {
            break;
        };
        if alignments.len() != cols {
            break;
        }
        let wgt = if is_header {
            heading_weight
        } else {
            body_weight
        };
        let ranges = split_table_cell_ranges(&blocks[r].text, cols);
        for (c, range) in ranges.into_iter().enumerate() {
            if range.is_empty() {
                continue;
            }
            let (txt, runs) = build_table_cell_runs(
                &blocks[r],
                range,
                base_font,
                mono_font,
                wgt,
                theme,
                None,
                &[],
                usize::MAX,
                r,
            );
            if !txt.is_empty() && !runs.is_empty() {
                let shaped = window
                    .text_system()
                    .shape_line(txt, px(font_size), &runs, None);
                let cell_w = f32::from(shaped.width) + TABLE_CELL_PAD_X * 2.0 + 4.0;
                if cell_w > natural[c] {
                    natural[c] = cell_w;
                }
            }
        }
        r += 1;
    }

    let total_nat: f32 = natural.iter().sum();
    let min_col = (content_width / cols as f32).clamp(28.0, 56.0);
    let mut widths = if total_nat <= 0.0 {
        vec![content_width / cols as f32; cols]
    } else {
        let scale = content_width / total_nat;
        natural.iter().map(|&w| (w * scale).max(min_col)).collect()
    };
    let sum: f32 = widths.iter().sum();
    if sum > 0.0 && (sum - content_width).abs() > 0.5 {
        let fix = content_width / sum;
        for w in &mut widths {
            *w *= fix;
        }
    }
    widths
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
        let mut clipped_markers: Vec<(Bounds<Pixels>, Point<Pixels>, ShapedLine, Pixels)> =
            Vec::new();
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
        let mut active_table_cols: Option<(usize, Vec<f32>)> = None;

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
            if block.hard_break {
                bottom_margin = 0.0;
            }
            let is_math_block = block.kind == BlockKind::MathBlock;
            let is_html_block = block.kind == BlockKind::HtmlBlock;
            let is_card_block = code_lang.is_some() || is_math_block || is_html_block;
            let is_card_first = if let Some(lang) = code_lang {
                idx == 0
                    || !matches!(&blocks[idx - 1].kind, BlockKind::CodeBlock { language: prev } if prev == lang)
            } else if is_math_block {
                idx == 0 || blocks[idx - 1].kind != BlockKind::MathBlock
            } else if is_html_block {
                idx == 0 || blocks[idx - 1].kind != BlockKind::HtmlBlock
            } else {
                false
            };
            let is_card_last = if let Some(lang) = code_lang {
                idx + 1 >= blocks.len()
                    || !matches!(&blocks[idx + 1].kind, BlockKind::CodeBlock { language: next } if next == lang)
            } else if is_math_block {
                idx + 1 >= blocks.len() || blocks[idx + 1].kind != BlockKind::MathBlock
            } else if is_html_block {
                idx + 1 >= blocks.len() || blocks[idx + 1].kind != BlockKind::HtmlBlock
            } else {
                false
            };
            if is_card_block {
                if !is_card_first {
                    top_margin = 0.0;
                }
                if !is_card_last {
                    bottom_margin = 0.0;
                }
            }
            let callout_kind = match block.kind {
                BlockKind::Callout { kind } => Some(kind),
                _ => None,
            };
            let is_callout_first = callout_kind.is_some_and(|ck| {
                idx == 0
                    || !matches!(blocks[idx - 1].kind, BlockKind::Callout { kind } if kind == ck)
            });
            let is_callout_last = callout_kind.is_some_and(|ck| {
                idx + 1 >= blocks.len()
                    || !matches!(blocks[idx + 1].kind, BlockKind::Callout { kind } if kind == ck)
            });
            let callout_label_sz = (typo.font_size * 0.78).round().max(10.5);
            let callout_header_h = (callout_label_sz + 8.0).round();
            if callout_kind.is_some() {
                if !is_callout_first {
                    top_margin = 0.0;
                } else {
                    top_margin += callout_header_h;
                }
                if !is_callout_last {
                    bottom_margin = 0.0;
                }
            }
            let quote_depth = match block.kind {
                BlockKind::Blockquote { depth } => depth,
                _ => 0,
            };
            let is_quote = quote_depth > 0;
            let is_quote_first = is_quote
                && (idx == 0 || !matches!(blocks[idx - 1].kind, BlockKind::Blockquote { .. }));
            let is_quote_last = is_quote
                && (idx + 1 >= blocks.len()
                    || !matches!(blocks[idx + 1].kind, BlockKind::Blockquote { .. }));
            if idx > 0 {
                cursor_y +=
                    px(top_margin + block_transition_gap(&blocks[idx - 1].kind, &block.kind));
            } else if is_callout_first {
                cursor_y += px(callout_header_h);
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
                BlockKind::LinkRefDef { label, .. } => {
                    let tag = format!("[{label}]");
                    let marker_sz = (typo.font_size * 0.85).round().max(10.0);
                    let run = TextRun {
                        len: tag.len(),
                        font: mono_font.clone(),
                        color: as_hsla(theme.text_muted),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_label = window.text_system().shape_line(
                        SharedString::from(tag),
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
                    BlockKind::Heading(4) => Some("Heading 4"),
                    BlockKind::Heading(5) => Some("Heading 5"),
                    BlockKind::Heading(6) => Some("Heading 6"),
                    _ => None,
                }
            } else {
                None
            };
            let is_placeholder = placeholder_text.is_some();
            let block_is_active = (idx >= sel_start.block && idx <= sel_end.block)
                || marked.as_ref().is_some_and(|(b, _)| *b == idx)
                || find_matches.iter().any(|m| m.block == idx);

            if let BlockKind::TableRow {
                is_header,
                ref alignments,
            } = block.kind
            {
                let cols = alignments.len().max(1);
                let is_table_first = idx == 0
                    || !matches!(&blocks[idx - 1].kind, BlockKind::TableRow { alignments: pa, .. } if pa.len() == cols);
                let is_table_last = idx + 1 >= blocks.len()
                    || !matches!(&blocks[idx + 1].kind, BlockKind::TableRow { alignments: na, .. } if na.len() == cols);
                let col_widths = match &active_table_cols {
                    Some((c, w)) if *c == cols && !is_table_first => w.clone(),
                    _ => {
                        let w = compute_table_col_widths(
                            blocks,
                            idx,
                            cols,
                            f32::from(content_width),
                            font_size,
                            &base_font,
                            &mono_font,
                            typo.base_weight(),
                            typo.heading_weight(),
                            &theme,
                            window,
                        );
                        active_table_cols = Some((cols, w.clone()));
                        w
                    }
                };
                let cell_ranges = split_table_cell_ranges(&block.text, cols);
                let marked_for_block = marked
                    .as_ref()
                    .and_then(|(b, r)| (*b == idx).then(|| r.clone()));

                let mut shaped_cells = Vec::with_capacity(cols);
                let mut max_rows = 1usize;
                for (c, range) in cell_ranges.into_iter().enumerate() {
                    let cw = col_widths.get(c).copied().unwrap_or(64.0);
                    let inner_w = (cw - TABLE_CELL_PAD_X * 2.0).max(20.0);
                    let (txt, runs) = build_table_cell_runs(
                        block,
                        range.clone(),
                        &base_font,
                        &mono_font,
                        base_weight,
                        &theme,
                        marked_for_block.as_ref(),
                        &find_matches,
                        active_find_idx,
                        idx,
                    );
                    let wrapped = if txt.is_empty() || runs.is_empty() {
                        None
                    } else {
                        window
                            .text_system()
                            .shape_text(txt, px(font_size), &runs, Some(px(inner_w)), None)
                            .ok()
                            .and_then(|mut lines| lines.drain(..).next())
                    };
                    let layout_arc = wrapped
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
                    max_rows = max_rows.max(rows.len().max(1));
                    shaped_cells.push((range, cw, inner_w, wrapped, layout_arc, rows));
                }

                let block_h = px(line_h) * max_rows as f32 + px(TABLE_CELL_PAD_Y * 2.0);
                let row_bounds =
                    Bounds::new(point(content_left, block_top), size(content_width, block_h));
                let r_top = if is_table_first { 5.0 } else { 0.0 };
                let r_bot = if is_table_last { 5.0 } else { 0.0 };
                if is_header {
                    code_bg_quads.push(quad(
                        row_bounds,
                        Corners {
                            top_left: px(r_top),
                            top_right: px(r_top),
                            bottom_right: px(r_bot),
                            bottom_left: px(r_bot),
                        },
                        theme.surface_elevated,
                        gpui_kit::Edges::default(),
                        gpui_kit::transparent_black(),
                        gpui_kit::BorderStyle::Solid,
                    ));
                }
                // Outer top/left/right borders and horizontal row divider.
                if is_table_first {
                    quads.push(fill(
                        Bounds::new(point(content_left, block_top), size(content_width, px(1.0))),
                        theme.border_idle,
                    ));
                }
                quads.push(fill(
                    Bounds::new(point(content_left, block_top), size(px(1.0), block_h)),
                    theme.border_idle,
                ));
                quads.push(fill(
                    Bounds::new(
                        point(content_left + content_width - px(1.0), block_top),
                        size(px(1.0), block_h),
                    ),
                    theme.border_idle,
                ));
                let div_h = if is_header { 1.5 } else { 1.0 };
                quads.push(fill(
                    Bounds::new(
                        point(content_left, block_top + block_h - px(div_h)),
                        size(content_width, px(div_h)),
                    ),
                    theme.border_idle,
                ));

                let mut table_cells = Vec::with_capacity(cols);
                let mut col_x = f32::from(content_left);
                for (c, (range, cw, inner_w, wrapped, layout_arc, rows)) in
                    shaped_cells.into_iter().enumerate()
                {
                    if c > 0 {
                        quads.push(fill(
                            Bounds::new(point(px(col_x), block_top), size(px(1.0), block_h)),
                            theme.border_idle,
                        ));
                    }
                    let text_align = match alignments.get(c).copied().unwrap_or(TableAlign::None) {
                        TableAlign::Center => TextAlign::Center,
                        TableAlign::Right => TextAlign::Right,
                        TableAlign::None | TableAlign::Left => TextAlign::Left,
                    };
                    let cell_text_origin = point(
                        px(col_x + TABLE_CELL_PAD_X),
                        block_top + px(TABLE_CELL_PAD_Y),
                    );
                    let cell_bounds =
                        Bounds::new(point(px(col_x), block_top), size(px(cw), block_h));
                    if let Some(w) = wrapped {
                        painted_lines.push(PaintedBlockLine {
                            origin: cell_text_origin,
                            line_height: px(line_h),
                            wrap_width: px(inner_w),
                            text_align,
                            block_bounds: cell_bounds,
                            wrapped: w,
                        });
                    }
                    table_cells.push(TableCellLayout {
                        byte_start: range.start,
                        byte_end: range.end,
                        cell_bounds,
                        text_origin: cell_text_origin,
                        wrap_width: px(inner_w),
                        text_align,
                        layout: layout_arc,
                        rows,
                    });
                    col_x += cw;
                }

                let lob = LaidOutBlock {
                    block_index: idx,
                    card_bounds: row_bounds,
                    text_origin: point(
                        content_left + px(TABLE_CELL_PAD_X),
                        block_top + px(TABLE_CELL_PAD_Y),
                    ),
                    wrap_width: content_width,
                    line_height: px(line_h),
                    layout: Arc::new(WrappedLineLayout::default()),
                    rows: Vec::new(),
                    is_placeholder: false,
                    is_code: false,
                    is_hr: false,
                    checkbox_hit_rect: None,
                    table_cells,
                    math_offset_map: Vec::new(),
                };
                if show_caret && selection.is_collapsed() && selection.head.block == idx {
                    quads.push(fill(
                        lob.caret_rect_for(selection.head.offset, caret_affinity),
                        theme.caret,
                    ));
                }
                if row_bounds.bottom() >= bounds.top() && row_bounds.top() <= bounds.bottom() {
                    for span in &block.spans {
                        let bg_color = if span.marks.is_exclusive() {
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
                laid_out.push(lob);
                cursor_y += block_h + px(if is_table_last { 8.0 } else { 0.0 });
                continue;
            }
            active_table_cols = None;

            // Inline math display rendering when the block does not currently have the caret/selection.
            let rendered_inline = if !is_placeholder && !block_is_active {
                render_block_inline_math(block)
            } else {
                None
            };
            let display_block = rendered_inline.as_ref().map_or(block, |(b, _)| b);
            let math_offset_map = rendered_inline
                .as_ref()
                .map_or_else(Vec::new, |(_, m)| m.clone());

            // Display math block (`$$...$$`): render true 2D LaTeX typography.
            let math_run_active = is_math_block && {
                let mut ms = idx;
                while ms > 0 && blocks[ms - 1].kind == BlockKind::MathBlock {
                    ms -= 1;
                }
                let mut me = idx;
                while me + 1 < blocks.len() && blocks[me + 1].kind == BlockKind::MathBlock {
                    me += 1;
                }
                sel_end.block >= ms && sel_start.block <= me
                    || marked.as_ref().is_some_and(|(b, _)| *b >= ms && *b <= me)
                    || find_matches.iter().any(|m| m.block >= ms && m.block <= me)
            };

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
                    display_block,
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
            let mut block_h = px(line_h) * row_count as f32;
            let mut hide_raw_math_line = false;

            if is_math_block && (!block.text.trim().is_empty() || (math_run_active && is_card_last))
            {
                let math_src: std::borrow::Cow<'_, str> = if math_run_active && is_card_last {
                    let mut ms = idx;
                    while ms > 0 && blocks[ms - 1].kind == BlockKind::MathBlock {
                        ms -= 1;
                    }
                    if ms < idx {
                        let joined = blocks[ms..=idx]
                            .iter()
                            .map(|b| b.text.trim())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" \\\\ ");
                        std::borrow::Cow::Owned(joined)
                    } else {
                        std::borrow::Cow::Borrowed(block.text.as_str())
                    }
                } else {
                    std::borrow::Cow::Borrowed(block.text.as_str())
                };
                if !math_src.trim().is_empty() {
                    let math_font_sz = (typo.font_size * 1.25).round().max(14.0);
                    let math_out = layout_display_math(
                        &math_src,
                        &base_font,
                        math_font_sz,
                        math_color(theme.text_primary),
                        window,
                    );
                    let inner_w = (f32::from(content_width) - 24.0).max(1.0);
                    let math_x =
                        content_left + px(12.0 + ((inner_w - math_out.width) * 0.5).max(0.0));
                    let clip_left = content_left + px(8.0);
                    let clip_w = (content_width - px(16.0)).max(px(1.0));
                    if !math_run_active {
                        hide_raw_math_line = true;
                        let pad_v = 8.0f32;
                        block_h = px((math_out.height + pad_v * 2.0).max(line_h));
                        let math_y = block_top + px(pad_v);
                        let math_clip =
                            Bounds::new(point(clip_left, block_top), size(clip_w, block_h));
                        for (pt, shaped, lh) in math_out.lines {
                            clipped_markers.push((
                                math_clip,
                                point(math_x + pt.x, math_y + pt.y),
                                shaped,
                                lh,
                            ));
                        }
                        for mut q in math_out.quads {
                            q.bounds.origin.x += math_x;
                            q.bounds.origin.y += math_y;
                            let clamped = q.bounds.intersect(&math_clip);
                            if clamped.size.width > px(0.0) && clamped.size.height > px(0.0) {
                                q.bounds = clamped;
                                quads.push(q);
                            }
                        }
                    } else if is_card_last {
                        let div_y = block_top + block_h + px(6.0);
                        quads.push(fill(
                            Bounds::new(
                                point(content_left + px(10.0), div_y),
                                size((content_width - px(20.0)).max(px(1.0)), px(1.0)),
                            ),
                            theme.border_idle,
                        ));
                        let preview_y = div_y + px(8.0);
                        let preview_h = px(math_out.height + 8.0);
                        let math_clip = Bounds::new(
                            point(clip_left, preview_y - px(2.0)),
                            size(clip_w, preview_h),
                        );
                        for (pt, shaped, lh) in math_out.lines {
                            clipped_markers.push((
                                math_clip,
                                point(math_x + pt.x, preview_y + pt.y),
                                shaped,
                                lh,
                            ));
                        }
                        for mut q in math_out.quads {
                            q.bounds.origin.x += math_x;
                            q.bounds.origin.y += preview_y;
                            let clamped = q.bounds.intersect(&math_clip);
                            if clamped.size.width > px(0.0) && clamped.size.height > px(0.0) {
                                q.bounds = clamped;
                                quads.push(q);
                            }
                        }
                        block_h += px(math_out.height + 20.0);
                    }
                }
            }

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
                for level in 0..quote_depth {
                    quads.push(fill(
                        Bounds::new(
                            point(content_left + px(level as f32 * 12.0 + 2.0), bar_top),
                            size(px(3.0), (bar_bottom - bar_top).max(px(4.0))),
                        ),
                        theme.quote_bar,
                    ));
                }
            }
            if matches!(block.kind, BlockKind::FootnoteCont { .. }) {
                quads.push(fill(
                    Bounds::new(
                        point(content_left + px(12.0), block_top + px(2.0)),
                        size(px(2.0), (block_h - px(4.0)).max(px(4.0))),
                    ),
                    theme.border_idle,
                ));
            }
            if let Some(ck) = callout_kind {
                let accent_color = match ck {
                    CalloutKind::Note => theme.link_color,
                    CalloutKind::Tip => theme.accent,
                    CalloutKind::Important => theme.syntax.keyword,
                    CalloutKind::Warning => theme.syntax.number,
                    CalloutKind::Caution => theme.error_text,
                };
                let pad_top = if is_callout_first {
                    callout_header_h + 2.0
                } else {
                    0.0
                };
                let pad_bot = if is_callout_last { 6.0 } else { 0.0 };
                let r_top = if is_callout_first { 6.0 } else { 0.0 };
                let r_bot = if is_callout_last { 6.0 } else { 0.0 };
                let cb = Bounds::new(
                    point(content_left, block_top - px(pad_top)),
                    size(content_width, block_h + px(pad_top + pad_bot)),
                );
                code_bg_quads.push(quad(
                    cb,
                    Corners {
                        top_left: px(r_top),
                        top_right: px(r_top),
                        bottom_right: px(r_bot),
                        bottom_left: px(r_bot),
                    },
                    theme.surface_elevated,
                    gpui_kit::Edges::default(),
                    gpui_kit::transparent_black(),
                    gpui_kit::BorderStyle::Solid,
                ));
                quads.push(fill(
                    Bounds::new(cb.origin, size(px(3.0), cb.size.height)),
                    accent_color,
                ));
                if is_callout_first {
                    let tag_str = ck.tag();
                    let label_run = TextRun {
                        len: tag_str.len(),
                        font: Font {
                            weight: FontWeight::BOLD,
                            ..base_font.clone()
                        },
                        color: as_hsla(theme.text_primary),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(tag_str),
                        px(callout_label_sz),
                        &[label_run],
                        None,
                    );
                    markers.push((
                        point(
                            content_left + px(14.0),
                            block_top - px(callout_header_h - 2.0),
                        ),
                        shaped,
                        px(callout_label_sz + 4.0),
                    ));
                }
            }
            let mut card_bounds =
                Bounds::new(point(content_left, block_top), size(content_width, block_h));
            if is_card_block {
                let pad_top = if is_card_first { 6.0 } else { 0.0 };
                let pad_bot = if is_card_last { 6.0 } else { 0.0 };
                let r_top = if is_card_first { 6.0 } else { 0.0 };
                let r_bot = if is_card_last { 6.0 } else { 0.0 };
                card_bounds = Bounds::new(
                    point(content_left, block_top - px(pad_top)),
                    size(content_width, block_h + px(pad_top + pad_bot)),
                );
                let card_border = if theme.id.is_high_contrast() {
                    gpui_kit::Edges::all(px(1.0))
                } else {
                    gpui_kit::Edges::default()
                };
                code_bg_quads.push(quad(
                    card_bounds,
                    Corners {
                        top_left: px(r_top),
                        top_right: px(r_top),
                        bottom_right: px(r_bot),
                        bottom_left: px(r_bot),
                    },
                    theme.code_bg,
                    card_border,
                    theme.border_idle,
                    gpui_kit::BorderStyle::Solid,
                ));
                let badge_label: Option<&str> = if is_card_first {
                    if let Some(lang_opt) = code_lang {
                        lang_opt.as_deref()
                    } else if is_math_block {
                        Some("math")
                    } else if is_html_block {
                        Some("html")
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(lang_label) = badge_label {
                    let label_run = TextRun {
                        len: lang_label.len(),
                        font: mono_font.clone(),
                        color: as_hsla(theme.text_muted),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let badge_sz = (typo.font_size * 0.78).round().max(10.5);
                    let shaped = window.text_system().shape_line(
                        SharedString::from(lang_label.to_owned()),
                        px(badge_sz),
                        &[label_run],
                        None,
                    );
                    let lx = content_left + content_width - shaped.width - px(8.0);
                    markers.push((point(lx, block_top - px(1.0)), shaped, px(badge_sz + 4.0)));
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
                table_cells: Vec::new(),
                math_offset_map,
            };

            if show_caret && selection.is_collapsed() && selection.head.block == idx {
                quads.push(fill(
                    lob.caret_rect_for(selection.head.offset, caret_affinity),
                    theme.caret,
                ));
            }

            // Pass 1: paint inline `code_bg`, `highlight_bg`, and `InlineImage` chips as explicit
            // quads BEFORE selection quads so translucent `selection_bg` composites cleanly above.
            if !is_card_block
                && !is_placeholder
                && block_bounds.bottom() >= bounds.top()
                && block_bounds.top() <= bounds.bottom()
            {
                for span in &block.spans {
                    let bg_color = if span.marks.is_exclusive() {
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
                for img in &block.images {
                    for r in lob.span_rects(img.range.start, img.range.end) {
                        code_bg_quads.push(quad(
                            r,
                            Corners::all(px(3.0)),
                            theme.surface_elevated,
                            gpui_kit::Edges::all(px(1.0)),
                            theme.border_idle,
                            gpui_kit::BorderStyle::Solid,
                        ));
                    }
                }
            }
            if block.hard_break
                && !is_placeholder
                && block_bounds.bottom() >= bounds.top()
                && block_bounds.top() <= bounds.bottom()
            {
                let ret_glyph = "↵";
                let ret_run = TextRun {
                    len: ret_glyph.len(),
                    font: base_font.clone(),
                    color: as_hsla(theme.text_muted),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(
                    SharedString::from(ret_glyph),
                    px((typo.font_size * 0.80).round().max(10.0)),
                    &[ret_run],
                    None,
                );
                let end_rect =
                    lob.caret_rect_for(block.text.len(), scratchpad_core::LineAffinity::Downstream);
                markers.push((
                    point(end_rect.left() + px(3.0), end_rect.top()),
                    shaped,
                    px(line_h),
                ));
            }

            if !hide_raw_math_line && let Some(wrapped) = wrapped_opt {
                painted_lines.push(PaintedBlockLine {
                    origin: point(text_x, block_top),
                    line_height: px(line_h),
                    wrap_width: effective_wrap_width,
                    text_align: TextAlign::Left,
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
            for r in sel_rects {
                code_bg_quads.push(fill(r, theme.selection_bg));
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
            clipped_markers,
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

            for (clip, origin, shaped_marker, lh) in &prepaint.clipped_markers {
                let clipped = clip.intersect(&bounds);
                if clipped.size.width > px(0.0) && clipped.size.height > px(0.0) {
                    window.with_content_mask(Some(ContentMask { bounds: clipped }), |window| {
                        let _ =
                            shaped_marker.paint(*origin, *lh, TextAlign::Left, None, window, cx);
                    });
                }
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
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: clip_bounds,
                    }),
                    |window| {
                        let _ = line.wrapped.paint_background(
                            line.origin,
                            line.line_height,
                            line.text_align,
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
                            line.text_align,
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
