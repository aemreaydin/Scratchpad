use scratchpad_core::{Block, BlockKind, from_markdown, to_markdown};
use similar::{Algorithm, capture_diff_slices};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const CROCKFORD_LOWER: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Derives an idempotent, filesystem-safe conflict tab ID (`tab-cf-<22-crockford>`)
/// from the ordered pair of conflicting commit hashes `(left_hash < right_hash)`.
pub fn make_conflict_tab_id(left: &[u8; 32], right: &[u8; 32]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scratchpad.sync.v1.conflict-tab");
    hasher.update(left);
    hasher.update(right);
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();
    let mut val = 0u128;
    for &b in &bytes[..16] {
        val = (val << 8) | u128::from(b);
    }
    let mut chars = [0u8; 26];
    for i in (0..26).rev() {
        chars[i] = CROCKFORD_LOWER[(val & 0x1F) as usize];
        val >>= 5;
    }
    let short = std::str::from_utf8(&chars[..22]).expect("ASCII");
    format!("tab-cf-{short}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diff3Region<T> {
    Clean(Vec<T>),
    Conflict {
        base: Vec<T>,
        left: Vec<T>,
        right: Vec<T>,
    },
}

struct SideDelta<T> {
    hunks: Vec<(Range<usize>, Vec<T>)>,
}

fn diff_hunks_histogram<T: Clone + Eq + Ord + std::hash::Hash>(
    base: &[T],
    side: &[T],
) -> SideDelta<T> {
    let ops = capture_diff_slices(Algorithm::Patience, base, side);
    let mut hunks = Vec::new();
    for op in ops {
        match op {
            similar::DiffOp::Equal { .. } => {}
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } => {
                hunks.push((old_index..old_index + old_len, Vec::new()));
            }
            similar::DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => {
                hunks.push((
                    old_index..old_index,
                    side[new_index..new_index + new_len].to_vec(),
                ));
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                hunks.push((
                    old_index..old_index + old_len,
                    side[new_index..new_index + new_len].to_vec(),
                ));
            }
        }
    }
    SideDelta { hunks }
}

/// Deterministic 3-way merge over arbitrary hashable slices.
pub fn diff3_slices<T: Clone + Eq + Ord + std::hash::Hash>(
    base: &[T],
    left: &[T],
    right: &[T],
) -> Vec<Diff3Region<T>> {
    if left == right {
        return vec![Diff3Region::Clean(left.to_vec())];
    }
    if left == base {
        return vec![Diff3Region::Clean(right.to_vec())];
    }
    if right == base {
        return vec![Diff3Region::Clean(left.to_vec())];
    }

    let l_delta = diff_hunks_histogram(base, left);
    let r_delta = diff_hunks_histogram(base, right);

    let mut li = 0usize;
    let mut ri = 0usize;
    let mut pos = 0usize;
    let mut regions: Vec<Diff3Region<T>> = Vec::new();

    let push_clean = |regions: &mut Vec<Diff3Region<T>>, items: &[T]| {
        if items.is_empty() {
            return;
        }
        if let Some(Diff3Region::Clean(existing)) = regions.last_mut() {
            existing.extend_from_slice(items);
        } else {
            regions.push(Diff3Region::Clean(items.to_vec()));
        }
    };

    while li < l_delta.hunks.len() || ri < r_delta.hunks.len() {
        let next_l = l_delta.hunks.get(li).map(|h| h.0.start);
        let next_r = r_delta.hunks.get(ri).map(|h| h.0.start);

        let next_start = match (next_l, next_r) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };

        if pos < next_start {
            push_clean(&mut regions, &base[pos..next_start]);
            pos = next_start;
        }

        let mut span_end = pos;
        let l_start = li;
        let r_start = ri;

        if let Some(h) = l_delta.hunks.get(li)
            && h.0.start == pos
        {
            span_end = span_end.max(h.0.end);
            li += 1;
        }
        if let Some(h) = r_delta.hunks.get(ri)
            && h.0.start == pos
        {
            span_end = span_end.max(h.0.end);
            ri += 1;
        }

        loop {
            let mut grew = false;
            while let Some(h) = l_delta.hunks.get(li) {
                if h.0.start < span_end
                    || (h.0.start == span_end && h.0.is_empty() && span_end == pos)
                {
                    span_end = span_end.max(h.0.end);
                    li += 1;
                    grew = true;
                } else {
                    break;
                }
            }
            while let Some(h) = r_delta.hunks.get(ri) {
                if h.0.start < span_end
                    || (h.0.start == span_end && h.0.is_empty() && span_end == pos)
                {
                    span_end = span_end.max(h.0.end);
                    ri += 1;
                    grew = true;
                } else {
                    break;
                }
            }
            if !grew {
                break;
            }
        }

        let apply_hunks =
            |hunks: &[(Range<usize>, Vec<T>)], start_base: usize, end_base: usize| -> Vec<T> {
                let mut out = Vec::new();
                let mut cur = start_base;
                for (range, rep) in hunks {
                    if cur < range.start {
                        out.extend_from_slice(&base[cur..range.start]);
                    }
                    out.extend_from_slice(rep);
                    cur = range.end;
                }
                if cur < end_base {
                    out.extend_from_slice(&base[cur..end_base]);
                }
                out
            };

        let left_changed = li > l_start;
        let right_changed = ri > r_start;
        let l_slice = apply_hunks(&l_delta.hunks[l_start..li], pos, span_end);
        let r_slice = apply_hunks(&r_delta.hunks[r_start..ri], pos, span_end);

        match (left_changed, right_changed) {
            (true, false) => push_clean(&mut regions, &l_slice),
            (false, true) => push_clean(&mut regions, &r_slice),
            (true, true) if l_slice == r_slice => push_clean(&mut regions, &l_slice),
            (true, true) => regions.push(Diff3Region::Conflict {
                base: base[pos..span_end].to_vec(),
                left: l_slice,
                right: r_slice,
            }),
            (false, false) => {}
        }

        pos = span_end;
    }

    if pos < base.len() {
        push_clean(&mut regions, &base[pos..]);
    }
    regions
}

