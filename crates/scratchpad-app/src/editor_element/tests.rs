use super::layout::{EditorLayoutSnapshot, LaidOutBlock, build_visual_rows};
use super::runs::{block_metrics, build_block_runs, is_definition_term};
use super::{EditorTypography, MIN_WRAP_WIDTH, to_gpui_cursor};
use crate::theme::{Theme, as_hsla};
use gpui_kit::{
    Bounds, CursorStyle, Font, FontStyle, FontWeight, GlyphId, LineLayout, ShapedGlyph,
    ShapedGlyphs, ShapedRun, SharedString, WrapBoundary, WrappedLineLayout, point, px, size,
};
use scratchpad_core::{
    Block, BlockKind, EditorHitRegion, InlineMarks, LineAffinity, MatchSpan, Position,
};
use scratchpad_storage::AppSettings;
use std::sync::Arc;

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
        table_cells: Vec::new(),
        math_offset_map: Vec::new(),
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
        let block = synthetic_wrapped_block(0, 200, &positions, &wraps, wrap_w, (20.0, 14.0), 22.0);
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
    let (below_left, below_aff) = snap.hit_test_position_with_affinity(point(px(5.0), px(180.0)));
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

    let (r_fn, _, _) = snap.classify_point(point(px(40.0), px(18.0)), true, |_| true, |_| false);
    assert_eq!(r_fn, EditorHitRegion::FootnoteRef { block: 0 });
    assert_eq!(to_gpui_cursor(r_fn.cursor()), CursorStyle::PointingHand);

    let (r_link, _, _) = snap.classify_point(point(px(40.0), px(18.0)), true, |_| false, |_| true);
    assert_eq!(r_link, EditorHitRegion::Link { block: 0 });
    assert_eq!(to_gpui_cursor(r_link.cursor()), CursorStyle::PointingHand);

    // Ctrl in right margin past glyphs must NOT classify as Link.
    let (r_margin, _, _) =
        snap.classify_point(point(px(250.0), px(18.0)), true, |_| false, |_| true);
    assert_eq!(r_margin, EditorHitRegion::GutterOrMargin);
    assert_eq!(to_gpui_cursor(r_margin.cursor()), CursorStyle::IBeam);

    let (r_cb, _, _) = snap.classify_point(point(px(10.0), px(18.0)), false, |_| false, |_| false);
    assert_eq!(r_cb, EditorHitRegion::Checkbox { block: 0 });
    assert_eq!(to_gpui_cursor(r_cb.cursor()), CursorStyle::PointingHand);

    let (r_code, _, _) =
        snap.classify_point(point(px(40.0), px(58.0)), false, |_| false, |_| false);
    assert_eq!(r_code, EditorHitRegion::CodeText);
    assert_eq!(to_gpui_cursor(r_code.cursor()), CursorStyle::IBeam);

    let (r_hr, _, _) = snap.classify_point(point(px(40.0), px(98.0)), false, |_| false, |_| false);
    assert_eq!(r_hr, EditorHitRegion::HorizontalRule { block: 2 });
    assert_eq!(to_gpui_cursor(r_hr.cursor()), CursorStyle::Arrow);

    let (r_sb, _, _) = snap.classify_point(point(px(395.0), px(20.0)), false, |_| false, |_| false);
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
        scratchpad_core::InlineSpan::new(
            0..2,
            InlineMarks::HIGHLIGHT,
            Some("https://example.com".to_owned()),
        ),
        scratchpad_core::InlineSpan::new(3..5, InlineMarks::CODE, None),
        scratchpad_core::InlineSpan::new(
            6..8,
            InlineMarks::NONE,
            Some("https://example.com".to_owned()),
        ),
        scratchpad_core::InlineSpan::new(9..11, InlineMarks::SUBSCRIPT, None),
        scratchpad_core::InlineSpan::new(12..14, InlineMarks::SUPERSCRIPT, None),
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
    hl_only.spans = vec![scratchpad_core::InlineSpan::new(
        0..2,
        InlineMarks::HIGHLIGHT,
        Some("https://example.com".to_owned()),
    )];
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
    checked_hl.spans = vec![scratchpad_core::InlineSpan::new(
        0..2,
        InlineMarks::HIGHLIGHT,
        None,
    )];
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
    let (_, _, _, _, desc_weight, desc_gutter) = block_metrics(&BlockKind::DefinitionDesc, &typo);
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
        snap.link_at_point(point(px(40.0), px(18.0)), |_| Some("https://example.com")),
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

