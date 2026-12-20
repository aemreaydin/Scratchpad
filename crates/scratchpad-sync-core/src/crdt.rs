use crate::merge::{make_conflict_tab_id, merge_markdown_3way};
use scratchpad_crypto::DevicePublicIdentity;
use scratchpad_storage::is_safe_tab_id;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const SYNC_SCHEMA_VERSION: u32 = 1;
pub const MAX_SYNC_TABS: usize = 1024;
pub const MAX_SYNC_DEVICES: usize = 64;

pub type CommitHash = [u8; 32];
pub type DeviceId = [u8; 16];

const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn b62_idx(b: u8) -> usize {
    match b {
        b'0'..=b'9' => (b - b'0') as usize,
        b'A'..=b'Z' => 10 + (b - b'A') as usize,
        b'a'..=b'z' => 36 + (b - b'a') as usize,
        _ => 0,
    }
}

/// Computes a lexicographic base-62 key strictly between `left` and `right`.
pub fn fractional_midpoint(left: Option<&str>, right: Option<&str>) -> String {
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
            0
        };
        if hi > lo + 1 {
            let mid = lo + (hi - lo) / 2;
            out.push(BASE62[mid]);
            return String::from_utf8(out).expect("ASCII");
        }
        out.push(BASE62[lo]);
        i += 1;
        if right.is_some() && i >= b.len() && i >= a.len() {
            out.push(b'V');
            return String::from_utf8(out).expect("ASCII");
        }
    }
}

/// Per-field Causal Lamport Clock immune to BIOS/NTP wall-clock skew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LamportClock {
    pub tick: u64,
    pub device_id: DeviceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lww<T> {
    pub value: T,
    pub clock: LamportClock,
}