/// Hashable wrapper over `Block` ignoring cached word/char counts (which are derived).
#[derive(Clone, PartialEq, Eq)]
struct HashableBlock(Block);

impl HashableBlock {
    fn sort_key(&self) -> (u8, u8, bool, Option<&str>, &str, usize) {
        let (tag, arg, flag, lang) = match &self.0.kind {
            BlockKind::Paragraph => (0, 0, false, None),
            BlockKind::Heading(lvl) => (1, *lvl, false, None),
            BlockKind::BulletList { indent } => (2, *indent, false, None),
            BlockKind::NumberedList { indent } => (3, *indent, false, None),
            BlockKind::Checklist { indent, checked } => (4, *indent, *checked, None),
            BlockKind::Blockquote => (5, 0, false, None),
            BlockKind::CodeBlock { language } => (6, 0, false, language.as_deref()),
            BlockKind::HorizontalRule => (7, 0, false, None),
        };
        (
            tag,
            arg,
            flag,
            lang,
            self.0.text.as_str(),
            self.0.spans.len(),
        )
    }
}

impl PartialOrd for HashableBlock {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HashableBlock {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let marks_bits = |m: scratchpad_core::InlineMarks| -> u8 {
            let mut bits = 0u8;
            if m.contains(scratchpad_core::InlineMarks::BOLD) {
                bits |= 1;
            }
            if m.contains(scratchpad_core::InlineMarks::ITALIC) {
                bits |= 2;
            }
            if m.contains(scratchpad_core::InlineMarks::STRIKETHROUGH) {
                bits |= 4;
            }
            if m.contains(scratchpad_core::InlineMarks::CODE) {
                bits |= 8;
            }
            bits
        };
        self.sort_key().cmp(&other.sort_key()).then_with(|| {
            for (a, b) in self.0.spans.iter().zip(other.0.spans.iter()) {
                let ord = (a.range.start, a.range.end, marks_bits(a.marks), &a.link).cmp(&(
                    b.range.start,
                    b.range.end,
                    marks_bits(b.marks),
                    &b.link,
                ));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            std::cmp::Ordering::Equal
        })
    }
}

impl std::hash::Hash for HashableBlock {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.0.kind).hash(state);
        match &self.0.kind {
            BlockKind::Heading(lvl) => lvl.hash(state),
            BlockKind::BulletList { indent } | BlockKind::NumberedList { indent } => {
                indent.hash(state);
            }
            BlockKind::Checklist { indent, checked } => {
                indent.hash(state);
                checked.hash(state);
            }
            BlockKind::CodeBlock { language } => language.hash(state),
            BlockKind::Paragraph | BlockKind::Blockquote | BlockKind::HorizontalRule => {}
        }
        self.0.text.hash(state);
        for sp in &self.0.spans {
            sp.range.start.hash(state);
            sp.range.end.hash(state);
            sp.marks.hash(state);
            sp.link.hash(state);
        }
    }
}

