use super::SlotDocument;
use crate::model::{BlockKind, InlineMarks, clamp_to_grapheme_boundary, is_valid_footnote_id};

impl SlotDocument {
    /// Runtime invariant verification used by unit and property-based tests.
    pub fn assert_invariants(&self) {
        assert!(!self.blocks.is_empty(), "blocks must never be empty");
        let mut expected_words = 0usize;
        let mut expected_chars = 0usize;

        for (i, block) in self.blocks.iter().enumerate() {
            if block.kind == BlockKind::HorizontalRule {
                assert!(block.text.is_empty(), "HR block {i} must have empty text");
                assert!(block.spans.is_empty(), "HR block {i} must have no spans");
                assert!(
                    block.footnote_refs.is_empty(),
                    "HR block {i} must have no footnote refs"
                );
            }
            if matches!(block.kind, BlockKind::CodeBlock { .. }) {
                assert!(
                    block.spans.is_empty(),
                    "CodeBlock {i} must have no inline spans"
                );
                assert!(
                    block.footnote_refs.is_empty(),
                    "CodeBlock {i} must have no footnote refs"
                );
            }
            if let BlockKind::FootnoteDef { ref id } = block.kind {
                assert!(
                    is_valid_footnote_id(id),
                    "invalid FootnoteDef id {id:?} in block {i}"
                );
            }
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
                prev_fn_end = r.range.end;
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
                if span.marks.contains(InlineMarks::CODE) {
                    assert_eq!(span.marks, InlineMarks::CODE);
                    assert!(span.link.is_none());
                    assert!(
                        !block.has_footnote_ref_overlapping(span.range.clone()),
                        "CODE overlaps FootnoteRef in block {i}"
                    );
                }
                if span.link.is_some() {
                    assert!(
                        !block.has_footnote_ref_overlapping(span.range.clone()),
                        "Link overlaps FootnoteRef in block {i}"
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
                    .footnote_ref_containing_strict(pos.offset)
                    .is_none(),
                "selection offset inside atomic FootnoteRef"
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
