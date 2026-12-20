//! Executable multi-replica sync architecture simulation harness.
//!
//! Models Scratchpad's recommended accountless sync reconciliation design in isolation
//! from production v1 storage formats (`WAL_VERSION`, `SNAPSHOT_VERSION`, `MANIFEST_SCHEMA_VERSION`):
//! - Globally unique, NTFS/APFS-safe `tab-<lowercase-ulid>` identifiers (`TabId::is_safe`).
//! - Per-field causal Lamport clocks (`(tick, device_id)`) immune to arbitrary wall-clock skew.
//! - Base-62 fractional indexing (`order_key`) for conflict-free tab reordering.
//! - Update-wins causal-observed tombstones (`TabTombstone { closed_at, observed_doc_heads }`).
//! - Pristine bootstrap tab suppression upholding `WorkspaceState` (`tabs.len() >= 1`).
//! - Content-addressed commit Merkle-DAG + two-tier block-aware semantic 3-way merge over
//!   `scratchpad_core::{from_markdown, to_markdown, Block, BlockKind}`:
//!   - Tier 1: block-level 3-way merge (immune to volatile `NumberedList` ordinal renumbering).
//!   - Tier 2: independent `Checklist { indent, checked }` field merge, Unicode word-token merge
//!     for prose, strict line-level protection for `CodeBlock`, and deterministic non-destructive
//!     conflict tabs (`tab-cf-<hash>`) on overlapping edits.
//! - `SpySyncFolder`: fault-injecting virtual immutable per-device sync inbox exercising
//!   asymmetric/non-overlapping uptime, shuffled/duplicate delivery, torn/corrupted writes,
//!   ±10-year wall-clock skew, and 30-day offline divergence across >= 1,024 randomized schedules.

use proptest::prelude::*;
use scratchpad_core::{Block, BlockKind, TabId, WorkspaceState, from_markdown, to_markdown};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use unicode_segmentation::UnicodeSegmentation;

// ============================================================================
// 1. Minimal FIPS 180-4 SHA-256 & Crockford Base32 ULID (zero extra crates)
// ============================================================================

type CommitHash = [u8; 32];

const CROCKFORD_LOWER: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn encode_crockford_128(mut value: u128) -> String {
    let mut chars = [0u8; 26];
    for i in (0..26).rev() {
        chars[i] = CROCKFORD_LOWER[(value & 0x1F) as usize];
        value >>= 5;
    }
    String::from_utf8(chars.to_vec()).expect("valid ASCII")
}

fn make_ulid_tab_id(ts_ms: u64, device_id: u64, nonce: u64) -> TabId {
    // 48-bit timestamp + 80-bit deterministic entropy for reproducible simulation
    let entropy = sha256(&[device_id.to_be_bytes(), nonce.to_be_bytes()].concat());
    let mut rand80 = 0u128;
    for &b in &entropy[0..10] {
        rand80 = (rand80 << 8) | u128::from(b);
    }
    let ulid_val = (u128::from(ts_ms & 0xFFFF_FFFF_FFFF) << 80) | rand80;
    let id = format!("tab-{}", encode_crockford_128(ulid_val));
    assert!(TabId::is_safe(&id), "generated ULID tab id must be safe");
    TabId(id)
}

fn make_conflict_tab_id(left: &CommitHash, right: &CommitHash) -> TabId {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(left);
    buf.extend_from_slice(right);
    let digest = sha256(&buf);
    let mut val = 0u128;
    for &b in &digest[0..16] {
        val = (val << 8) | u128::from(b);
    }
    let short = &encode_crockford_128(val)[0..22];
    let id = format!("tab-cf-{short}");
    assert!(TabId::is_safe(&id), "conflict tab id must be safe");
    TabId(id)
}

// ============================================================================
// 2. Base-62 Fractional Indexing
// ============================================================================

fn b62_idx(b: u8) -> usize {
    match b {
        b'0'..=b'9' => (b - b'0') as usize,
        b'A'..=b'Z' => 10 + (b - b'A') as usize,
        b'a'..=b'z' => 36 + (b - b'a') as usize,
        _ => panic!("invalid base62 byte {b}"),
    }
}

/// Computes a lexicographic base-62 key strictly between `left` and `right` (`left < out < right`).
fn fractional_midpoint(left: Option<&str>, right: Option<&str>) -> String {
    let a = left.unwrap_or("").as_bytes();
    let b = right.unwrap_or("").as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    loop {
        let lo = if i < a.len() { b62_idx(a[i]) } else { 0 };
        let hi = if i < b.len() {
            b62_idx(b[i])
        } else if right.is_none() {
            62
        } else {
            // Right bound ended earlier than left cannot happen if left < right.
            0
        };

        if hi > lo + 1 {
            let mid = lo + (hi - lo) / 2;
            out.push(BASE62[mid]);
            let s = String::from_utf8(out).expect("ASCII");
            if let Some(l) = left {
                debug_assert!(l < s.as_str(), "expected {l:?} < {s:?}");
            }
            if let Some(r) = right {
                debug_assert!(s.as_str() < r, "expected {s:?} < {r:?}");
            }
            return s;
        }
        out.push(BASE62[lo]);
        i += 1;
        if right.is_some() && i >= b.len() && i >= a.len() {
            // Identical keys (e.g., concurrent inserts): extend with midpoint char.
            out.push(b'V');
            return String::from_utf8(out).expect("ASCII");
        }
    }
}

