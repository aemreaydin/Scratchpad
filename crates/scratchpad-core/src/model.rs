use serde::{Deserialize, Serialize};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_LIST_INDENT: u8 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableAlign {
    #[default]
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("NOTE") {
            Some(Self::Note)
        } else if s.eq_ignore_ascii_case("TIP") {
            Some(Self::Tip)
        } else if s.eq_ignore_ascii_case("IMPORTANT") {
            Some(Self::Important)
        } else if s.eq_ignore_ascii_case("WARNING") {
            Some(Self::Warning)
        } else if s.eq_ignore_ascii_case("CAUTION") {
            Some(Self::Caution)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    BulletList {
        indent: u8,
    },
    NumberedList {
        indent: u8,
    },
    Checklist {
        indent: u8,
        checked: bool,
    },
    Blockquote {
        depth: u8,
    },
    Callout {
        kind: CalloutKind,
    },
    DefinitionDesc,
    FootnoteDef {
        id: String,
    },
    FootnoteCont {
        id: String,
    },
    CodeBlock {
        language: Option<String>,
    },
    MathBlock,
    HtmlBlock,
    TableRow {
        is_header: bool,
        alignments: Vec<TableAlign>,
    },
    LinkRefDef {
        label: String,
        title: Option<String>,
    },
    HorizontalRule,
}

impl BlockKind {
    pub fn blockquote(depth: u8) -> Self {
        Self::Blockquote {
            depth: depth.clamp(1, crate::MAX_BLOCKQUOTE_DEPTH),
        }
    }

    pub fn heading(level: u8) -> Self {
        Self::Heading(level.clamp(1, 6))
    }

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

    /// Blocks whose `text` is literal/non-inline (no spans, atomic inline objects, or hard breaks).
    pub fn is_raw_text(&self) -> bool {
        matches!(
            self,
            Self::HorizontalRule
                | Self::CodeBlock { .. }
                | Self::MathBlock
                | Self::HtmlBlock
                | Self::LinkRefDef { .. }
        )
    }

    /// Blocks that support trailing two-space hard line breaks.
    pub fn allows_hard_break(&self) -> bool {
        matches!(
            self,
            Self::Paragraph
                | Self::BulletList { .. }
                | Self::NumberedList { .. }
                | Self::Checklist { .. }
                | Self::Blockquote { .. }
                | Self::Callout { .. }
                | Self::DefinitionDesc
                | Self::FootnoteDef { .. }
                | Self::FootnoteCont { .. }
        )
    }

    pub fn continuation(&self) -> Self {
        match self {
            Self::BulletList { indent } => Self::BulletList { indent: *indent },
            Self::NumberedList { indent } => Self::NumberedList { indent: *indent },
            Self::Checklist { indent, .. } => Self::Checklist {
                indent: *indent,
                checked: false,
            },
            Self::Blockquote { depth } => Self::Blockquote { depth: *depth },
            Self::Callout { kind } => Self::Callout { kind: *kind },
            Self::DefinitionDesc => Self::DefinitionDesc,
            Self::FootnoteCont { id } => Self::FootnoteCont { id: id.clone() },
            Self::CodeBlock { language } => Self::CodeBlock {
                language: language.clone(),
            },
            Self::MathBlock => Self::MathBlock,
            Self::HtmlBlock => Self::HtmlBlock,
            Self::TableRow { alignments, .. } => Self::TableRow {
                is_header: false,
                alignments: alignments.clone(),
            },
            Self::Paragraph
            | Self::Heading(_)
            | Self::HorizontalRule
            | Self::FootnoteDef { .. }
            | Self::LinkRefDef { .. } => Self::Paragraph,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InlineMarks(u16);

impl InlineMarks {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const ITALIC: Self = Self(1 << 1);
    pub const STRIKETHROUGH: Self = Self(1 << 2);
    pub const CODE: Self = Self(1 << 3);
    pub const HIGHLIGHT: Self = Self(1 << 4);
    pub const SUBSCRIPT: Self = Self(1 << 5);
    pub const SUPERSCRIPT: Self = Self(1 << 6);
    pub const MATH: Self = Self(1 << 7);
    pub const RAW_HTML: Self = Self(1 << 8);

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

    pub const fn is_exclusive(self) -> bool {
        self.contains(Self::CODE) || self.contains(Self::MATH) || self.contains(Self::RAW_HTML)
    }

    /// Canonicalizes mutually exclusive raw-inline marks (`CODE` > `MATH` > `RAW_HTML`).
    pub fn with_exclusivity(self) -> Self {
        if self.contains(Self::CODE) {
            Self::CODE
        } else if self.contains(Self::MATH) {
            Self::MATH
        } else if self.contains(Self::RAW_HTML) {
            Self::RAW_HTML
        } else {
            self
        }
    }

    pub fn with_code_exclusivity(self) -> Self {
        self.with_exclusivity()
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

    /// Inserts `mark` while clearing mutually exclusive counterpart bits (`CODE`/`MATH`/`RAW_HTML` or `SUB`/`SUP`).
    pub fn insert_exclusive(self, mark: Self) -> Self {
        if mark == Self::CODE {
            Self::CODE
        } else if mark == Self::MATH {
            Self::MATH
        } else if mark == Self::RAW_HTML {
            Self::RAW_HTML
        } else {
            let base = self
                .difference(Self::CODE)
                .difference(Self::MATH)
                .difference(Self::RAW_HTML);
            if mark == Self::SUBSCRIPT {
                base.difference(Self::SUPERSCRIPT).union(Self::SUBSCRIPT)
            } else if mark == Self::SUPERSCRIPT {
                base.difference(Self::SUBSCRIPT).union(Self::SUPERSCRIPT)
            } else {
                base.union(mark)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineSpan {
    pub range: Range<usize>,
    pub marks: InlineMarks,
    pub link: Option<String>,
    #[serde(default)]
    pub link_ref: Option<String>,
}

impl InlineSpan {
    pub fn new(range: Range<usize>, marks: InlineMarks, link: Option<String>) -> Self {
        Self {
            range,
            marks,
            link,
            link_ref: None,
        }
    }

    pub fn is_unstyled(&self) -> bool {
        self.marks.is_empty() && self.link.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FootnoteRef {
    pub id: String,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineImage {
    pub alt: String,
    pub url: String,
    pub title: Option<String>,
    pub range: Range<usize>,
}

impl InlineImage {
    pub fn sanitize_alt(raw: &str) -> String {
        raw.chars()
            .map(|c| {
                if matches!(c, '\t' | '\r' | '\n') {
                    ' '
                } else {
                    c
                }
            })
            .collect()
    }

    pub fn display_text(alt: &str) -> String {
        if alt.is_empty() {
            "[image]".to_owned()
        } else {
            format!("[img: {alt}]")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineEmoji {
    pub shortcode: String,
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
    #[serde(default)]
    pub images: Vec<InlineImage>,
    #[serde(default)]
    pub emojis: Vec<InlineEmoji>,
    #[serde(default)]
    pub hard_break: bool,
    pub word_count: usize,
    pub char_count: usize,
}

impl Block {
    pub fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        let mut kind = kind;
        let mut text = text.into();
        match &mut kind {
            BlockKind::Heading(lvl) => *lvl = (*lvl).clamp(1, 6),
            BlockKind::BulletList { indent }
            | BlockKind::NumberedList { indent }
            | BlockKind::Checklist { indent, .. } => *indent = (*indent).min(MAX_LIST_INDENT),
            BlockKind::Blockquote { depth } => {
                *depth = (*depth).clamp(1, crate::MAX_BLOCKQUOTE_DEPTH)
            }
            BlockKind::HorizontalRule => text.clear(),
            BlockKind::TableRow { alignments, .. } => {
                if alignments.is_empty() {
                    alignments.push(TableAlign::None);
                } else if alignments.len() > crate::MAX_TABLE_COLS {
                    alignments.truncate(crate::MAX_TABLE_COLS);
                }
                let expected_tabs = alignments.len() - 1;
                let mut clean = String::with_capacity(text.len() + expected_tabs);
                let mut tabs_seen = 0usize;
                for ch in text.chars() {
                    match ch {
                        '\t' => {
                            if tabs_seen < expected_tabs {
                                clean.push('\t');
                                tabs_seen += 1;
                            } else {
                                clean.push(' ');
                            }
                        }
                        '\r' | '\n' => clean.push(' '),
                        _ => clean.push(ch),
                    }
                }
                while tabs_seen < expected_tabs {
                    clean.push('\t');
                    tabs_seen += 1;
                }
                text = clean;
            }
            _ => {}
        }
        let mut block = Self {
            kind,
            text,
            spans: Vec::new(),
            footnote_refs: Vec::new(),
            images: Vec::new(),
            emojis: Vec::new(),
            hard_break: false,
            word_count: 0,
            char_count: 0,
        };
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
        if let BlockKind::TableRow { ref alignments, .. } = self.kind {
            self.text = "\t".repeat(alignments.len().saturating_sub(1));
        } else {
            self.text.clear();
        }
        self.spans.clear();
        self.footnote_refs.clear();
        self.images.clear();
        self.emojis.clear();
        self.hard_break = false;
    }

    /// Normalizes inline spans: clamps to valid char boundaries, enforces exclusive marks
    /// (`CODE`, `MATH`, `RAW_HTML`) and `SUB`/`SUP` exclusivity, removes empty/unstyled spans,
    /// splits across `\t` cell boundaries for `TableRow`, aligns against atomic ranges,
    /// resolves overlaps in `O(S log S + A)`, and coalesces adjacent identical spans.
    pub fn normalize_spans(&mut self) {
        if !self.kind.allows_hard_break() || self.text.is_empty() {
            self.hard_break = false;
        }
        let len = self.text.len();
        if self.kind.is_raw_text() || len == 0 {
            self.spans.clear();
            self.footnote_refs.clear();
            self.images.clear();
            self.emojis.clear();
            self.hard_break = false;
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
            span.marks = span.marks.with_exclusivity().with_script_exclusivity();
            if span.marks.is_exclusive() {
                span.link = None;
                span.link_ref = None;
            }
            if let Some(ref url) = span.link
                && url.is_empty()
            {
                span.link = None;
            }
            if span.link.is_none() {
                span.link_ref = None;
            }
            if !span.is_unstyled() {
                cleaned.push(span);
            }
        }

        if cleaned.is_empty() {
            return;
        }

        // O(S) fast path when spans are already sorted and non-overlapping.
        let is_disjoint_sorted = cleaned
            .windows(2)
            .all(|w| w[0].range.end <= w[1].range.start);
        let mut merged: Vec<InlineSpan> = Vec::with_capacity(cleaned.len());
        if is_disjoint_sorted {
            for sp in cleaned {
                push_coalesced(&mut merged, sp);
            }
        } else {
            // O(S log S) event sweep-line with O(log S) per event via active mark counters +
            // latest-index BTreeSets for exclusive marks and links.
            let mut events: Vec<(usize, bool, usize)> = Vec::with_capacity(cleaned.len() * 2);
            for (idx, span) in cleaned.iter().enumerate() {
                events.push((span.range.start, true, idx));
                events.push((span.range.end, false, idx));
            }
            events.sort_unstable_by_key(|&(pos, is_start, idx)| (pos, !is_start, idx));

            let mut active_all = std::collections::BTreeSet::<usize>::new();
            let mut active_exclusive = std::collections::BTreeSet::<usize>::new();
            let mut active_links = std::collections::BTreeSet::<usize>::new();
            let mut active_sub = std::collections::BTreeSet::<usize>::new();
            let mut active_sup = std::collections::BTreeSet::<usize>::new();
            let mut non_excl_counts = [0usize; 5]; // BOLD, ITALIC, STRIKETHROUGH, HIGHLIGHT, (unused)
            let mut ev_i = 0;
            while ev_i < events.len() {
                let seg_start = events[ev_i].0;
                while ev_i < events.len() && events[ev_i].0 == seg_start {
                    let (_, is_start, idx) = events[ev_i];
                    let sp = &cleaned[idx];
                    if is_start {
                        active_all.insert(idx);
                        if sp.marks.is_exclusive() {
                            active_exclusive.insert(idx);
                        } else {
                            if sp.marks.contains(InlineMarks::BOLD) {
                                non_excl_counts[0] += 1;
                            }
                            if sp.marks.contains(InlineMarks::ITALIC) {
                                non_excl_counts[1] += 1;
                            }
                            if sp.marks.contains(InlineMarks::STRIKETHROUGH) {
                                non_excl_counts[2] += 1;
                            }
                            if sp.marks.contains(InlineMarks::HIGHLIGHT) {
                                non_excl_counts[3] += 1;
                            }
                            if sp.marks.contains(InlineMarks::SUBSCRIPT) {
                                active_sub.insert(idx);
                            }
                            if sp.marks.contains(InlineMarks::SUPERSCRIPT) {
                                active_sup.insert(idx);
                            }
                            if sp.link.is_some() {
                                active_links.insert(idx);
                            }
                        }
                    } else {
                        active_all.remove(&idx);
                        if sp.marks.is_exclusive() {
                            active_exclusive.remove(&idx);
                        } else {
                            if sp.marks.contains(InlineMarks::BOLD) {
                                non_excl_counts[0] -= 1;
                            }
                            if sp.marks.contains(InlineMarks::ITALIC) {
                                non_excl_counts[1] -= 1;
                            }
                            if sp.marks.contains(InlineMarks::STRIKETHROUGH) {
                                non_excl_counts[2] -= 1;
                            }
                            if sp.marks.contains(InlineMarks::HIGHLIGHT) {
                                non_excl_counts[3] -= 1;
                            }
                            if sp.marks.contains(InlineMarks::SUBSCRIPT) {
                                active_sub.remove(&idx);
                            }
                            if sp.marks.contains(InlineMarks::SUPERSCRIPT) {
                                active_sup.remove(&idx);
                            }
                            if sp.link.is_some() {
                                active_links.remove(&idx);
                            }
                        }
                    }
                    ev_i += 1;
                }
                let Some(&(seg_end, _, _)) = events.get(ev_i) else {
                    break;
                };
                if active_all.is_empty() || seg_start >= seg_end {
                    continue;
                }
                let latest_all = *active_all.iter().next_back().unwrap();
                let latest_excl = active_exclusive.iter().next_back().copied();
                let (marks, link, link_ref) = if latest_excl == Some(latest_all) {
                    (cleaned[latest_all].marks.with_exclusivity(), None, None)
                } else if let Some(ex_idx) = latest_excl {
                    // Only spans with index > ex_idx survive after the latest exclusive span.
                    let mut m = InlineMarks::NONE;
                    let mut l: Option<String> = None;
                    let mut lr: Option<String> = None;
                    for &idx in active_all.range((ex_idx + 1)..) {
                        let sp = &cleaned[idx];
                        if sp.marks.contains(InlineMarks::SUBSCRIPT) {
                            m = m.difference(InlineMarks::SUPERSCRIPT);
                        } else if sp.marks.contains(InlineMarks::SUPERSCRIPT) {
                            m = m.difference(InlineMarks::SUBSCRIPT);
                        }
                        m = m.union(sp.marks);
                        if sp.link.is_some() {
                            l = sp.link.clone();
                            lr = sp.link_ref.clone();
                        }
                    }
                    (m.with_script_exclusivity(), l, lr)
                } else {
                    let mut m = InlineMarks::NONE;
                    if non_excl_counts[0] > 0 {
                        m = m.union(InlineMarks::BOLD);
                    }
                    if non_excl_counts[1] > 0 {
                        m = m.union(InlineMarks::ITALIC);
                    }
                    if non_excl_counts[2] > 0 {
                        m = m.union(InlineMarks::STRIKETHROUGH);
                    }
                    if non_excl_counts[3] > 0 {
                        m = m.union(InlineMarks::HIGHLIGHT);
                    }
                    let last_sub = active_sub.iter().next_back().copied();
                    let last_sup = active_sup.iter().next_back().copied();
                    match (last_sub, last_sup) {
                        (Some(sb), Some(sp)) => {
                            if sb >= sp {
                                m = m.union(InlineMarks::SUBSCRIPT);
                            } else {
                                m = m.union(InlineMarks::SUPERSCRIPT);
                            }
                        }
                        (Some(_), None) => m = m.union(InlineMarks::SUBSCRIPT),
                        (None, Some(_)) => m = m.union(InlineMarks::SUPERSCRIPT),
                        (None, None) => {}
                    }
                    let (l, lr) = active_links
                        .iter()
                        .next_back()
                        .map(|&li| (cleaned[li].link.clone(), cleaned[li].link_ref.clone()))
                        .unwrap_or((None, None));
                    (m, l, lr)
                };
                if marks.is_empty() && link.is_none() {
                    continue;
                }
                push_coalesced(
                    &mut merged,
                    InlineSpan {
                        range: seg_start..seg_end,
                        marks,
                        link,
                        link_ref,
                    },
                );
            }
        }

        // Split spans at `\t` cell boundaries inside `TableRow` in O(S + C).
        if matches!(self.kind, BlockKind::TableRow { .. }) && self.text.as_bytes().contains(&b'\t')
        {
            let mut split_spans = Vec::with_capacity(merged.len());
            for sp in merged {
                let mut cur = sp.range.start;
                for (rel_idx, &b) in self.text.as_bytes()[sp.range.clone()].iter().enumerate() {
                    if b == b'\t' {
                        let tab_pos = sp.range.start + rel_idx;
                        if cur < tab_pos {
                            split_spans.push(InlineSpan {
                                range: cur..tab_pos,
                                marks: sp.marks,
                                link: sp.link.clone(),
                                link_ref: sp.link_ref.clone(),
                            });
                        }
                        cur = tab_pos + 1;
                    }
                }
                if cur < sp.range.end {
                    split_spans.push(InlineSpan {
                        range: cur..sp.range.end,
                        marks: sp.marks,
                        link: sp.link,
                        link_ref: sp.link_ref,
                    });
                }
            }
            merged = split_spans;
        }

        // Enforce atomic range rules in O(S + A) using sorted atomic intervals:
        // kind: 0 = FootnoteRef/InlineImage (forbid exclusive + link), 1 = InlineEmoji (forbid exclusive + partial span).
        if !self.footnote_refs.is_empty() || !self.images.is_empty() || !self.emojis.is_empty() {
            let mut atoms: Vec<(usize, usize, u8)> = Vec::with_capacity(
                self.footnote_refs.len() + self.images.len() + self.emojis.len(),
            );
            for r in &self.footnote_refs {
                atoms.push((r.range.start, r.range.end, 0));
            }
            for img in &self.images {
                atoms.push((img.range.start, img.range.end, 0));
            }
            for em in &self.emojis {
                atoms.push((em.range.start, em.range.end, 1));
            }
            atoms.sort_unstable_by_key(|&(s, _, _)| s);

            let mut adjusted: Vec<InlineSpan> = Vec::with_capacity(merged.len());
            let mut a_ix = 0usize;
            for sp in merged {
                while a_ix < atoms.len() && atoms[a_ix].1 <= sp.range.start {
                    a_ix += 1;
                }
                let mut cur = sp.range.start;
                let mut scan = a_ix;
                while scan < atoms.len() && atoms[scan].0 < sp.range.end {
                    let (a_start, a_end, a_kind) = atoms[scan];
                    if cur < a_start {
                        push_coalesced(
                            &mut adjusted,
                            InlineSpan {
                                range: cur..a_start,
                                marks: sp.marks,
                                link: sp.link.clone(),
                                link_ref: sp.link_ref.clone(),
                            },
                        );
                    }
                    let ov_s = cur.max(a_start);
                    let ov_e = sp.range.end.min(a_end);
                    if a_kind == 1 && !sp.marks.is_exclusive() && ov_s == a_start && ov_e == a_end {
                        push_coalesced(
                            &mut adjusted,
                            InlineSpan {
                                range: ov_s..ov_e,
                                marks: sp.marks,
                                link: sp.link.clone(),
                                link_ref: sp.link_ref.clone(),
                            },
                        );
                    }
                    // FootnoteRef / InlineImage (a_kind == 0) serialize outside inline marks.
                    cur = ov_e;
                    scan += 1;
                }
                if cur < sp.range.end {
                    push_coalesced(
                        &mut adjusted,
                        InlineSpan {
                            range: cur..sp.range.end,
                            marks: sp.marks,
                            link: sp.link,
                            link_ref: sp.link_ref,
                        },
                    );
                }
            }
            merged = adjusted;
        }

        self.spans = merged;
    }

    pub fn marks_at(&self, offset: usize) -> InlineMarks {
        if self.spans.is_empty() {
            return InlineMarks::NONE;
        }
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

    pub fn image_at(&self, offset: usize) -> Option<&InlineImage> {
        self.images
            .iter()
            .find(|img| offset >= img.range.start && offset <= img.range.end)
    }

    pub fn footnote_ref_containing_strict(&self, offset: usize) -> Option<&FootnoteRef> {
        self.footnote_refs
            .iter()
            .find(|r| offset > r.range.start && offset < r.range.end)
    }

    /// Returns the atomic range (`FootnoteRef`, `InlineImage`, or `InlineEmoji`) strictly containing `offset`.
    pub fn atomic_range_containing_strict(&self, offset: usize) -> Option<Range<usize>> {
        if let Some(r) = self
            .footnote_refs
            .iter()
            .find(|r| offset > r.range.start && offset < r.range.end)
        {
            return Some(r.range.clone());
        }
        if let Some(img) = self
            .images
            .iter()
            .find(|img| offset > img.range.start && offset < img.range.end)
        {
            return Some(img.range.clone());
        }
        if let Some(em) = self
            .emojis
            .iter()
            .find(|em| offset > em.range.start && offset < em.range.end)
        {
            return Some(em.range.clone());
        }
        None
    }

    pub fn has_footnote_ref_overlapping(&self, range: Range<usize>) -> bool {
        self.footnote_refs
            .iter()
            .any(|r| r.range.start < range.end && r.range.end > range.start)
    }

    pub fn has_image_overlapping(&self, range: Range<usize>) -> bool {
        self.images
            .iter()
            .any(|img| img.range.start < range.end && img.range.end > range.start)
    }

    pub fn has_emoji_overlapping(&self, range: Range<usize>) -> bool {
        self.emojis
            .iter()
            .any(|em| em.range.start < range.end && em.range.end > range.start)
    }

    pub fn has_atomic_range_overlapping(&self, range: Range<usize>) -> bool {
        self.has_footnote_ref_overlapping(range.clone())
            || self.has_image_overlapping(range.clone())
            || self.has_emoji_overlapping(range)
    }

    /// Snaps an offset strictly inside any atomic range out to its nearest boundary.
    pub fn snap_out_of_atomic_range(&self, offset: usize) -> usize {
        if let Some(r) = self.atomic_range_containing_strict(offset) {
            let d_start = offset - r.start;
            let d_end = r.end - offset;
            if d_start <= d_end { r.start } else { r.end }
        } else {
            offset
        }
    }

    pub fn snap_out_of_footnote_ref(&self, offset: usize) -> usize {
        self.snap_out_of_atomic_range(offset)
    }

    /// Expands `range` to cover any atomic range (`FootnoteRef`, `InlineImage`, `InlineEmoji`)
    /// that overlaps it (including a caret positioned strictly inside an atomic range).
    pub fn expand_range_for_atomic_ranges(&self, range: Range<usize>) -> Range<usize> {
        let mut start = range.start;
        let mut end = range.end;
        let check = |r: &Range<usize>, s: &mut usize, e: &mut usize| {
            let overlaps = if *s == *e {
                *s > r.start && *s < r.end
            } else {
                r.start < *e && r.end > *s
            };
            if overlaps {
                *s = (*s).min(r.start);
                *e = (*e).max(r.end);
            }
        };
        for r in &self.footnote_refs {
            check(&r.range, &mut start, &mut end);
        }
        for img in &self.images {
            check(&img.range, &mut start, &mut end);
        }
        for em in &self.emojis {
            check(&em.range, &mut start, &mut end);
        }
        start..end
    }

    pub fn expand_range_for_footnote_refs(&self, range: Range<usize>) -> Range<usize> {
        self.expand_range_for_atomic_ranges(range)
    }

    /// Updates all atomic inline objects (`footnote_refs`, `images`, `emojis`) when `range`
    /// is replaced with `inserted_len` bytes. Overlapping atoms are removed atomically.
    pub fn update_atomic_ranges_for_replace(&mut self, range: Range<usize>, inserted_len: usize) {
        let old_len = range.end - range.start;
        let delta: isize = inserted_len as isize - old_len as isize;
        if !self.footnote_refs.is_empty() {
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
            }
            self.footnote_refs = next;
        }
        if !self.images.is_empty() {
            let mut next = Vec::with_capacity(self.images.len());
            for img in self.images.drain(..) {
                if img.range.end <= range.start {
                    next.push(img);
                } else if img.range.start >= range.end {
                    let s = (img.range.start as isize + delta) as usize;
                    let e = (img.range.end as isize + delta) as usize;
                    next.push(InlineImage {
                        alt: img.alt,
                        url: img.url,
                        title: img.title,
                        range: s..e,
                    });
                }
            }
            self.images = next;
        }
        if !self.emojis.is_empty() {
            let mut next = Vec::with_capacity(self.emojis.len());
            for em in self.emojis.drain(..) {
                if em.range.end <= range.start {
                    next.push(em);
                } else if em.range.start >= range.end {
                    let s = (em.range.start as isize + delta) as usize;
                    let e = (em.range.end as isize + delta) as usize;
                    next.push(InlineEmoji {
                        shortcode: em.shortcode,
                        range: s..e,
                    });
                }
            }
            self.emojis = next;
        }
    }

    pub fn update_footnote_refs_for_replace(&mut self, range: Range<usize>, inserted_len: usize) {
        self.update_atomic_ranges_for_replace(range, inserted_len);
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

    pub fn slice_images(&self, range: Range<usize>) -> Vec<InlineImage> {
        let mut out = Vec::new();
        for img in &self.images {
            if img.range.start >= range.start && img.range.end <= range.end {
                out.push(InlineImage {
                    alt: img.alt.clone(),
                    url: img.url.clone(),
                    title: img.title.clone(),
                    range: (img.range.start - range.start)..(img.range.end - range.start),
                });
            }
        }
        out
    }

    pub fn slice_emojis(&self, range: Range<usize>) -> Vec<InlineEmoji> {
        let mut out = Vec::new();
        for em in &self.emojis {
            if em.range.start >= range.start && em.range.end <= range.end {
                out.push(InlineEmoji {
                    shortcode: em.shortcode.clone(),
                    range: (em.range.start - range.start)..(em.range.end - range.start),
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
                    link_ref: span.link_ref,
                });
            } else {
                if span.range.start < range.start {
                    next.push(InlineSpan {
                        range: span.range.start..range.start,
                        marks: span.marks,
                        link: span.link.clone(),
                        link_ref: span.link_ref.clone(),
                    });
                }
                if span.range.end > range.end {
                    let s = range.start + inserted_len;
                    let e = (span.range.end as isize + delta) as usize;
                    next.push(InlineSpan {
                        range: s..e,
                        marks: span.marks,
                        link: span.link,
                        link_ref: span.link_ref,
                    });
                }
            }
        }

        if inserted_len > 0 && (!insert_marks.is_empty() || insert_link.is_some()) {
            next.push(InlineSpan {
                range: range.start..(range.start + inserted_len),
                marks: insert_marks,
                link: insert_link,
                link_ref: None,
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
                    link_ref: span.link_ref.clone(),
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
                link_ref: span.link_ref.clone(),
            });
        }
        for r in &other.footnote_refs {
            self.footnote_refs.push(FootnoteRef {
                id: r.id.clone(),
                range: (r.range.start + base)..(r.range.end + base),
            });
        }
        for img in &other.images {
            self.images.push(InlineImage {
                alt: img.alt.clone(),
                url: img.url.clone(),
                title: img.title.clone(),
                range: (img.range.start + base)..(img.range.end + base),
            });
        }
        for em in &other.emojis {
            self.emojis.push(InlineEmoji {
                shortcode: em.shortcode.clone(),
                range: (em.range.start + base)..(em.range.end + base),
            });
        }
        self.normalize_spans();
    }

    /// Returns the `(start, end)` byte range of the cell containing `offset` in a `TableRow`.
    pub fn table_cell_range_at(&self, offset: usize) -> Range<usize> {
        let off = offset.min(self.text.len());
        let bytes = self.text.as_bytes();
        let start = bytes[..off]
            .iter()
            .rposition(|&b| b == b'\t')
            .map_or(0, |p| p + 1);
        let end = bytes[off..]
            .iter()
            .position(|&b| b == b'\t')
            .map_or(bytes.len(), |p| off + p);
        start..end
    }
}

fn push_coalesced(out: &mut Vec<InlineSpan>, span: InlineSpan) {
    if span.range.is_empty() || span.is_unstyled() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.range.end == span.range.start
        && last.marks == span.marks
        && last.link == span.link
        && last.link_ref == span.link_ref
    {
        last.range.end = span.range.end;
        return;
    }
    out.push(span);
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