fn try_merge_single_block(base: &Block, left: &Block, right: &Block) -> Option<Block> {
    // CodeBlock lines NEVER word-merge: overlapping edits to the same code line escalate cleanly.
    if matches!(
        (&base.kind, &left.kind, &right.kind),
        (BlockKind::CodeBlock { .. }, _, _)
            | (_, BlockKind::CodeBlock { .. }, _)
            | (_, _, BlockKind::CodeBlock { .. })
    ) {
        return None;
    }

    let merged_kind = match (&base.kind, &left.kind, &right.kind) {
        (
            BlockKind::Checklist {
                indent: bi,
                checked: bc,
            },
            BlockKind::Checklist {
                indent: li,
                checked: lc,
            },
            BlockKind::Checklist {
                indent: ri,
                checked: rc,
            },
        ) => {
            let indent = if li == bi {
                *ri
            } else if ri == bi || li == ri {
                *li
            } else {
                return None;
            };
            let checked = if lc == bc {
                *rc
            } else if rc == bc || lc == rc {
                *lc
            } else {
                return None;
            };
            BlockKind::Checklist { indent, checked }
        }
        (bk, lk, rk) if lk == bk => rk.clone(),
        (bk, lk, rk) if rk == bk || lk == rk => lk.clone(),
        _ => return None,
    };

    let merged_text = if left.text == base.text {
        right.text.clone()
    } else if right.text == base.text || left.text == right.text {
        left.text.clone()
    } else {
        let bt: Vec<&str> = base.text.split_word_bounds().collect();
        let lt: Vec<&str> = left.text.split_word_bounds().collect();
        let rt: Vec<&str> = right.text.split_word_bounds().collect();
        let regions = diff3_slices(&bt, &lt, &rt);
        let mut out = String::new();
        for reg in regions {
            match reg {
                Diff3Region::Clean(tokens) => {
                    for t in tokens {
                        out.push_str(t);
                    }
                }
                Diff3Region::Conflict { .. } => return None,
            }
        }
        out
    };

    let merged_spans = if left.spans == base.spans {
        right.spans.clone()
    } else if right.spans == base.spans || left.spans == right.spans {
        left.spans.clone()
    } else {
        return None;
    };

    let mut out = Block::new(merged_kind, merged_text);
    out.spans = merged_spans;
    out.normalize_spans();
    out.recompute_counts();
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    pub merged_markdown: String,
    pub conflict_branch_markdown: Option<String>,
}

/// Symmetric two-tier block-aware 3-way merge over Scratchpad's `Vec<Block>`.
/// Callers MUST pass `(left_md, right_md)` ordered by canonical `H_left < H_right`.
pub fn merge_markdown_3way(base_md: &str, left_md: &str, right_md: &str) -> MergeOutcome {
    if left_md == right_md {
        return MergeOutcome {
            merged_markdown: left_md.to_owned(),
            conflict_branch_markdown: None,
        };
    }
    if left_md == base_md {
        return MergeOutcome {
            merged_markdown: right_md.to_owned(),
            conflict_branch_markdown: None,
        };
    }
    if right_md == base_md {
        return MergeOutcome {
            merged_markdown: left_md.to_owned(),
            conflict_branch_markdown: None,
        };
    }

    let base_blocks: Vec<HashableBlock> = from_markdown(base_md)
        .into_iter()
        .map(HashableBlock)
        .collect();
    let left_blocks: Vec<HashableBlock> = from_markdown(left_md)
        .into_iter()
        .map(HashableBlock)
        .collect();
    let right_blocks: Vec<HashableBlock> = from_markdown(right_md)
        .into_iter()
        .map(HashableBlock)
        .collect();

    let regions = diff3_slices(&base_blocks, &left_blocks, &right_blocks);
    let mut merged: Vec<Block> = Vec::new();
    let mut had_conflict = false;

    for region in regions {
        match region {
            Diff3Region::Clean(bs) => merged.extend(bs.into_iter().map(|b| b.0)),
            Diff3Region::Conflict { base, left, right } => {
                if base.len() == 1
                    && left.len() == 1
                    && right.len() == 1
                    && let Some(resolved) =
                        try_merge_single_block(&base[0].0, &left[0].0, &right[0].0)
                {
                    merged.push(resolved);
                } else {
                    had_conflict = true;
                    merged.extend(left.into_iter().map(|b| b.0));
                }
            }
        }
    }

    MergeOutcome {
        merged_markdown: to_markdown(&merged),
        conflict_branch_markdown: had_conflict.then(|| right_md.to_owned()),
    }
}