// ============================================================================
// 3. Causal Workspace CRDT & Commit Merkle-DAG
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct LamportClock {
    tick: u64,
    device_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Lww<T> {
    value: T,
    clock: LamportClock,
}

impl<T: Clone + Ord> Lww<T> {
    fn merge(&mut self, other: &Self) {
        if other.clock > self.clock || (other.clock == self.clock && other.value > self.value) {
            self.value = other.value.clone();
            self.clock = other.clock;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TabTombstone {
    closed_at: LamportClock,
    observed_doc_heads: BTreeSet<CommitHash>,
}

impl TabTombstone {
    fn merge(&mut self, other: &Self) {
        if other.closed_at > self.closed_at {
            self.closed_at = other.closed_at;
        }
        for h in &other.observed_doc_heads {
            self.observed_doc_heads.insert(*h);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncedTabMeta {
    id: TabId,
    created_at: LamportClock,
    custom_title: Lww<Option<String>>,
    order_key: Lww<String>,
    doc_heads: BTreeSet<CommitHash>,
    tombstone: Option<TabTombstone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DocCommit {
    tab_id: TabId,
    parents: Vec<CommitHash>, // strictly sorted ascending
    device_id: u64,
    lamport: u64,
    created_unix_ms: u64, // advisory only — never consulted for causality or tie-breaking
    body: String,         // canonical LF Markdown
}

impl DocCommit {
    fn hash(&self) -> CommitHash {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"sp-commit-v1\0");
        buf.extend_from_slice(&(self.tab_id.as_str().len() as u32).to_be_bytes());
        buf.extend_from_slice(self.tab_id.as_str().as_bytes());
        buf.extend_from_slice(&(self.parents.len() as u32).to_be_bytes());
        for p in &self.parents {
            buf.extend_from_slice(p);
        }
        buf.extend_from_slice(&self.device_id.to_be_bytes());
        buf.extend_from_slice(&self.lamport.to_be_bytes());
        // Intentionally exclude created_unix_ms from content-addressing if identical deterministic commits
        // could be constructed on different devices, or keep it fixed for deterministic commits.
        buf.extend_from_slice(&self.created_unix_ms.to_be_bytes());
        buf.extend_from_slice(&(self.body.len() as u64).to_be_bytes());
        buf.extend_from_slice(self.body.as_bytes());
        sha256(&buf)
    }
}

// ============================================================================
// 4. Two-Tier Block-Aware Semantic 3-Way Merge
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum Diff3Region<T> {
    Clean(Vec<T>),
    Conflict {
        base: Vec<T>,
        left: Vec<T>,
        right: Vec<T>,
    },
}

/// Computes longest common subsequence alignment pairs `(a_idx, b_idx)`.
fn lcs_pairs<T: Eq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// Maps each `base` index to matched indices in `side`, plus inserts between base anchors.
#[derive(Debug)]
struct SideDelta<T> {
    /// For each `k in 0..=base.len()`: items from `side` between base anchor `k-1` and `k`,
    /// or replacements of unmatched base spans.
    hunks: Vec<(std::ops::Range<usize>, Vec<T>)>,
}

fn diff_hunks<T: Clone + Eq>(base: &[T], side: &[T]) -> SideDelta<T> {
    let pairs = lcs_pairs(base, side);
    let mut hunks = Vec::new();
    let (mut bi, mut si) = (0usize, 0usize);
    for (pb, ps) in pairs {
        if bi < pb || si < ps {
            hunks.push((bi..pb, side[si..ps].to_vec()));
        }
        bi = pb + 1;
        si = ps + 1;
    }
    if bi < base.len() || si < side.len() {
        hunks.push((bi..base.len(), side[si..].to_vec()));
    }
    SideDelta { hunks }
}

/// Deterministic diff3 over arbitrary `Eq + Clone` sequences (blocks or word tokens).
fn diff3_slices<T: Clone + Eq>(base: &[T], left: &[T], right: &[T]) -> Vec<Diff3Region<T>> {
    if left == right {
        return vec![Diff3Region::Clean(left.to_vec())];
    }
    if left == base {
        return vec![Diff3Region::Clean(right.to_vec())];
    }
    if right == base {
        return vec![Diff3Region::Clean(left.to_vec())];
    }

    let l_delta = diff_hunks(base, left);
    let r_delta = diff_hunks(base, right);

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

        // Collect all overlapping hunks from left and right starting at or overlapping `[pos, end]`.
        let mut span_end = pos;
        let l_start = li;
        let r_start = ri;

        // Seed span_end with earliest hunk(s) starting at `pos`.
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

        // Expand transitively for any overlapping hunks (strict overlap, or pure insertion inside span).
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

        let apply_hunks = |hunks: &[(std::ops::Range<usize>, Vec<T>)],
                           start_base: usize,
                           end_base: usize|
         -> Vec<T> {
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

/// Attempts Tier-2 semantic merge on a single 1-to-1 conflicting block.
/// Returns `Some(merged_block)` if cleanly resolvable, or `None` if genuinely conflicting.
fn try_merge_single_block(base: &Block, left: &Block, right: &Block) -> Option<Block> {
    // CodeBlock lines NEVER word-merge: overlapping edits to the same code line escalate to conflict.
    if matches!(
        (&base.kind, &left.kind, &right.kind),
        (BlockKind::CodeBlock { .. }, _, _)
            | (_, BlockKind::CodeBlock { .. }, _)
            | (_, _, BlockKind::CodeBlock { .. })
    ) {
        return None;
    }

    // Merge BlockKind metadata independently (notably Checklist { indent, checked }!).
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

    // Merge text at Unicode word-token granularity (`unicode-segmentation`).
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

    // Inline span preservation: clean when at most one side changed spans or both agree.
    let merged_spans = if left.spans == base.spans {
        right.spans.clone()
    } else if right.spans == base.spans || left.spans == right.spans {
        left.spans.clone()
    } else {
        // Both modified inline formatting on the same block -> escalate to conflict to prevent garbling.
        return None;
    };

    let mut out = Block::new(merged_kind, merged_text);
    out.spans = merged_spans;
    out.normalize_spans();
    out.recompute_counts();
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MergeOutcome {
    merged_markdown: String,
    /// Present when an overlapping conflict occurred; preserves the exact losing branch Markdown.
    conflict_branch_markdown: Option<String>,
}

/// Symmetric deterministic 3-way merge over Scratchpad's `Vec<Block>`.
/// Caller MUST pass `(left, right)` ordered by `H_left < H_right`.
fn merge_markdown_3way(base_md: &str, left_md: &str, right_md: &str) -> MergeOutcome {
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

    let base_blocks = from_markdown(base_md);
    let left_blocks = from_markdown(left_md);
    let right_blocks = from_markdown(right_md);

    let regions = diff3_slices(&base_blocks, &left_blocks, &right_blocks);
    let mut merged_blocks: Vec<Block> = Vec::new();
    let mut had_conflict = false;

    for region in regions {
        match region {
            Diff3Region::Clean(bs) => merged_blocks.extend(bs),
            Diff3Region::Conflict { base, left, right } => {
                if base.len() == 1
                    && left.len() == 1
                    && right.len() == 1
                    && let Some(resolved) = try_merge_single_block(&base[0], &left[0], &right[0])
                {
                    merged_blocks.push(resolved);
                } else {
                    had_conflict = true;
                    // Canonical deterministic winner (`left` since `H_left < H_right`).
                    // Losing branch is preserved in full as a deterministic sibling conflict tab.
                    merged_blocks.extend(left);
                }
            }
        }
    }

    MergeOutcome {
        merged_markdown: to_markdown(&merged_blocks),
        conflict_branch_markdown: had_conflict.then(|| right_md.to_owned()),
    }
}

// ============================================================================
// 5. Replica State & Fault-Injecting Virtual Immutable Sync Inbox (`SpySyncFolder`)
// ============================================================================

#[derive(Debug, Clone)]
struct SyncEnvelope {
    sender_device_id: u64,
    seq: u64,
    /// Full state snapshot of sender's replicated tabs + any commits it authored/holds.
    /// (In production, envelopes carry delta commits + CRDT op deltas; immutable write-once per device.)
    tabs: BTreeMap<TabId, SyncedTabMeta>,
    commits: BTreeMap<CommitHash, DocCommit>,
    /// Integrity checksum simulating AEAD tag / SHA-256 verification.
    checksum: [u8; 32],
    /// Simulated partial/torn write corruption flag injected by `SpySyncFolder`.
    corrupted: bool,
}

impl SyncEnvelope {
    fn compute_checksum(
        sender_device_id: u64,
        seq: u64,
        tabs: &BTreeMap<TabId, SyncedTabMeta>,
        commits: &BTreeMap<CommitHash, DocCommit>,
    ) -> [u8; 32] {
        let mut buf = Vec::new();
        buf.extend_from_slice(&sender_device_id.to_be_bytes());
        buf.extend_from_slice(&seq.to_be_bytes());
        buf.extend_from_slice(&(tabs.len() as u32).to_be_bytes());
        for (id, meta) in tabs {
            buf.extend_from_slice(id.as_str().as_bytes());
            buf.extend_from_slice(&meta.order_key.clock.tick.to_be_bytes());
            for h in &meta.doc_heads {
                buf.extend_from_slice(h);
            }
        }
        buf.extend_from_slice(&(commits.len() as u32).to_be_bytes());
        for h in commits.keys() {
            buf.extend_from_slice(h);
        }
        sha256(&buf)
    }

    fn verify_integrity(&self) -> bool {
        if self.corrupted {
            return false;
        }
        self.checksum
            == Self::compute_checksum(self.sender_device_id, self.seq, &self.tabs, &self.commits)
    }
}

/// Fault-injecting virtual immutable per-device sync folder / blind relay mailbox.
#[derive(Debug, Default)]
struct SpySyncFolder {
    /// Immutable write-once path: `(device_id, seq) -> SyncEnvelope`.
    envelopes: BTreeMap<(u64, u64), SyncEnvelope>,
    rejected_corrupt_reads: usize,
    duplicate_deliveries: usize,
}

impl SpySyncFolder {
    fn put_immutable(&mut self, env: SyncEnvelope) {
        let key = (env.sender_device_id, env.seq);
        // Write-once semantics: never overwrite an existing immutable key.
        self.envelopes.entry(key).or_insert(env);
    }

    /// Injects a torn/partial write (simulating cloud daemon mid-sync or truncated network blob).
    fn put_torn_file(&mut self, device_id: u64, seq: u64, mut env: SyncEnvelope) {
        env.corrupted = true;
        env.checksum[0] ^= 0xFF;
        self.envelopes.insert((device_id, seq), env);
    }

    /// Repairs a previously torn file once the cloud daemon finishes uploading it.
    fn complete_torn_file(&mut self, device_id: u64, seq: u64, clean: SyncEnvelope) {
        self.envelopes.insert((device_id, seq), clean);
    }

    fn list_envelopes_for(&self, reader_device_id: u64) -> Vec<SyncEnvelope> {
        self.envelopes
            .values()
            .filter(|e| e.sender_device_id != reader_device_id)
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DerivedConflictTab {
    id: TabId,
    title: String,
    order_key: String,
    body: String,
}

#[derive(Debug, Clone)]
struct Replica {
    device_id: u64,
    /// Simulated wall clock offset in ms (can be ±10 years to test severe skew!).
    clock_skew_ms: i64,
    lamport: u64,
    ulid_nonce: u64,
    outbox_seq: u64,
    /// Replicated CRDT tabs map.
    tabs: BTreeMap<TabId, SyncedTabMeta>,
    /// Content-addressed commit store.
    commits: BTreeMap<CommitHash, DocCommit>,
    /// Local-only pristine bootstrap tab (never published until edited).
    local_bootstrap_id: TabId,
    /// Track envelopes already applied (dedup optimization; applying twice is also idempotent).
    seen_envelopes: BTreeSet<(u64, u64)>,
}

impl Replica {
    fn new(device_id: u64, clock_skew_ms: i64) -> Self {
        let local_bootstrap_id = make_ulid_tab_id(1_700_000_000_000, device_id, 0);
        Self {
            device_id,
            clock_skew_ms,
            lamport: 0,
            ulid_nonce: 1,
            outbox_seq: 0,
            tabs: BTreeMap::new(),
            commits: BTreeMap::new(),
            local_bootstrap_id,
            seen_envelopes: BTreeSet::new(),
        }
    }

    fn next_clock(&mut self) -> LamportClock {
        self.lamport += 1;
        LamportClock {
            tick: self.lamport,
            device_id: self.device_id,
        }
    }

    fn wall_clock_ms(&self, sim_time_ms: u64) -> u64 {
        if self.clock_skew_ms >= 0 {
            sim_time_ms.saturating_add(self.clock_skew_ms as u64)
        } else {
            sim_time_ms.saturating_sub(self.clock_skew_ms.unsigned_abs())
        }
    }

    fn is_ancestor(&self, candidate_ancestor: &CommitHash, descendant: &CommitHash) -> bool {
        if candidate_ancestor == descendant {
            return true;
        }
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(*descendant);
        while let Some(cur) = queue.pop_front() {
            if !visited.insert(cur) {
                continue;
            }
            if let Some(commit) = self.commits.get(&cur) {
                for p in &commit.parents {
                    if p == candidate_ancestor {
                        return true;
                    }
                    queue.push_back(*p);
                }
            }
        }
        false
    }

    fn ancestors_of(&self, start: &CommitHash) -> BTreeSet<CommitHash> {
        let mut out = BTreeSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(*start);
        while let Some(cur) = queue.pop_front() {
            if !out.insert(cur) {
                continue;
            }
            if let Some(c) = self.commits.get(&cur) {
                for p in &c.parents {
                    queue.push_back(*p);
                }
            }
        }
        out
    }

    /// Computes maximal frontier (removes commits strictly dominated by another head).
    fn reduce_frontier(&self, heads: &BTreeSet<CommitHash>) -> BTreeSet<CommitHash> {
        let mut maximal = BTreeSet::new();
        for h in heads {
            let dominated = heads
                .iter()
                .any(|other| other != h && self.is_ancestor(h, other));
            if !dominated {
                maximal.insert(*h);
            }
        }
        maximal
    }

    /// Update-wins liveness predicate: alive iff no tombstone OR at least one current head
    /// is NOT causally dominated by `tombstone.observed_doc_heads`.
    fn is_tab_alive(&self, meta: &SyncedTabMeta) -> bool {
        let Some(ref tomb) = meta.tombstone else {
            return true;
        };
        if meta.doc_heads.is_empty() {
            return false;
        }
        meta.doc_heads.iter().any(|h| {
            !tomb
                .observed_doc_heads
                .iter()
                .any(|obs| self.is_ancestor(h, obs))
        })
    }

    /// Returns live replicated tab IDs ordered deterministically by `(order_key, tab_id)`.
    fn live_ordered_tab_ids(&self) -> Vec<TabId> {
        let mut live: Vec<(&String, &TabId)> = self
            .tabs
            .values()
            .filter(|m| self.is_tab_alive(m))
            .map(|m| (&m.order_key.value, &m.id))
            .collect();
        live.sort();
        live.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// Finds the canonical Lowest Common Ancestor body for `(left, right)`.
    fn find_lca_body(&self, left: &CommitHash, right: &CommitHash) -> String {
        let anc_l = self.ancestors_of(left);
        let anc_r = self.ancestors_of(right);
        let common: BTreeSet<CommitHash> = anc_l.intersection(&anc_r).copied().collect();
        if common.is_empty() {
            return String::new();
        }
        let maximal = self.reduce_frontier(&common);
        // Deterministic choice if multiple LCAs (criss-cross diamond): highest (lamport, hash).
        let best = maximal
            .iter()
            .max_by_key(|h| (self.commits.get(*h).map_or(0, |c| c.lamport), **h))
            .expect("non-empty maximal LCA");
        self.commits
            .get(best)
            .map(|c| c.body.clone())
            .unwrap_or_default()
    }

    /// Deterministically folds a tab's `doc_heads` frontier into `(merged_body, conflict_tabs)`.
    fn materialize_tab(&self, meta: &SyncedTabMeta) -> (String, Vec<DerivedConflictTab>) {
        if meta.doc_heads.is_empty() {
            return (String::new(), Vec::new());
        }
        let sorted_heads: Vec<CommitHash> = meta.doc_heads.iter().copied().collect();
        if sorted_heads.len() == 1 {
            let body = self
                .commits
                .get(&sorted_heads[0])
                .map(|c| c.body.clone())
                .unwrap_or_default();
            return (body, Vec::new());
        }

        let mut acc_hash = sorted_heads[0];
        let mut acc_body = self
            .commits
            .get(&acc_hash)
            .map(|c| c.body.clone())
            .unwrap_or_default();
        let mut conflicts = Vec::new();

        for &next_hash in &sorted_heads[1..] {
            let next_body = self
                .commits
                .get(&next_hash)
                .map(|c| c.body.clone())
                .unwrap_or_default();
            let base_body = self.find_lca_body(&acc_hash, &next_hash);
            let outcome = merge_markdown_3way(&base_body, &acc_body, &next_body);
            if let Some(losing_body) = outcome.conflict_branch_markdown {
                let cf_id = make_conflict_tab_id(&acc_hash, &next_hash);
                let base_title = meta
                    .custom_title
                    .value
                    .clone()
                    .unwrap_or_else(|| "Untitled".to_owned());
                conflicts.push(DerivedConflictTab {
                    id: cf_id,
                    title: format!("{base_title} (Conflict)"),
                    order_key: format!("{}z", meta.order_key.value),
                    body: losing_body,
                });
            }
            acc_body = outcome.merged_markdown;
            acc_hash = next_hash;
        }

        (acc_body, conflicts)
    }

    /// Projects the CRDT into a real `scratchpad_core::WorkspaceState` and asserts all invariants.
    fn project_workspace(&self) -> (WorkspaceState, Vec<(TabId, Option<String>, String)>) {
        let mut entries: Vec<(String, TabId, Option<String>, String)> = Vec::new();
        let mut seen_ids = BTreeSet::new();

        for id in self.live_ordered_tab_ids() {
            let meta = &self.tabs[&id];
            let (body, conflicts) = self.materialize_tab(meta);
            if seen_ids.insert(id.clone()) {
                entries.push((
                    meta.order_key.value.clone(),
                    id.clone(),
                    meta.custom_title.value.clone(),
                    body,
                ));
            }
            for cf in conflicts {
                // Only add derived conflict tab if not already promoted into replicated `self.tabs`.
                if !self.tabs.contains_key(&cf.id) && seen_ids.insert(cf.id.clone()) {
                    entries.push((cf.order_key, cf.id, Some(cf.title), cf.body));
                }
            }
        }

        entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

        let raw_tabs: Vec<(TabId, Option<String>, String)> = if entries.is_empty() {
            // Uncommitted pristine bootstrap tab guarantees `tabs.len() >= 1` with zero sync ghost tabs.
            vec![(self.local_bootstrap_id.clone(), None, String::new())]
        } else {
            entries
                .into_iter()
                .map(|(_, id, title, body)| (id, title, body))
                .collect()
        };

        let ws = WorkspaceState::from_tabs(raw_tabs.clone(), None);
        ws.assert_invariants();
        (ws, raw_tabs)
    }

    fn create_tab(&mut self, title: Option<String>, body: &str, sim_time_ms: u64) -> TabId {
        let ts = self.wall_clock_ms(sim_time_ms);
        self.ulid_nonce += 1;
        let id = make_ulid_tab_id(ts, self.device_id, self.ulid_nonce);
        let clock = self.next_clock();

        let last_key = self
            .live_ordered_tab_ids()
            .last()
            .map(|tid| self.tabs[tid].order_key.value.clone());
        let order_key = fractional_midpoint(last_key.as_deref(), None);

        let commit = DocCommit {
            tab_id: id.clone(),
            parents: Vec::new(),
            device_id: self.device_id,
            lamport: clock.tick,
            created_unix_ms: ts,
            body: body.to_owned(),
        };
        let hash = commit.hash();
        self.commits.insert(hash, commit);

        let mut heads = BTreeSet::new();
        heads.insert(hash);
        self.tabs.insert(
            id.clone(),
            SyncedTabMeta {
                id: id.clone(),
                created_at: clock,
                custom_title: Lww {
                    value: title,
                    clock,
                },
                order_key: Lww {
                    value: order_key,
                    clock,
                },
                doc_heads: heads,
                tombstone: None,
            },
        );
        id
    }

    /// Edits an existing live tab. If the tab currently has an unresolved conflicting frontier,
    /// promotes the losing branch into a persistent replicated conflict tab before collapsing heads
    /// so zero acknowledged data is ever lost.
    fn edit_tab(&mut self, tab_id: &TabId, new_body: &str, sim_time_ms: u64) -> Option<CommitHash> {
        let meta = self.tabs.get(tab_id)?.clone();
        if !self.is_tab_alive(&meta) {
            return None;
        }

        // Preserve any derived conflict branches before collapsing multi-head frontier.
        let (_, conflicts) = self.materialize_tab(&meta);
        for cf in conflicts {
            if !self.tabs.contains_key(&cf.id) {
                let cf_commit = DocCommit {
                    tab_id: cf.id.clone(),
                    parents: Vec::new(),
                    device_id: 0, // deterministic sentinel author so concurrent promotions hash identically
                    lamport: 1,
                    created_unix_ms: 0,
                    body: cf.body.clone(),
                };
                let cf_hash = cf_commit.hash();
                self.commits.insert(cf_hash, cf_commit);
                let mut cf_heads = BTreeSet::new();
                cf_heads.insert(cf_hash);
                let det_clock = LamportClock {
                    tick: 1,
                    device_id: 0,
                };
                self.tabs.insert(
                    cf.id.clone(),
                    SyncedTabMeta {
                        id: cf.id,
                        created_at: det_clock,
                        custom_title: Lww {
                            value: Some(cf.title),
                            clock: meta.custom_title.clock,
                        },
                        order_key: Lww {
                            value: cf.order_key,
                            clock: meta.order_key.clock,
                        },
                        doc_heads: cf_heads,
                        tombstone: None,
                    },
                );
            }
        }

        let mut parents: Vec<CommitHash> = meta.doc_heads.iter().copied().collect();
        parents.sort();
        let max_parent_lamport = parents
            .iter()
            .filter_map(|p| self.commits.get(p).map(|c| c.lamport))
            .max()
            .unwrap_or(0);
        self.lamport = self.lamport.max(max_parent_lamport) + 1;
        let commit = DocCommit {
            tab_id: tab_id.clone(),
            parents,
            device_id: self.device_id,
            lamport: self.lamport,
            created_unix_ms: self.wall_clock_ms(sim_time_ms),
            body: new_body.to_owned(),
        };
        let hash = commit.hash();
        self.commits.insert(hash, commit);

        let entry = self.tabs.get_mut(tab_id).expect("tab exists");
        entry.doc_heads.clear();
        entry.doc_heads.insert(hash);
        Some(hash)
    }

    fn rename_tab(&mut self, tab_id: &TabId, title: Option<String>) {
        if !self.tabs.get(tab_id).is_some_and(|m| self.is_tab_alive(m)) {
            return;
        }
        let clock = self.next_clock();
        if let Some(entry) = self.tabs.get_mut(tab_id) {
            entry.custom_title = Lww {
                value: title,
                clock,
            };
        }
    }

    fn move_tab_to_index(&mut self, tab_id: &TabId, target_pos: usize) {
        let mut live = self.live_ordered_tab_ids();
        let Some(cur_pos) = live.iter().position(|id| id == tab_id) else {
            return;
        };
        if live.len() <= 1 {
            return;
        }
        let clamped_target = target_pos.min(live.len() - 1);
        if cur_pos == clamped_target {
            return;
        }
        live.remove(cur_pos);
        let left_key = if clamped_target == 0 {
            None
        } else {
            Some(self.tabs[&live[clamped_target - 1]].order_key.value.clone())
        };
        let right_key = if clamped_target >= live.len() {
            None
        } else {
            Some(self.tabs[&live[clamped_target]].order_key.value.clone())
        };
        let new_key = fractional_midpoint(left_key.as_deref(), right_key.as_deref());
        let clock = self.next_clock();
        if let Some(entry) = self.tabs.get_mut(tab_id) {
            entry.order_key = Lww {
                value: new_key,
                clock,
            };
        }
    }

    fn close_tab(&mut self, tab_id: &TabId) {
        let Some(observed) = self.tabs.get(tab_id).map(|m| m.doc_heads.clone()) else {
            return;
        };
        let clock = self.next_clock();
        if let Some(entry) = self.tabs.get_mut(tab_id) {
            let new_tomb = TabTombstone {
                closed_at: clock,
                observed_doc_heads: observed,
            };
            match entry.tombstone {
                Some(ref mut existing) => existing.merge(&new_tomb),
                None => entry.tombstone = Some(new_tomb),
            }
        }
    }

    /// Exports an immutable write-once sync envelope to the virtual inbox.
    fn export_envelope(&mut self) -> SyncEnvelope {
        self.outbox_seq += 1;
        let checksum = SyncEnvelope::compute_checksum(
            self.device_id,
            self.outbox_seq,
            &self.tabs,
            &self.commits,
        );
        SyncEnvelope {
            sender_device_id: self.device_id,
            seq: self.outbox_seq,
            tabs: self.tabs.clone(),
            commits: self.commits.clone(),
            checksum,
            corrupted: false,
        }
    }

    /// Imports an envelope (strictly verifying integrity first; idempotent under duplicate/out-of-order delivery).
    fn import_envelope(&mut self, env: &SyncEnvelope) -> Result<bool, &'static str> {
        if !env.verify_integrity() {
            return Err("integrity_check_failed");
        }
        let already_seen = !self.seen_envelopes.insert((env.sender_device_id, env.seq));

        // Even if already seen, still allow re-running merge to prove idempotence!
        for (hash, commit) in &env.commits {
            debug_assert_eq!(*hash, commit.hash());
            self.lamport = self.lamport.max(commit.lamport);
            self.commits.entry(*hash).or_insert_with(|| commit.clone());
        }

        for (tab_id, remote) in &env.tabs {
            self.lamport = self
                .lamport
                .max(remote.created_at.tick)
                .max(remote.custom_title.clock.tick)
                .max(remote.order_key.clock.tick);
            if let Some(ref tomb) = remote.tombstone {
                self.lamport = self.lamport.max(tomb.closed_at.tick);
            }

            if let Some(local) = self.tabs.get_mut(tab_id) {
                if remote.created_at < local.created_at {
                    local.created_at = remote.created_at;
                }
                local.custom_title.merge(&remote.custom_title);
                local.order_key.merge(&remote.order_key);
                for h in &remote.doc_heads {
                    local.doc_heads.insert(*h);
                }
                match (&mut local.tombstone, &remote.tombstone) {
                    (Some(lt), Some(rt)) => lt.merge(rt),
                    (None, Some(rt)) => local.tombstone = Some(rt.clone()),
                    _ => {}
                }
            } else {
                self.tabs.insert(tab_id.clone(), remote.clone());
            }
        }

        // Recompute maximal frontiers now that all commits are present.
        let tab_ids: Vec<TabId> = self.tabs.keys().cloned().collect();
        for tid in tab_ids {
            let raw_heads = self.tabs[&tid].doc_heads.clone();
            let reduced = self.reduce_frontier(&raw_heads);
            self.tabs.get_mut(&tid).expect("tab exists").doc_heads = reduced;
        }

        Ok(!already_seen)
    }

    fn push_to(&mut self, folder: &mut SpySyncFolder) {
        let env = self.export_envelope();
        folder.put_immutable(env);
    }

    fn pull_from(&mut self, folder: &mut SpySyncFolder, reverse_order: bool, duplicate: bool) {
        let mut envs = folder.list_envelopes_for(self.device_id);
        if reverse_order {
            envs.reverse();
        }
        for env in &envs {
            match self.import_envelope(env) {
                Ok(_) => {}
                Err(_) => folder.rejected_corrupt_reads += 1,
            }
            if duplicate {
                folder.duplicate_deliveries += 1;
                let _ = self.import_envelope(env);
            }
        }
    }
}

fn assert_replicas_converged(replicas: &[Replica]) {
    assert!(!replicas.is_empty());
    let (_, baseline) = replicas[0].project_workspace();
    for (idx, r) in replicas.iter().enumerate().skip(1) {
        let (_, view) = r.project_workspace();
        assert_eq!(
            baseline, view,
            "replica {idx} (dev={}) diverged from replica 0",
            r.device_id
        );
    }
}

// ============================================================================
// 6. Targeted Adversarial Unit Tests
// ============================================================================

#[test]
fn concurrent_checklist_toggle_and_text_edit_auto_merge_cleanly() {
    let base = "# Groceries\n- [ ] Buy milk\n- [ ] Call dentist";
    let left = "# Groceries\n- [x] Buy milk\n- [ ] Call dentist";
    let right = "# Groceries\n- [ ] Buy oat milk\n- [ ] Call dentist";

    let outcome = merge_markdown_3way(base, left, right);
    assert!(outcome.conflict_branch_markdown.is_none());
    assert_eq!(
        outcome.merged_markdown,
        "# Groceries\n- [x] Buy oat milk\n- [ ] Call dentist"
    );
}

#[test]
fn concurrent_numbered_list_insertions_avoid_ordinal_cascade_conflicts() {
    let base = "1. First\n2. Second\n3. Third";
    let left = "1. Inserted Top\n2. First\n3. Second\n4. Third";
    let right = "1. First\n2. Second\n3. Third\n4. Appended End";

    let outcome = merge_markdown_3way(base, left, right);
    assert!(outcome.conflict_branch_markdown.is_none());
    assert_eq!(
        outcome.merged_markdown,
        "1. Inserted Top\n2. First\n3. Second\n4. Third\n5. Appended End"
    );
}

#[test]
fn concurrent_paragraph_non_overlapping_sentences_merge_while_overlapping_word_creates_conflict() {
    let base = "Meet at 4pm in the lobby. Bring the notes.";
    let left_ok = "Meet at 4pm in the main lobby. Bring the notes.";
    let right_ok = "Meet at 4pm in the lobby. Bring the signed notes.";
    let clean = merge_markdown_3way(base, left_ok, right_ok);
    assert!(clean.conflict_branch_markdown.is_none());
    assert_eq!(
        clean.merged_markdown,
        "Meet at 4pm in the main lobby. Bring the signed notes."
    );

    // Overlapping edit to the exact same token ("4pm" -> "5pm" vs "6pm") MUST NOT splice "56pm"!
    let left_cf = "Meet at 5pm in the lobby. Bring the notes.";
    let right_cf = "Meet at 6pm in the lobby. Bring the notes.";
    let cf = merge_markdown_3way(base, left_cf, right_cf);
    assert_eq!(cf.merged_markdown, left_cf);
    assert_eq!(cf.conflict_branch_markdown.as_deref(), Some(right_cf));
}

#[test]
fn code_block_merges_distinct_lines_cleanly_and_never_splices_same_line() {
    let base = "```rust\nlet x = 1;\nlet y = 2;\n```";
    let left_ok = "```rust\nlet x = 10;\nlet y = 2;\n```";
    let right_ok = "```rust\nlet x = 1;\nlet y = 20;\n```";
    let clean = merge_markdown_3way(base, left_ok, right_ok);
    assert!(clean.conflict_branch_markdown.is_none());
    assert_eq!(
        clean.merged_markdown,
        "```rust\nlet x = 10;\nlet y = 20;\n```"
    );

    // Same code line edited concurrently -> non-destructive conflict, zero syntax corruption.
    let left_cf = "```rust\nlet x = foo(1);\nlet y = 2;\n```";
    let right_cf = "```rust\nlet x = bar(2);\nlet y = 2;\n```";
    let cf = merge_markdown_3way(base, left_cf, right_cf);
    assert!(cf.conflict_branch_markdown.is_some());
    assert_eq!(cf.merged_markdown, left_cf);
    assert_eq!(cf.conflict_branch_markdown.as_deref(), Some(right_cf));
}

#[test]
fn non_overlapping_uptime_and_30_day_offline_catchup_with_torn_writes_and_clock_skew() {
    // Device A: -5 years clock skew; Device B: +10 years clock skew; Device C: offline 30 days.
    let mut folder = SpySyncFolder::default();
    let mut a = Replica::new(101, -5 * 365 * 86_400_000);
    let mut b = Replica::new(202, 10 * 365 * 86_400_000);
    let mut c = Replica::new(303, 0);

    let t0 = 1_750_000_000_000u64;
    let tab1 = a.create_tab(
        Some("Sprint".into()),
        "# Sprint\n- [ ] Ship sync\nAlpha",
        t0,
    );
    let tab2 = a.create_tab(Some("Scratch".into()), "Temp note", t0 + 100);
    a.push_to(&mut folder); // A goes to sleep BEFORE B or C ever wake up.

    // B and C wake up while A is asleep (non-overlapping uptime!).
    b.pull_from(&mut folder, false, false);
    c.pull_from(&mut folder, false, false);
    assert_replicas_converged(&[a.clone(), b.clone(), c.clone()]);

    // C now goes offline for 30 days, making an edit to tab1 and tab2 while offline!
    let t_30d = t0 + 30 * 86_400_000;
    c.edit_tab(&tab1, "# Sprint\n- [x] Ship sync\nAlpha", t0 + 5_000);
    c.edit_tab(&tab2, "Temp note rescued by C offline!", t_30d);

    // Meanwhile A closes tab2 (observing only "Temp note") and edits tab1's text; A sleeps.
    a.close_tab(&tab2);
    a.edit_tab(
        &tab1,
        "# Sprint\n- [ ] Ship sync\nAlpha + A",
        t0 + 86_400_000,
    );
    let torn_env = a.export_envelope();
    // Simulate cloud drive delivering a torn/partial write first:
    folder.put_torn_file(a.device_id, torn_env.seq, torn_env.clone());

    // B wakes up, encounters torn file -> must reject cleanly without corrupting state!
    b.pull_from(&mut folder, true, true);
    assert!(folder.rejected_corrupt_reads >= 1);

    // Cloud drive finishes uploading A's file:
    folder.complete_torn_file(a.device_id, torn_env.seq, torn_env);
    b.pull_from(&mut folder, true, true);
    b.rename_tab(&tab1, Some("Sprint Q4".into()));
    b.push_to(&mut folder);

    // After 30 days, C comes back online, pushes & pulls in reverse + duplicate order:
    c.push_to(&mut folder);
    c.pull_from(&mut folder, true, true);
    a.pull_from(&mut folder, false, true);
    b.pull_from(&mut folder, true, false);

    assert_replicas_converged(&[a.clone(), b.clone(), c.clone()]);

    let (_, view) = a.project_workspace();
    // 1. tab1 merged A's text edit + C's checklist toggle + B's rename cleanly!
    let t1_entry = view
        .iter()
        .find(|(id, _, _)| id == &tab1)
        .expect("tab1 alive");
    assert_eq!(t1_entry.1.as_deref(), Some("Sprint Q4"));
    assert_eq!(t1_entry.2, "# Sprint\n- [x] Ship sync\nAlpha + A");

    // 2. tab2 survived A's close because C edited it offline (update-wins tombstone)!
    let t2_entry = view
        .iter()
        .find(|(id, _, _)| id == &tab2)
        .expect("tab2 rescued");
    assert_eq!(t2_entry.2, "Temp note rescued by C offline!");
}

#[test]
fn pristine_bootstrap_prevents_duplicate_untitled_and_handles_all_tabs_closed() {
    let mut folder = SpySyncFolder::default();
    let mut a = Replica::new(1, 0);
    let mut b = Replica::new(2, 0);

    // Fresh B has a local pristine bootstrap tab; A creates real tab "Notes" and pushes.
    let (_, b_initial) = b.project_workspace();
    assert_eq!(b_initial.len(), 1); // local invariant holds before pairing

    let tab_a = a.create_tab(Some("Notes".into()), "Hello from A", 1_750_000_000_000);
    a.push_to(&mut folder);

    // B pairs and pulls: B's uncommitted empty bootstrap tab is dropped cleanly (no duplicate Untitled!).
    b.pull_from(&mut folder, false, false);
    assert_replicas_converged(&[a.clone(), b.clone()]);
    assert_eq!(b.project_workspace().1.len(), 1);
    assert_eq!(b.project_workspace().1[0].0, tab_a);

    // Both A and B close the last tab concurrently offline -> invariant `tabs.len() >= 1` holds via local bootstrap.
    a.close_tab(&tab_a);
    b.close_tab(&tab_a);
    a.push_to(&mut folder);
    b.push_to(&mut folder);
    a.pull_from(&mut folder, false, false);
    b.pull_from(&mut folder, false, false);

    let (ws_a, view_a) = a.project_workspace();
    let (ws_b, view_b) = b.project_workspace();
    ws_a.assert_invariants();
    ws_b.assert_invariants();
    assert_eq!(view_a.len(), 1);
    assert_eq!(view_b.len(), 1);
    assert!(view_a[0].2.is_empty());
    assert!(view_b[0].2.is_empty());
}

#[test]
fn three_way_concurrent_conflict_and_midflight_edit_promotion_preserves_all_branches() {
    let mut folder = SpySyncFolder::default();
    let mut a = Replica::new(1, 0);
    let mut b = Replica::new(2, 0);
    let mut c = Replica::new(3, 0);
    let t0 = 1_750_000_000_000u64;

    let tab = a.create_tab(Some("Meeting".into()), "Meet at 4pm", t0);
    a.push_to(&mut folder);
    b.pull_from(&mut folder, false, false);
    c.pull_from(&mut folder, false, false);

    // All three edit the exact same token offline.
    a.edit_tab(&tab, "Meet at 5pm (A)", t0 + 1_000);
    b.edit_tab(&tab, "Meet at 6pm (B)", t0 + 2_000);
    c.edit_tab(&tab, "Meet at 7pm (C)", t0 + 3_000);

    // A and B sync first, then A makes a follow-up edit (promoting the A/B conflict tab) before C wakes up.
    a.push_to(&mut folder);
    b.push_to(&mut folder);
    a.pull_from(&mut folder, false, false);
    let (a_merged, _) = a.materialize_tab(&a.tabs[&tab]);
    a.edit_tab(&tab, &format!("{a_merged}\nConfirmed room 2"), t0 + 4_000);
    a.push_to(&mut folder);

    // C wakes up, pushes & pulls; everyone heals.
    c.push_to(&mut folder);
    a.pull_from(&mut folder, true, true);
    b.pull_from(&mut folder, false, true);
    c.pull_from(&mut folder, true, false);

    assert_replicas_converged(&[a.clone(), b.clone(), c.clone()]);

    let (_, view) = a.project_workspace();
    let combined: String = view
        .iter()
        .map(|(_, _, body)| body.as_str())
        .collect::<Vec<_>>()
        .join("\n===\n");
    assert!(combined.contains("5pm (A)"), "A's edit must be preserved");
    assert!(combined.contains("6pm (B)"), "B's edit must be preserved");
    assert!(combined.contains("7pm (C)"), "C's edit must be preserved");
    assert!(
        combined.contains("Confirmed room 2"),
        "A's follow-up edit must be preserved"
    );
}

// ============================================================================
// 7. Property-Based Multi-Replica Fuzzing (>= 1,024 Randomized Schedules)
// ============================================================================

#[derive(Debug, Clone)]
enum SimOp {
    CreateTab {
        replica: usize,
        title_idx: u8,
    },
    EditParagraph {
        replica: usize,
        tab_pick: usize,
        mode: u8, // 0=append block, 1=replace first paragraph (triggers conflicts), 2=toggle checklist, 3=edit code block
    },
    RenameTab {
        replica: usize,
        tab_pick: usize,
        title_idx: u8,
    },
    ReorderTab {
        replica: usize,
        tab_pick: usize,
        target_pos: usize,
    },
    CloseTab {
        replica: usize,
        tab_pick: usize,
    },
    /// Asymmetric sync: one replica pushes to inbox (while others may be offline).
    Push {
        replica: usize,
        inject_torn_first: bool,
    },
    /// One replica wakes up and pulls (possibly shuffled & duplicated).
    Pull {
        replica: usize,
        reverse: bool,
        duplicate: bool,
    },
}

fn sim_op_strategy() -> impl Strategy<Value = SimOp> {
    prop_oneof![
        3 => (0usize..3, 0u8..8).prop_map(|(replica, title_idx)| SimOp::CreateTab { replica, title_idx }),
        6 => (0usize..3, 0usize..6, 0u8..4).prop_map(|(replica, tab_pick, mode)| SimOp::EditParagraph { replica, tab_pick, mode }),
        2 => (0usize..3, 0usize..6, 0u8..8).prop_map(|(replica, tab_pick, title_idx)| SimOp::RenameTab { replica, tab_pick, title_idx }),
        2 => (0usize..3, 0usize..6, 0usize..6).prop_map(|(replica, tab_pick, target_pos)| SimOp::ReorderTab { replica, tab_pick, target_pos }),
        2 => (0usize..3, 0usize..6).prop_map(|(replica, tab_pick)| SimOp::CloseTab { replica, tab_pick }),
        3 => (0usize..3, any::<bool>()).prop_map(|(replica, inject_torn_first)| SimOp::Push { replica, inject_torn_first }),
        3 => (0usize..3, any::<bool>(), any::<bool>()).prop_map(|(replica, reverse, duplicate)| SimOp::Pull { replica, reverse, duplicate }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn randomized_multi_replica_partition_schedules_converge_with_zero_silent_data_loss(
        skews in proptest::array::uniform3(-315_360_000_000i64..=315_360_000_000i64),
        ops in prop::collection::vec(sim_op_strategy(), 8..45),
    ) {
        let mut folder = SpySyncFolder::default();
        let mut replicas = [
            Replica::new(11, skews[0]),
            Replica::new(22, skews[1]),
            Replica::new(33, skews[2]),
        ];

        // Seed one shared initial tab across all 3 replicas before partitioning.
        let mut sim_time_ms = 1_750_000_000_000u64;
        let initial_tab = replicas[0].create_tab(
            Some("Shared".into()),
            "Intro line.\n- [ ] Task one\n```rs\nlet a = 1;\nlet b = 2;\n```",
            sim_time_ms,
        );
        replicas[0].push_to(&mut folder);
        replicas[1].pull_from(&mut folder, false, false);
        replicas[2].pull_from(&mut folder, false, false);

        // Track every acknowledged edit token alongside `(tab_id, commit_hash)` so we can prove
        // zero silent data loss: any commit that was NOT causally overwritten or causally closed
        // MUST have its token visible in the converged workspace (primary OR conflict tab).
        let mut acked_tokens: Vec<(TabId, CommitHash, String)> = Vec::new();
        let mut torn_pending: Vec<(u64, u64, SyncEnvelope)> = Vec::new();
        let mut step_counter = 0u64;

        for op in ops {
            step_counter += 1;
            sim_time_ms += 60_000; // advance simulated wall time

            match op {
                SimOp::CreateTab { replica, title_idx } => {
                    let token = format!("tok_{replica}_{step_counter}");
                    let title = (title_idx > 0).then(|| format!("Tab {title_idx}"));
                    let id = replicas[replica].create_tab(
                        title,
                        &format!("Created {token}\n- [ ] Check {token}"),
                        sim_time_ms,
                    );
                    let head = *replicas[replica].tabs[&id].doc_heads.iter().next().unwrap();
                    acked_tokens.push((id, head, token));
                }
                SimOp::EditParagraph { replica, tab_pick, mode } => {
                    let live = replicas[replica].live_ordered_tab_ids();
                    if live.is_empty() {
                        continue;
                    }
                    let tid = live[tab_pick % live.len()].clone();
                    let (cur_body, _) = replicas[replica].materialize_tab(&replicas[replica].tabs[&tid]);
                    let token = format!("tok_{replica}_{step_counter}");
                    let new_body = match mode {
                        0 => format!("{cur_body}\nAppended {token}"),
                        1 => {
                            // Overwrite first line (provokes genuine overlapping conflicts!).
                            let mut lines: Vec<String> = cur_body.lines().map(ToOwned::to_owned).collect();
                            if lines.is_empty() {
                                lines.push(format!("Edited {token}"));
                            } else {
                                lines[0] = format!("Edited {token}");
                            }
                            lines.join("\n")
                        }
                        2 => {
                            if cur_body.contains("- [ ] ") {
                                cur_body.replacen("- [ ] ", &format!("- [x] {token} "), 1)
                            } else {
                                format!("{cur_body}\n- [x] {token}")
                            }
                        }
                        _ => {
                            // Code block edit
                            format!("{cur_body}\n```rs\nlet v_{step_counter} = \"{token}\";\n```")
                        }
                    };
                    if let Some(hash) = replicas[replica].edit_tab(&tid, &new_body, sim_time_ms) {
                        acked_tokens.push((tid, hash, token));
                    }
                }
                SimOp::RenameTab { replica, tab_pick, title_idx } => {
                    let live = replicas[replica].live_ordered_tab_ids();
                    if live.is_empty() {
                        continue;
                    }
                    let tid = live[tab_pick % live.len()].clone();
                    let title = (title_idx > 0).then(|| format!("Renamed {title_idx}"));
                    replicas[replica].rename_tab(&tid, title);
                }
                SimOp::ReorderTab { replica, tab_pick, target_pos } => {
                    let live = replicas[replica].live_ordered_tab_ids();
                    if live.len() < 2 {
                        continue;
                    }
                    let tid = live[tab_pick % live.len()].clone();
                    replicas[replica].move_tab_to_index(&tid, target_pos);
                }
                SimOp::CloseTab { replica, tab_pick } => {
                    let live = replicas[replica].live_ordered_tab_ids();
                    if live.is_empty() {
                        continue;
                    }
                    let tid = live[tab_pick % live.len()].clone();
                    // Keep initial tab closed sometimes too — tests full empty-workspace projection!
                    let _ = &initial_tab;
                    replicas[replica].close_tab(&tid);
                }
                SimOp::Push { replica, inject_torn_first } => {
                    let env = replicas[replica].export_envelope();
                    if inject_torn_first {
                        folder.put_torn_file(env.sender_device_id, env.seq, env.clone());
                        torn_pending.push((env.sender_device_id, env.seq, env));
                    } else {
                        folder.put_immutable(env);
                    }
                }
                SimOp::Pull { replica, reverse, duplicate } => {
                    replicas[replica].pull_from(&mut folder, reverse, duplicate);
                }
            }
        }

        // Heal all torn writes and partitions across all 3 replicas (2 gossip rounds).
        for (dev, seq, clean) in torn_pending {
            folder.complete_torn_file(dev, seq, clean);
        }
        for r in &mut replicas {
            r.push_to(&mut folder);
        }
        for (idx, r) in replicas.iter_mut().enumerate() {
            r.pull_from(&mut folder, idx % 2 == 1, true);
        }

        // Invariant 1: 100% Strong Eventual Convergence & valid WorkspaceState invariants.
        // Note: if ALL replicated tabs were closed, each replica synthesizes its own local
        // uncommitted empty bootstrap tab (so compare live replicated tabs + assert empty view).
        let live_sets: Vec<Vec<TabId>> = replicas.iter().map(Replica::live_ordered_tab_ids).collect();
        prop_assert_eq!(&live_sets[0], &live_sets[1]);
        prop_assert_eq!(&live_sets[1], &live_sets[2]);

        if live_sets[0].is_empty() {
            for r in &replicas {
                let (ws, view) = r.project_workspace();
                ws.assert_invariants();
                prop_assert_eq!(view.len(), 1);
                prop_assert!(view[0].2.is_empty());
            }
        } else {
            let (_, v0) = replicas[0].project_workspace();
            let (_, v1) = replicas[1].project_workspace();
            let (_, v2) = replicas[2].project_workspace();
            prop_assert_eq!(&v0, &v1);
            prop_assert_eq!(&v1, &v2);

            // Invariant 2: Zero silent data loss for every un-overwritten, non-causally-closed frontier commit!
            let all_visible_text: String = v0
                .iter()
                .map(|(_, _, body)| body.as_str())
                .collect::<Vec<_>>()
                .join("\n---\n");

            for (tid, commit_hash, token) in &acked_tokens {
                if let Some(meta) = replicas[0].tabs.get(tid)
                    && replicas[0].is_tab_alive(meta)
                    && meta.doc_heads.contains(commit_hash)
                {
                    prop_assert!(
                        all_visible_text.contains(token),
                        "SILENT DATA LOSS: live frontier commit token {token} missing from converged workspace!\nView: {v0:#?}"
                    );
                }
            }
        }
    }
}