impl<T: Clone + Ord> Lww<T> {
    /// Strict join-semilattice merge (commutative, associative, idempotent even on equal clocks).
    pub fn merge(&mut self, other: &Self) {
        if other.clock > self.clock || (other.clock == self.clock && other.value > self.value) {
            self.value = other.value.clone();
            self.clock = other.clock;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabTombstone {
    pub closed_at: LamportClock,
    pub observed_doc_heads: BTreeSet<CommitHash>,
}

impl TabTombstone {
    pub fn merge(&mut self, other: &Self) {
        if other.closed_at > self.closed_at {
            self.closed_at = other.closed_at;
        }
        for h in &other.observed_doc_heads {
            self.observed_doc_heads.insert(*h);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedTabMeta {
    pub id: String,
    pub created_at: LamportClock,
    pub custom_title: Lww<Option<String>>,
    pub order_key: Lww<String>,
    pub doc_heads: BTreeSet<CommitHash>,
    pub tombstone: Option<TabTombstone>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCommit {
    pub version: u16,
    pub tab_id: String,
    pub parents: Vec<CommitHash>, // sorted ascending
    pub device_id: DeviceId,
    pub lamport: u64,
    pub created_unix_ms: u64, // advisory display timestamp only
    pub body: String,
}

impl DocCommit {
    pub fn commit_hash(&self) -> CommitHash {
        let mut h = blake3::Hasher::new();
        h.update(b"scratchpad.sync.v1.commit\0");
        h.update(&self.version.to_be_bytes());
        h.update(&(self.tab_id.len() as u32).to_be_bytes());
        h.update(self.tab_id.as_bytes());
        h.update(&(self.parents.len() as u32).to_be_bytes());
        for p in &self.parents {
            h.update(p);
        }
        h.update(&self.device_id);
        h.update(&self.lamport.to_be_bytes());
        h.update(&self.created_unix_ms.to_be_bytes());
        h.update(&(self.body.len() as u64).to_be_bytes());
        h.update(self.body.as_bytes());
        *h.finalize().as_bytes()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerWatermark {
    pub observed_vault_lamport: u64,
    pub last_sync_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedConflictTab {
    pub id: String,
    pub title: String,
    pub order_key: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicatedPayload {
    pub schema_version: u32,
    pub vault_id: String,
    pub gc_epoch: u64,
    pub tabs: BTreeMap<String, SyncedTabMeta>,
    pub commits: BTreeMap<String, DocCommit>, // hex(CommitHash) -> DocCommit
    pub peer_watermarks: BTreeMap<String, PeerWatermark>,
    pub roster: Vec<DevicePublicIdentity>,
}

/// Complete local replicated CRDT + Merkle-DAG state persisted under `<storage_dir>/sync/state.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceCrdtState {
    pub schema_version: u32,
    pub vault_id: String,
    pub gc_epoch: u64,
    pub lamport: u64,
    pub tabs: BTreeMap<String, SyncedTabMeta>,
    pub commits: BTreeMap<String, DocCommit>, // hex(CommitHash) -> DocCommit
    pub peer_watermarks: BTreeMap<String, PeerWatermark>,
    pub roster: Vec<DevicePublicIdentity>,
    pub revoked_devices: BTreeSet<DeviceId>,
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

impl WorkspaceCrdtState {
    pub fn new(vault_id: String) -> Self {
        Self {
            schema_version: SYNC_SCHEMA_VERSION,
            vault_id,
            gc_epoch: 0,
            lamport: 0,
            tabs: BTreeMap::new(),
            commits: BTreeMap::new(),
            peer_watermarks: BTreeMap::new(),
            roster: Vec::new(),
            revoked_devices: BTreeSet::new(),
        }
    }

    pub fn next_clock(&mut self, device_id: DeviceId) -> LamportClock {
        self.lamport = self.lamport.saturating_add(1);
        LamportClock {
            tick: self.lamport,
            device_id,
        }
    }

    pub fn get_commit(&self, hash: &CommitHash) -> Option<&DocCommit> {
        self.commits.get(&hex_encode(hash))
    }

    pub fn insert_commit(&mut self, commit: DocCommit) -> CommitHash {
        let hash = commit.commit_hash();
        self.lamport = self.lamport.max(commit.lamport);
        self.commits.entry(hex_encode(&hash)).or_insert(commit);
        hash
    }

    pub fn is_ancestor(&self, candidate_ancestor: &CommitHash, descendant: &CommitHash) -> bool {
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
            if let Some(c) = self.get_commit(&cur) {
                for p in &c.parents {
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
            if let Some(c) = self.get_commit(&cur) {
                for p in &c.parents {
                    queue.push_back(*p);
                }
            }
        }
        out
    }

    pub fn reduce_frontier(&self, heads: &BTreeSet<CommitHash>) -> BTreeSet<CommitHash> {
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

    /// Update-wins liveness: alive iff no tombstone OR at least one head is not causally observed.
    pub fn is_tab_alive(&self, meta: &SyncedTabMeta) -> bool {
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

    pub fn live_ordered_tab_ids(&self) -> Vec<String> {
        let mut live: Vec<(&String, &String)> = self
            .tabs
            .values()
            .filter(|m| is_safe_tab_id(&m.id) && self.is_tab_alive(m))
            .map(|m| (&m.order_key.value, &m.id))
            .collect();
        live.sort();
        live.into_iter().map(|(_, id)| id.clone()).collect()
    }

    fn find_lca_body(&self, left: &CommitHash, right: &CommitHash) -> String {
        let anc_l = self.ancestors_of(left);
        let anc_r = self.ancestors_of(right);
        let common: BTreeSet<CommitHash> = anc_l.intersection(&anc_r).copied().collect();
        if common.is_empty() {
            return String::new();
        }
        let maximal = self.reduce_frontier(&common);
        let best = maximal
            .iter()
            .max_by_key(|h| (self.get_commit(h).map_or(0, |c| c.lamport), **h))
            .expect("non-empty maximal LCA");
        self.get_commit(best)
            .map(|c| c.body.clone())
            .unwrap_or_default()
    }

    pub fn materialize_tab(&self, meta: &SyncedTabMeta) -> (String, Vec<DerivedConflictTab>) {
        if meta.doc_heads.is_empty() {
            return (String::new(), Vec::new());
        }
        let sorted_heads: Vec<CommitHash> = meta.doc_heads.iter().copied().collect();
        if sorted_heads.len() == 1 {
            let body = self
                .get_commit(&sorted_heads[0])
                .map(|c| c.body.clone())
                .unwrap_or_default();
            return (body, Vec::new());
        }

        let mut acc_hash = sorted_heads[0];
        let mut acc_body = self
            .get_commit(&acc_hash)
            .map(|c| c.body.clone())
            .unwrap_or_default();
        let mut conflicts = Vec::new();

        for &next_hash in &sorted_heads[1..] {
            let next_body = self
                .get_commit(&next_hash)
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

    /// Projects all live tabs (including any unpromoted derived conflict tabs) in deterministic order.
    pub fn project_tabs(&self) -> Vec<(String, Option<String>, String)> {
        let mut entries: Vec<(String, String, Option<String>, String)> = Vec::new();
        let mut seen = BTreeSet::new();

        for id in self.live_ordered_tab_ids() {
            let meta = &self.tabs[&id];
            let (body, conflicts) = self.materialize_tab(meta);
            if seen.insert(id.to_ascii_lowercase()) {
                entries.push((
                    meta.order_key.value.clone(),
                    id.clone(),
                    meta.custom_title.value.clone(),
                    body,
                ));
            }
            for cf in conflicts {
                if !self.tabs.contains_key(&cf.id) && seen.insert(cf.id.to_ascii_lowercase()) {
                    entries.push((cf.order_key, cf.id, Some(cf.title), cf.body));
                }
            }
        }

        entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        entries
            .into_iter()
            .map(|(_, id, title, body)| (id, title, body))
            .collect()
    }

    /// Promotes any derived conflict branches on `tab_id` into persistent replicated tabs before
    /// collapsing a multi-head frontier on a human edit.
    pub fn promote_conflicts_for_tab(&mut self, tab_id: &str) {
        let Some(meta) = self.tabs.get(tab_id).cloned() else {
            return;
        };
        let (_, conflicts) = self.materialize_tab(&meta);
        for cf in conflicts {
            if !self.tabs.contains_key(&cf.id) && is_safe_tab_id(&cf.id) {
                let cf_commit = DocCommit {
                    version: 1,
                    tab_id: cf.id.clone(),
                    parents: Vec::new(),
                    device_id: [0u8; 16],
                    lamport: 1,
                    created_unix_ms: 0,
                    body: cf.body.clone(),
                };
                let cf_hash = self.insert_commit(cf_commit);
                let mut cf_heads = BTreeSet::new();
                cf_heads.insert(cf_hash);
                let det_clock = LamportClock {
                    tick: 1,
                    device_id: [0u8; 16],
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
    }

    /// Merges an authenticated remote `ReplicatedPayload` into local CRDT state.
    pub fn merge_remote(&mut self, remote: &ReplicatedPayload) {
        self.gc_epoch = self.gc_epoch.max(remote.gc_epoch);

        for (hash_hex, commit) in &remote.commits {
            if !is_safe_tab_id(&commit.tab_id) {
                continue;
            }
            if hex_encode(&commit.commit_hash()) != *hash_hex {
                continue; // reject tampered content-addressed commit
            }
            self.lamport = self.lamport.max(commit.lamport);
            self.commits
                .entry(hash_hex.clone())
                .or_insert_with(|| commit.clone());
        }

        for (tab_id, rmeta) in &remote.tabs {
            if !is_safe_tab_id(tab_id) || tab_id != &rmeta.id {
                continue;
            }
            if self.tabs.len() >= MAX_SYNC_TABS && !self.tabs.contains_key(tab_id) {
                continue;
            }
            self.lamport = self
                .lamport
                .max(rmeta.created_at.tick)
                .max(rmeta.custom_title.clock.tick)
                .max(rmeta.order_key.clock.tick);
            if let Some(ref tomb) = rmeta.tombstone {
                self.lamport = self.lamport.max(tomb.closed_at.tick);
            }

            if let Some(local) = self.tabs.get_mut(tab_id) {
                if rmeta.created_at < local.created_at {
                    local.created_at = rmeta.created_at;
                }
                local.custom_title.merge(&rmeta.custom_title);
                local.order_key.merge(&rmeta.order_key);
                for h in &rmeta.doc_heads {
                    local.doc_heads.insert(*h);
                }
                match (&mut local.tombstone, &rmeta.tombstone) {
                    (Some(lt), Some(rt)) => lt.merge(rt),
                    (None, Some(rt)) => local.tombstone = Some(rt.clone()),
                    _ => {}
                }
            } else {
                self.tabs.insert(tab_id.clone(), rmeta.clone());
            }
        }

        for (dev_hex, wm) in &remote.peer_watermarks {
            self.peer_watermarks
                .entry(dev_hex.clone())
                .and_modify(|cur| {
                    if wm.observed_vault_lamport > cur.observed_vault_lamport {
                        *cur = wm.clone();
                    }
                })
                .or_insert_with(|| wm.clone());
        }

        for dev in &remote.roster {
            if dev.verify_self_consistency()
                && !self.revoked_devices.contains(&dev.device_id)
                && !self.roster.iter().any(|d| d.device_id == dev.device_id)
                && self.roster.len() < MAX_SYNC_DEVICES
            {
                self.roster.push(dev.clone());
            }
        }

        let ids: Vec<String> = self.tabs.keys().cloned().collect();
        for tid in ids {
            let raw = self.tabs[&tid].doc_heads.clone();
            let reduced = self.reduce_frontier(&raw);
            self.tabs.get_mut(&tid).expect("tab exists").doc_heads = reduced;
        }
    }

    pub fn to_replicated_payload(&self) -> ReplicatedPayload {
        ReplicatedPayload {
            schema_version: self.schema_version,
            vault_id: self.vault_id.clone(),
            gc_epoch: self.gc_epoch,
            tabs: self.tabs.clone(),
            commits: self.commits.clone(),
            peer_watermarks: self.peer_watermarks.clone(),
            roster: self.roster.clone(),
        }
    }
}