#[test]
fn section5_metrics_and_inline_runs_for_h4_h6_callout_math_html_table_image() {
    use scratchpad_core::{CalloutKind, InlineImage, TableAlign};

    let typo = EditorTypography::from(&AppSettings::default());
    let (h1_sz, ..) = block_metrics(&BlockKind::Heading(1), &typo);
    let (h4_sz, ..) = block_metrics(&BlockKind::Heading(4), &typo);
    let (h5_sz, ..) = block_metrics(&BlockKind::Heading(5), &typo);
    let (h6_sz, ..) = block_metrics(&BlockKind::Heading(6), &typo);
    assert!(h1_sz > h4_sz && h4_sz > h5_sz && h5_sz > h6_sz);

    let (_, _, _, _, _, bq1_g) = block_metrics(&BlockKind::Blockquote { depth: 1 }, &typo);
    let (_, _, _, _, _, bq3_g) = block_metrics(&BlockKind::Blockquote { depth: 3 }, &typo);
    assert!(bq3_g > bq1_g);

    let (_, _, _, _, tbl_hdr_w, _) = block_metrics(
        &BlockKind::TableRow {
            is_header: true,
            alignments: vec![TableAlign::Left, TableAlign::Right],
        },
        &typo,
    );
    let (_, _, _, _, tbl_body_w, _) = block_metrics(
        &BlockKind::TableRow {
            is_header: false,
            alignments: vec![TableAlign::Left, TableAlign::Right],
        },
        &typo,
    );
    assert!(tbl_hdr_w.0 > tbl_body_w.0);

    let theme = Theme::dark();
    let base_font = Font {
        family: SharedString::from("Segoe UI"),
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

    let mut p = Block::paragraph("x^2 <b> [img: a]");
    p.spans = vec![
        scratchpad_core::InlineSpan::new(0..3, InlineMarks::MATH, None),
        scratchpad_core::InlineSpan::new(4..7, InlineMarks::RAW_HTML, None),
    ];
    p.images = vec![InlineImage {
        alt: "a".to_owned(),
        url: "https://example.com/a.png".to_owned(),
        title: None,
        range: 8..16,
    }];
    let (_, runs) = build_block_runs(
        &p,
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
    assert_eq!(runs[0].font.family, mono_font.family);
    assert_eq!(runs[0].font.style, FontStyle::Italic);
    assert_eq!(runs[2].color, as_hsla(theme.text_muted));
    assert_eq!(runs[4].color, as_hsla(theme.link_color));

    let callout_blk = Block::new(
        BlockKind::Callout {
            kind: CalloutKind::Note,
        },
        "info",
    );
    let (_, c_runs) = build_block_runs(
        &callout_blk,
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
    assert_eq!(c_runs[0].color, as_hsla(theme.text_primary));
}

#[test]
fn inline_math_remap_preserves_adjacent_styled_span_utf8_boundaries() {
    let mut block = Block::paragraph("x_1bold");
    block.spans = vec![
        scratchpad_core::InlineSpan::new(0..3, InlineMarks::MATH, None),
        scratchpad_core::InlineSpan::new(3..7, InlineMarks::BOLD, None),
    ];
    let (rendered, map) =
        super::runs::render_block_inline_math(&block).expect("math block renders");
    // "x_1" (3 bytes) -> "x₁" (4 bytes), so BOLD must shift to 4..8 without slicing inside '₁'.
    assert_eq!(rendered.text, "x₁bold");
    assert_eq!(rendered.spans.len(), 2);
    assert_eq!(rendered.spans[0].range, 0..4);
    assert_eq!(rendered.spans[1].range, 4..8);
    assert!(
        rendered
            .text
            .is_char_boundary(rendered.spans[1].range.start)
    );
    assert_eq!(map, vec![(0..3, 0..4)]);
}
