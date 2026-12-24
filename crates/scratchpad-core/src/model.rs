use serde::{Deserialize, Serialize};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_LIST_INDENT: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    BulletList { indent: u8 },
    NumberedList { indent: u8 },
    Checklist { indent: u8, checked: bool },
    Blockquote,
    DefinitionDesc,
    FootnoteDef { id: String },
    CodeBlock { language: Option<String> },
    HorizontalRule,
}

impl BlockKind {
    pub fn indent(&self) -> u8 {
        match *self {
            Self::BulletList { indent }
            | Self::NumberedList { indent }
            | Self::Checklist { indent, .. } => indent,
            _ => 0,
        }
    }

    pub fn is_list(&self) -> bool {
        matches!(
            self,
            Self::BulletList { .. } | Self::NumberedList { .. } | Self::Checklist { .. }
        )
    }

    pub fn continuation(&self) -> Self {
        match *self {
            Self::BulletList { indent } => Self::BulletList { indent },
            Self::NumberedList { indent } => Self::NumberedList { indent },
            Self::Checklist { indent, .. } => Self::Checklist {
                indent,
                checked: false,
            },
            Self::Blockquote => Self::Blockquote,
            Self::DefinitionDesc => Self::DefinitionDesc,
            Self::CodeBlock { ref language } => Self::CodeBlock {
                language: language.clone(),
            },
            Self::Paragraph
            | Self::Heading(_)
            | Self::HorizontalRule
            | Self::FootnoteDef { .. } => Self::Paragraph,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InlineMarks(u8);

impl InlineMarks {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const ITALIC: Self = Self(1 << 1);
    pub const STRIKETHROUGH: Self = Self(1 << 2);
    pub const CODE: Self = Self(1 << 3);
    pub const HIGHLIGHT: Self = Self(1 << 4);
    pub const SUBSCRIPT: Self = Self(1 << 5);
    pub const SUPERSCRIPT: Self = Self(1 << 6);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn toggle(self, other: Self) -> Self {
        if self.contains(other) {
            self.difference(other)
        } else {
            self.union(other)
        }
    }

    pub fn with_code_exclusivity(self) -> Self {
        if self.contains(Self::CODE) {
            Self::CODE
        } else {
            self
        }
    }

    /// Canonicalizes mutually exclusive `SUBSCRIPT`/`SUPERSCRIPT` bits within a single mark set.
    /// Deterministic tie-break: `SUBSCRIPT` wins over `SUPERSCRIPT`.
    pub fn with_script_exclusivity(self) -> Self {
        if self.contains(Self::SUBSCRIPT) && self.contains(Self::SUPERSCRIPT) {
            self.difference(Self::SUPERSCRIPT)
        } else {
            self
        }
    }

    /// Inserts `mark` while clearing mutually exclusive counterpart bits (`CODE` or `SUB`/`SUP`).
    pub fn insert_exclusive(self, mark: Self) -> Self {
        if mark == Self::CODE {
            Self::CODE
        } else if mark == Self::SUBSCRIPT {
            self.difference(Self::CODE)
                .difference(Self::SUPERSCRIPT)
                .union(Self::SUBSCRIPT)
        } else if mark == Self::SUPERSCRIPT {
            self.difference(Self::CODE)
                .difference(Self::SUBSCRIPT)
                .union(Self::SUPERSCRIPT)
        } else {
            self.difference(Self::CODE).union(mark)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineSpan {
    pub range: Range<usize>,
    pub marks: InlineMarks,
    pub link: Option<String>,
}

impl InlineSpan {
    pub fn is_unstyled(&self) -> bool {
        self.marks.is_empty() && self.link.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FootnoteRef {
    pub id: String,
    pub range: Range<usize>,
}

pub fn is_valid_footnote_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
    pub spans: Vec<InlineSpan>,
    #[serde(default)]
    pub footnote_refs: Vec<FootnoteRef>,
    pub word_count: usize,
    pub char_count: usize,
}

impl Block {
    pub fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        let mut block = Self {
            kind,
            text: text.into(),
            spans: Vec::new(),
            footnote_refs: Vec::new(),
            word_count: 0,
            char_count: 0,
        };
        if block.kind == BlockKind::HorizontalRule {
            block.text.clear();
        }
        block.recompute_counts();
        block
    }

    pub fn paragraph(text: impl Into<String>) -> Self {
        Self::new(BlockKind::Paragraph, text)
    }

    pub fn recompute_counts(&mut self) {
        self.word_count = self.text.split_whitespace().count();
        self.char_count = self.text.graphemes(true).count();
    }

    pub fn clear_content(&mut self) {
        self.text.clear();
        self.spans.clear();
        self.footnote_refs.clear();
    }

    /// Normalizes inline spans: clamps to valid char boundaries, enforces code exclusivity,
    /// removes empty/unstyled spans, sorts, resolves overlaps (later span wins on conflict),
    /// and coalesces adjacent spans with identical marks and link.
    pub fn normalize_spans(&mut self) {
        let len = self.text.len();
        if self.kind == BlockKind::HorizontalRule
            || matches!(self.kind, BlockKind::CodeBlock { .. })
            || len == 0
        {
            self.spans.clear();
            self.footnote_refs.clear();
            return;
        }

        let mut cleaned = Vec::with_capacity(self.spans.len());
        for mut span in self.spans.drain(..) {
            let start = floor_char_boundary(&self.text, span.range.start.min(len));
            let end = ceil_char_boundary(&self.text, span.range.end.min(len));
            if start >= end {
                continue;
            }
            span.range = start..end;
            span.marks = span.marks.with_code_exclusivity().with_script_exclusivity();
            if span.marks.contains(InlineMarks::CODE) {
                span.link = None;
            }
            if let Some(ref url) = span.link
                && url.is_empty()
            {
                span.link = None;
            }
            if !span.is_unstyled() {
                cleaned.push(span);
            }
        }

        if cleaned.is_empty() {
            return;
        }

        // O(S log S) event sweep-line with index-ordered BTreeSet so later spans win exactly.
        let mut events: Vec<(usize, bool, usize)> = Vec::with_capacity(cleaned.len() * 2);
        for (idx, span) in cleaned.iter().enumerate() {
            events.push((span.range.start, true, idx));
            events.push((span.range.end, false, idx));
        }
        events.sort_unstable_by_key(|&(pos, is_start, idx)| (pos, !is_start, idx));

        let mut active = std::collections::BTreeSet::<usize>::new();
        let mut merged: Vec<InlineSpan> = Vec::new();
        let mut ev_i = 0;
        while ev_i < events.len() {
            let seg_start = events[ev_i].0;
            while ev_i < events.len() && events[ev_i].0 == seg_start {
                let (_, is_start, idx) = events[ev_i];
                if is_start {
                    active.insert(idx);
                } else {
                    active.remove(&idx);
                }
                ev_i += 1;
            }
            let Some(&(seg_end, _, _)) = events.get(ev_i) else {
                break;
            };
            if active.is_empty() || seg_start >= seg_end {
                continue;
            }
            let mut marks = InlineMarks::NONE;
            let mut link: Option<String> = None;
            for &idx in &active {
                let sp = &cleaned[idx];
                // Later span wins for CODE and SUBSCRIPT/SUPERSCRIPT conflicts.
                if sp.marks.contains(InlineMarks::CODE) {
                    marks = InlineMarks::CODE;
                    link = None;
                } else {
                    marks = marks.difference(InlineMarks::CODE);
                    if sp.marks.contains(InlineMarks::SUBSCRIPT) {
                        marks = marks.difference(InlineMarks::SUPERSCRIPT);
                    } else if sp.marks.contains(InlineMarks::SUPERSCRIPT) {
                        marks = marks.difference(InlineMarks::SUBSCRIPT);
                    }
                    marks = marks.union(sp.marks);
                    if sp.link.is_some() {
                        link = sp.link.clone();
                    }
                }
            }
            marks = marks.with_code_exclusivity().with_script_exclusivity();
            if marks.contains(InlineMarks::CODE) {
                link = None;
            }
            if marks.is_empty() && link.is_none() {
                continue;
            }
            if let Some(last) = merged.last_mut()
                && last.range.end == seg_start
                && last.marks == marks
                && last.link == link
            {
                last.range.end = seg_end;
                continue;
            }
            merged.push(InlineSpan {
                range: seg_start..seg_end,
                marks,
                link,
            });
        }
        self.spans = merged;
    }

    pub fn marks_at(&self, offset: usize) -> InlineMarks {
        if self.spans.is_empty() {
            return InlineMarks::NONE;
        }
        // Prefer the span ending at `offset` (typing continuation) or containing `offset`.
        for span in &self.spans {
            if offset > span.range.start && offset <= span.range.end {
                return span.marks;
            }
        }
        if offset == 0
            && let Some(first) = self.spans.first()
            && first.range.start == 0
        {
            return first.marks;
        }
        InlineMarks::NONE
    }

    pub fn link_at(&self, offset: usize) -> Option<&str> {
        for span in &self.spans {
            if span.link.is_some() && offset >= span.range.start && offset <= span.range.end {
                return span.link.as_deref();
            }
        }
        None
    }

    pub fn footnote_ref_at(&self, offset: usize) -> Option<&str> {
        for r in &self.footnote_refs {
            if offset >= r.range.start && offset <= r.range.end {
                return Some(r.id.as_str());
            }
        }
        None
    }

    pub fn footnote_ref_containing_strict(&self, offset: usize) -> Option<&FootnoteRef> {
        self.footnote_refs
            .iter()
            .find(|r| offset > r.range.start && offset < r.range.end)
    }

    pub fn has_footnote_ref_overlapping(&self, range: Range<usize>) -> bool {
        self.footnote_refs
            .iter()
            .any(|r| r.range.start < range.end && r.range.end > range.start)
    }

    /// Snaps an offset strictly inside any atomic `FootnoteRef` out to its nearest boundary.
    pub fn snap_out_of_footnote_ref(&self, offset: usize) -> usize {
        if let Some(r) = self.footnote_ref_containing_strict(offset) {
            let d_start = offset - r.range.start;
            let d_end = r.range.end - offset;
            if d_start <= d_end {
                r.range.start
            } else {
                r.range.end
            }
        } else {
            offset
        }
    }

    /// Expands `range` to cover any atomic `FootnoteRef` that overlaps it (including a caret
    /// positioned strictly inside a ref).
    pub fn expand_range_for_footnote_refs(&self, range: Range<usize>) -> Range<usize> {
        let mut start = range.start;
        let mut end = range.end;
        for r in &self.footnote_refs {
            let overlaps = if start == end {
                start > r.range.start && start < r.range.end
            } else {
                r.range.start < end && r.range.end > start
            };
            if overlaps {
                start = start.min(r.range.start);
                end = end.max(r.range.end);
            }
        }
        start..end
    }

    /// Updates atomic `footnote_refs` when `range` is replaced with `inserted_len` bytes.
    /// Any ref overlapping `range` is removed atomically; subsequent refs shift by delta.
    pub fn update_footnote_refs_for_replace(&mut self, range: Range<usize>, inserted_len: usize) {
        if self.footnote_refs.is_empty() {
            return;
        }
        let old_len = range.end - range.start;
        let delta: isize = inserted_len as isize - old_len as isize;
        let mut next = Vec::with_capacity(self.footnote_refs.len());
        for r in self.footnote_refs.drain(..) {
            if r.range.end <= range.start {
                next.push(r);
            } else if r.range.start >= range.end {
                let s = (r.range.start as isize + delta) as usize;
                let e = (r.range.end as isize + delta) as usize;
                next.push(FootnoteRef {
                    id: r.id,
                    range: s..e,
                });
            }
            // Overlapping refs are dropped atomically.
        }
        self.footnote_refs = next;
    }

    pub fn slice_footnote_refs(&self, range: Range<usize>) -> Vec<FootnoteRef> {
        let mut out = Vec::new();
        for r in &self.footnote_refs {
            if r.range.start >= range.start && r.range.end <= range.end {
                out.push(FootnoteRef {
                    id: r.id.clone(),
                    range: (r.range.start - range.start)..(r.range.end - range.start),
                });
            }
        }
        out
    }

    /// Shifts and trims spans when replacing `range` with `inserted_len` bytes,
    /// optionally applying `insert_marks` / `insert_link` to the newly inserted range.
    pub fn update_spans_for_replace(
        &mut self,
        range: Range<usize>,
        inserted_len: usize,
        insert_marks: InlineMarks,
        insert_link: Option<String>,
    ) {
        let old_len = range.end - range.start;
        let delta: isize = inserted_len as isize - old_len as isize;
        let mut next = Vec::with_capacity(self.spans.len() + 2);

        for span in self.spans.drain(..) {
            if span.range.end <= range.start {
                next.push(span);
            } else if span.range.start >= range.end {
                let s = (span.range.start as isize + delta) as usize;
                let e = (span.range.end as isize + delta) as usize;
                next.push(InlineSpan {
                    range: s..e,
                    marks: span.marks,
                    link: span.link,
                });
            } else {
                // Left survivor
                if span.range.start < range.start {
                    next.push(InlineSpan {
                        range: span.range.start..range.start,
                        marks: span.marks,
                        link: span.link.clone(),
                    });
                }
                // Right survivor
                if span.range.end > range.end {
                    let s = range.start + inserted_len;
                    let e = (span.range.end as isize + delta) as usize;
                    next.push(InlineSpan {
                        range: s..e,
                        marks: span.marks,
                        link: span.link,
                    });
                }
            }
        }

        if inserted_len > 0 && (!insert_marks.is_empty() || insert_link.is_some()) {
            next.push(InlineSpan {
                range: range.start..(range.start + inserted_len),
                marks: insert_marks,
                link: insert_link,
            });
        }

        self.spans = next;
        self.normalize_spans();
    }

    pub fn slice_spans(&self, range: Range<usize>) -> Vec<InlineSpan> {
        let mut out = Vec::new();
        for span in &self.spans {
            let s = span.range.start.max(range.start);
            let e = span.range.end.min(range.end);
            if s < e {
                out.push(InlineSpan {
                    range: (s - range.start)..(e - range.start),
                    marks: span.marks,
                    link: span.link.clone(),
                });
            }
        }
        out
    }

    pub fn append_from(&mut self, other: &Block) {
        let base = self.text.len();
        self.text.push_str(&other.text);
        for span in &other.spans {
            self.spans.push(InlineSpan {
                range: (span.range.start + base)..(span.range.end + base),
                marks: span.marks,
                link: span.link.clone(),
            });
        }
        for r in &other.footnote_refs {
            self.footnote_refs.push(FootnoteRef {
                id: r.id.clone(),
                range: (r.range.start + base)..(r.range.end + base),
            });
        }
        self.normalize_spans();
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Position {
    pub block: usize,
    pub offset: usize,
}

impl Position {
    pub const fn new(block: usize, offset: usize) -> Self {
        Self { block, offset }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    pub const fn collapsed(pos: Position) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }

    pub fn ordered(&self) -> (Position, Position) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

pub fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

pub fn clamp_to_grapheme_boundary(s: &str, offset: usize) -> usize {
    if offset == 0 || s.is_empty() {
        return 0;
    }
    if offset >= s.len() {
        return s.len();
    }
    let mut prev = 0;
    for (idx, _) in s.grapheme_indices(true) {
        if idx == offset {
            return offset;
        }
        if idx > offset {
            return prev;
        }
        prev = idx;
    }
    prev
}

pub fn prev_grapheme_boundary(s: &str, offset: usize) -> usize {
    let clamped = clamp_to_grapheme_boundary(s, offset);
    if clamped == 0 {
        return 0;
    }
    let mut prev = 0;
    for (idx, _) in s.grapheme_indices(true) {
        if idx >= clamped {
            return prev;
        }
        prev = idx;
    }
    prev
}

pub fn next_grapheme_boundary(s: &str, offset: usize) -> usize {
    let clamped = clamp_to_grapheme_boundary(s, offset);
    if clamped >= s.len() {
        return s.len();
    }
    for (idx, g) in s.grapheme_indices(true) {
        if idx == clamped {
            return idx + g.len();
        }
    }
    s.len()
}

pub fn prev_word_boundary(s: &str, offset: usize) -> usize {
    let clamped = clamp_to_grapheme_boundary(s, offset);
    if clamped == 0 {
        return 0;
    }
    let mut prev_non_ws_start = None;
    for (idx, part) in s.split_word_bound_indices() {
        if idx >= clamped {
            break;
        }
        let seg_end = (idx + part.len()).min(clamped);
        let slice = &s[idx..seg_end];
        if !slice.chars().all(char::is_whitespace) {
            prev_non_ws_start = Some(idx);
        }
    }
    prev_non_ws_start
        .map(|i| clamp_to_grapheme_boundary(s, i))
        .unwrap_or(0)
}

pub fn next_word_boundary(s: &str, offset: usize) -> usize {
    let clamped = clamp_to_grapheme_boundary(s, offset);
    if clamped >= s.len() {
        return s.len();
    }
    for (idx, part) in s.split_word_bound_indices() {
        let end = idx + part.len();
        if end <= clamped {
            continue;
        }
        let start = idx.max(clamped);
        let slice = &s[start..end];
        if !slice.chars().all(char::is_whitespace) {
            return clamp_to_grapheme_boundary(s, end);
        }
    }
    s.len()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SegmentClass {
    Word,
    Whitespace,
    Punct,
}

fn classify_word_segment(seg: &str) -> SegmentClass {
    if seg.chars().all(char::is_whitespace) {
        SegmentClass::Whitespace
    } else if seg.chars().any(|c| c.is_alphanumeric() || c == '_') {
        SegmentClass::Word
    } else {
        SegmentClass::Punct
    }
}

/// Returns the `(start, end)` byte range of the double-click unit at `offset`.
/// Uses full-string UAX #29 segmentation, groups contiguous whitespace/punctuation runs,
/// and prefers an adjacent word when `offset` sits on a word boundary.
pub fn word_range_at(s: &str, offset: usize) -> (usize, usize) {
    if s.is_empty() {
        return (0, 0);
    }
    let clamped = clamp_to_grapheme_boundary(s, offset);
    let mut runs: Vec<(usize, usize, SegmentClass)> = Vec::new();
    for (idx, part) in s.split_word_bound_indices() {
        let end = idx + part.len();
        let class = classify_word_segment(part);
        if let Some(last) = runs.last_mut()
            && last.2 == class
            && class != SegmentClass::Word
        {
            last.1 = end;
        } else {
            runs.push((idx, end, class));
        }
    }
    if runs.is_empty() {
        return (0, s.len());
    }
    // Prefer a word run when clicking exactly on its leading or trailing edge.
    let chosen = if clamped == s.len() {
        runs.last().copied().unwrap()
    } else if let Some(word_run) = runs
        .iter()
        .copied()
        .find(|&(lo, hi, class)| class == SegmentClass::Word && clamped >= lo && clamped <= hi)
    {
        word_run
    } else {
        runs.iter()
            .copied()
            .find(|&(lo, hi, _)| clamped >= lo && clamped < hi)
            .unwrap_or_else(|| runs.last().copied().unwrap())
    };
    (
        clamp_to_grapheme_boundary(s, chosen.0),
        clamp_to_grapheme_boundary(s, chosen.1),
    )
}

pub fn utf8_to_utf16(s: &str, utf8_offset: usize) -> usize {
    let clamped = floor_char_boundary(s, utf8_offset);
    s[..clamped].encode_utf16().count()
}

pub fn utf16_to_utf8(s: &str, utf16_offset: usize) -> usize {
    let mut u16_pos = 0;
    for (byte_idx, ch) in s.char_indices() {
        if u16_pos >= utf16_offset {
            return byte_idx;
        }
        u16_pos += ch.len_utf16();
    }
    s.len()
}
