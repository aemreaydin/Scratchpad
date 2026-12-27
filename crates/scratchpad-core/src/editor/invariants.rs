use super::SlotDocument;
use crate::markdown::emoji_glyph;
use crate::model::{
    BlockKind, InlineImage, InlineMarks, MAX_LIST_INDENT, clamp_to_grapheme_boundary,
    is_valid_footnote_id,
};

impl SlotDocument {
    /// Runtime invariant verification used by unit and property-based tests.
    pub fn assert_invariants(&self) {
        assert!(!self.blocks.is_empty(), "blocks must never be empty");
        let mut expected_words = 0usize;
        let mut expected_chars = 0usize;

        for (i, block) in self.blocks.iter().enumerate() {
            match &block.kind {
                BlockKind::Heading(lvl) => {
                    assert!(
                        (1..=6).contains(lvl),
                        "Heading level OOB {lvl} in block {i}"
                    );
                }
                BlockKind::BulletList { indent }
                | BlockKind::NumberedList { indent }
                | BlockKind::Checklist { indent, .. } => {
                    assert!(
                        *indent <= MAX_LIST_INDENT,
                        "List indent OOB {indent} in block {i}"
                    );
                }
                BlockKind::Blockquote { depth } => {
                    assert!(
                        (1..=crate::MAX_BLOCKQUOTE_DEPTH).contains(depth),
                        "Blockquote depth OOB {depth} in block {i}"
                    );
                }
                BlockKind::HorizontalRule => {
                    assert!(block.text.is_empty(), "HR block {i} must have empty text");
                }
                BlockKind::FootnoteDef { id } => {
                    assert!(
                        is_valid_footnote_id(id),
                        "invalid FootnoteDef id {id:?} in block {i}"
                    );
                }
                BlockKind::FootnoteCont { id } => {
                    assert!(
                        is_valid_footnote_id(id),
                        "invalid FootnoteCont id {id:?} in block {i}"
                    );
                    let valid_prev = i > 0
                        && (matches!(&self.blocks[i - 1].kind, BlockKind::FootnoteDef { id: p } | BlockKind::FootnoteCont { id: p } if p == id)
                            || (self.blocks[i - 1].kind == BlockKind::Paragraph
                                && self.blocks[i - 1].text.is_empty()
                                && i >= 2
                                && matches!(&self.blocks[i - 2].kind, BlockKind::FootnoteDef { id: p } | BlockKind::FootnoteCont { id: p } if p == id)));
                    assert!(valid_prev, "orphan FootnoteCont {id:?} in block {i}");
                }
                BlockKind::TableRow {
                    is_header,
                    alignments,
                } => {
                    assert!(
                        !alignments.is_empty() && alignments.len() <= crate::MAX_TABLE_COLS,
                        "TableRow col count OOB in block {i}"
                    );
                    let tab_count = block.text.bytes().filter(|&b| b == b'\t').count();
                    assert_eq!(
                        tab_count + 1,
                        alignments.len(),
                        "TableRow tab count mismatch in block {i}"
                    );
                    if !*is_header {
                        assert!(
                            i > 0
                                && matches!(
                                    &self.blocks[i - 1].kind,
                                    BlockKind::TableRow { alignments: prev_a, .. } if prev_a.len() == alignments.len()
                                ),
                            "TableRow body without matching preceding TableRow in block {i}"
                        );
                    }
                }
                _ => {}
            }

            if block.kind.is_raw_text() {
                assert!(
                    block.spans.is_empty(),
                    "raw-text block {i} ({:?}) must have no inline spans",
                    block.kind
                );
                assert!(
                    block.footnote_refs.is_empty(),
                    "raw-text block {i} ({:?}) must have no footnote refs",
                    block.kind
                );
                assert!(
                    block.images.is_empty(),
                    "raw-text block {i} ({:?}) must have no images",
                    block.kind
                );
                assert!(
                    block.emojis.is_empty(),
                    "raw-text block {i} ({:?}) must have no emojis",
                    block.kind
                );
            }
            if block.hard_break {
                assert!(
                    block.kind.allows_hard_break() && !block.text.is_empty(),
                    "invalid hard_break in block {i} ({:?})",
                    block.kind
                );
            }

            // Collect all atomic ranges to check mutual disjointness.
            let mut all_atoms: Vec<(usize, usize)> = Vec::with_capacity(
                block.footnote_refs.len() + block.images.len() + block.emojis.len(),
            );

            let mut prev_fn_end = 0usize;
            for r in &block.footnote_refs {
                assert!(
                    is_valid_footnote_id(&r.id),
                    "invalid FootnoteRef id {:?} in block {i}",
                    r.id
                );
                assert!(
                    r.range.start < r.range.end && r.range.end <= block.text.len(),
                    "footnote ref range OOB in block {i}"
                );
                assert!(
                    block.text.is_char_boundary(r.range.start)
                        && block.text.is_char_boundary(r.range.end),
                    "footnote ref not on UTF-8 boundary in block {i}"
                );
                assert!(
                    r.range.start >= prev_fn_end,
                    "overlapping/unsorted footnote refs in block {i}"
                );
                assert_eq!(
                    &block.text[r.range.clone()],
                    format!("[{}]", r.id),
                    "footnote ref text mismatch in block {i}"
                );
                if matches!(block.kind, BlockKind::TableRow { .. }) {
                    assert!(
                        !block.text[r.range.clone()].contains('\t'),
                        "footnote ref crosses tab in TableRow block {i}"
                    );
                }
                all_atoms.push((r.range.start, r.range.end));
                prev_fn_end = r.range.end;
            }

            let mut prev_img_end = 0usize;
            for img in &block.images {
                assert!(
                    img.range.start < img.range.end && img.range.end <= block.text.len(),
                    "image range OOB in block {i}"
                );
                assert!(
                    block.text.is_char_boundary(img.range.start)
                        && block.text.is_char_boundary(img.range.end),
                    "image not on UTF-8 boundary in block {i}"
                );
                assert!(
                    img.range.start >= prev_img_end,
                    "overlapping/unsorted images in block {i}"
                );
                assert_eq!(
                    &block.text[img.range.clone()],
                    InlineImage::display_text(&img.alt),
                    "image display text mismatch in block {i}"
                );
                assert!(
                    !img.alt.contains('\t') && !img.alt.contains('\n') && !img.alt.contains('\r'),
                    "image alt contains control whitespace in block {i}"
                );
                all_atoms.push((img.range.start, img.range.end));
                prev_img_end = img.range.end;
            }

            let mut prev_em_end = 0usize;
            for em in &block.emojis {
                assert!(
                    em.range.start < em.range.end && em.range.end <= block.text.len(),
                    "emoji range OOB in block {i}"
                );
                assert!(
                    block.text.is_char_boundary(em.range.start)
                        && block.text.is_char_boundary(em.range.end),
                    "emoji not on UTF-8 boundary in block {i}"
                );
                assert!(
                    em.range.start >= prev_em_end,
                    "overlapping/unsorted emojis in block {i}"
                );
                let expected_glyph = emoji_glyph(&em.shortcode).unwrap_or_else(|| {
                    panic!("unknown emoji shortcode {:?} in block {i}", em.shortcode)
                });
                assert_eq!(
                    &block.text[em.range.clone()],
                    expected_glyph,
                    "emoji glyph mismatch in block {i}"
                );
                all_atoms.push((em.range.start, em.range.end));
                prev_em_end = em.range.end;
            }

            all_atoms.sort_unstable_by_key(|&(s, _)| s);
            for pair in all_atoms.windows(2) {
                assert!(
                    pair[0].1 <= pair[1].0,
                    "overlapping atomic inline objects in block {i}: {:?} vs {:?}",
                    pair[0],
                    pair[1]
                );
            }

            let mut prev_end = 0usize;
            for span in &block.spans {
                assert!(span.range.start < span.range.end, "empty span in block {i}");
                assert!(span.range.end <= block.text.len(), "span OOB in block {i}");
                assert!(
                    block.text.is_char_boundary(span.range.start)
                        && block.text.is_char_boundary(span.range.end),
                    "span not on UTF-8 char boundary in block {i}"
                );
                assert!(
                    span.range.start >= prev_end,
                    "overlapping/unsorted spans in block {i}"
                );
                assert!(!span.is_unstyled(), "unstyled span in block {i}");
                if matches!(block.kind, BlockKind::TableRow { .. }) {
                    assert!(
                        !block.text[span.range.clone()].contains('\t'),
                        "span crosses tab in TableRow block {i}"
                    );
                }
                if span.marks.is_exclusive() {
                    assert_eq!(span.marks, span.marks.with_exclusivity());
                    assert!(span.link.is_none());
                    assert!(span.link_ref.is_none());
                    assert!(
                        !block.has_atomic_range_overlapping(span.range.clone()),
                        "exclusive mark overlaps atomic range in block {i}"
                    );
                }
                if span.link.is_some() {
                    assert!(
                        !block.has_footnote_ref_overlapping(span.range.clone()),
                        "Link overlaps FootnoteRef in block {i}"
                    );
                    assert!(
                        !block.has_image_overlapping(span.range.clone()),
                        "Link overlaps InlineImage in block {i}"
                    );
                } else {
                    assert!(
                        span.link_ref.is_none(),
                        "link_ref set without link in block {i}"
                    );
                }
                assert!(
                    !(span.marks.contains(InlineMarks::SUBSCRIPT)
                        && span.marks.contains(InlineMarks::SUPERSCRIPT)),
                    "mutually exclusive sub/sup marks both set in block {i}"
                );
                prev_end = span.range.end;
            }
            let w = block.text.split_whitespace().count();
            let c = unicode_segmentation::UnicodeSegmentation::graphemes(block.text.as_str(), true)
                .count();
            assert_eq!(block.word_count, w, "word count drift in block {i}");
            assert_eq!(block.char_count, c, "char count drift in block {i}");
            expected_words += w;
            expected_chars += c;
        }
        assert_eq!(self.total_words, expected_words, "total_words drift");
        assert_eq!(self.total_chars, expected_chars, "total_chars drift");

        for pos in [self.selection.anchor, self.selection.head] {
            assert!(pos.block < self.blocks.len(), "selection block OOB");
            assert!(
                pos.offset <= self.blocks[pos.block].text.len(),
                "selection offset OOB"
            );
            assert_eq!(
                clamp_to_grapheme_boundary(&self.blocks[pos.block].text, pos.offset),
                pos.offset,
                "selection offset not on grapheme boundary"
            );
            assert!(
                self.blocks[pos.block]
                    .atomic_range_containing_strict(pos.offset)
                    .is_none(),
                "selection offset inside atomic inline range"
            );
        }
        if let Some((b_idx, ref mr)) = self.marked_range {
            assert!(b_idx < self.blocks.len(), "marked_range block OOB");
            let text = &self.blocks[b_idx].text;
            assert!(
                mr.start <= mr.end && mr.end <= text.len(),
                "marked_range OOB"
            );
            assert!(
                text.is_char_boundary(mr.start) && text.is_char_boundary(mr.end),
                "marked_range not on UTF-8 char boundary"
            );
        }
    }
}
