use crate::editor::SlotDocument;
use crate::model::{Block, BlockKind, Position, Selection};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

pub const DEFAULT_NEW_TAB_TITLE: &str = "Untitled";

/// Stable, filesystem-safe identifier for a dynamically allocated tab.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TabId(pub String);

impl TabId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Validates that an ID is a safe ASCII filename stem (no path separators, traversal, or reserved chars).
    pub fn is_safe(raw: &str) -> bool {
        let len = raw.len();
        if len == 0 || len > 64 {
            return false;
        }
        if !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return false;
        }
        let upper = raw.to_ascii_uppercase();
        !matches!(
            upper.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "META"
                | "MANIFEST"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
    }

    pub fn from_seq(seq: u64) -> Self {
        Self(format!("tab-{seq}"))
    }
}

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn normalize_title_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_custom_title(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let norm = normalize_title_whitespace(&s);
        (!norm.is_empty()).then_some(norm)
    })
}

/// Derives a normalized tab title from document blocks without mutating document state.
/// Uses the first non-empty `Heading` block (`#`, `##`, `###`), otherwise `"Untitled"`.
pub fn derive_tab_title(blocks: &[Block]) -> String {
    for block in blocks {
        if matches!(block.kind, BlockKind::Heading(_)) {
            let norm = normalize_title_whitespace(&block.text);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    DEFAULT_NEW_TAB_TITLE.to_owned()
}

/// Grapheme-safe truncated title helper.
pub fn truncate_title_graphemes(title: &str, max_graphemes: usize) -> String {
    if max_graphemes == 0 {
        return String::new();
    }
    let count = title.graphemes(true).count();
    if count <= max_graphemes {
        return title.to_owned();
    }
    let keep = max_graphemes.saturating_sub(1);
    let mut out: String = title.graphemes(true).take(keep).collect();
    out.push('…');
    out
}

/// Grapheme-safe truncated tab label derived from [`derive_tab_title`].
pub fn derive_tab_title_truncated(blocks: &[Block], max_graphemes: usize) -> String {
    truncate_title_graphemes(&derive_tab_title(blocks), max_graphemes)
}

#[derive(Debug, Clone)]
pub struct TabEntry {
    pub id: TabId,
    pub custom_title: Option<String>,
    pub doc: SlotDocument,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseTabOutcome {
    pub closed_id: TabId,
    pub active_id: TabId,
    /// Present when closing the last remaining tab replaced it with a fresh empty tab.
    pub replacement_created: Option<TabId>,
}

/// OS-agnostic dynamic multi-tab scratchpad state (invariant: `tabs.len() >= 1` and `active_index < tabs.len()`).
#[derive(Debug, Clone)]
pub struct WorkspaceState {
    tabs: Vec<TabEntry>,
    active_index: usize,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceState {
    pub fn new() -> Self {
        Self {
            tabs: vec![TabEntry {
                id: TabId::from_seq(1),
                custom_title: None,
                doc: SlotDocument::new(),
            }],
            active_index: 0,
        }
    }

    pub fn from_tabs(
        raw_tabs: Vec<(TabId, Option<String>, String)>,
        active_id: Option<&TabId>,
    ) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut tabs = Vec::with_capacity(raw_tabs.len().max(1));
        for (id, title, md) in raw_tabs {
            if !TabId::is_safe(id.as_str()) || !seen.insert(id.as_str().to_ascii_lowercase()) {
                continue;
            }
            tabs.push(TabEntry {
                id,
                custom_title: normalize_custom_title(title),
                doc: SlotDocument::from_markdown(&md),
            });
        }
        if tabs.is_empty() {
            tabs.push(TabEntry {
                id: TabId::from_seq(1),
                custom_title: None,
                doc: SlotDocument::new(),
            });
        }
        let active_index = active_id
            .and_then(|aid| tabs.iter().position(|t| &t.id == aid))
            .unwrap_or(0);
        Self { tabs, active_index }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn tabs(&self) -> &[TabEntry] {
        &self.tabs
    }

    pub fn ordered_ids(&self) -> Vec<TabId> {
        self.tabs.iter().map(|t| t.id.clone()).collect()
    }

    pub fn active_tab_index(&self) -> usize {
        self.active_index
    }

    pub fn active_tab_id(&self) -> &TabId {
        &self.tabs[self.active_index].id
    }

    pub fn active(&self) -> &SlotDocument {
        &self.tabs[self.active_index].doc
    }

    pub fn active_mut(&mut self) -> &mut SlotDocument {
        &mut self.tabs[self.active_index].doc
    }

    pub fn tab(&self, idx: usize) -> Option<&TabEntry> {
        self.tabs.get(idx)
    }

    pub fn tab_mut(&mut self, idx: usize) -> Option<&mut TabEntry> {
        self.tabs.get_mut(idx)
    }

    pub fn index_of_id(&self, id: &TabId) -> Option<usize> {
        self.tabs.iter().position(|t| &t.id == id)
    }

    pub fn tab_by_id(&self, id: &TabId) -> Option<&TabEntry> {
        self.tabs.iter().find(|t| &t.id == id)
    }

    pub fn tab_occupied(&self, idx: usize) -> bool {
        self.tabs.get(idx).is_some_and(|t| !t.doc.is_empty())
    }

    pub fn tab_title(&self, idx: usize) -> String {
        let Some(entry) = self.tabs.get(idx) else {
            return DEFAULT_NEW_TAB_TITLE.to_owned();
        };
        if let Some(ref custom) = entry.custom_title {
            custom.clone()
        } else {
            derive_tab_title(entry.doc.blocks())
        }
    }

    pub fn tab_label(&self, idx: usize, max_graphemes: usize) -> String {
        truncate_title_graphemes(&self.tab_title(idx), max_graphemes)
    }

    pub fn custom_title(&self, idx: usize) -> Option<&str> {
        self.tabs.get(idx).and_then(|t| t.custom_title.as_deref())
    }

    /// Creates and inserts a new tab at the end (returning its index). Rejects duplicate/unsafe IDs.
    pub fn create_tab(
        &mut self,
        id: TabId,
        custom_title: Option<String>,
        markdown: &str,
        activate: bool,
    ) -> Option<usize> {
        let key = id.as_str().to_ascii_lowercase();
        if !TabId::is_safe(id.as_str())
            || self
                .tabs
                .iter()
                .any(|t| t.id.as_str().to_ascii_lowercase() == key)
        {
            return None;
        }
        let idx = self.tabs.len();
        self.tabs.push(TabEntry {
            id,
            custom_title: normalize_custom_title(custom_title),
            doc: SlotDocument::from_markdown(markdown),
        });
        if activate {
            self.active_index = idx;
        }
        Some(idx)
    }

    /// Closes the tab at `idx`. If closing the last remaining tab, replaces it with a fresh empty
    /// tab using `replacement_id` so the workspace is never empty.
    pub fn close_tab(&mut self, idx: usize, replacement_id: TabId) -> Option<CloseTabOutcome> {
        if idx >= self.tabs.len() {
            return None;
        }
        if self.tabs.len() == 1 {
            let safe_replacement = if TabId::is_safe(replacement_id.as_str())
                && !replacement_id
                    .as_str()
                    .eq_ignore_ascii_case(self.tabs[0].id.as_str())
            {
                replacement_id
            } else if !self.tabs[0].id.as_str().eq_ignore_ascii_case("tab-1") {
                TabId::from_seq(1)
            } else {
                TabId::from_seq(2)
            };
            let closed_id = std::mem::replace(&mut self.tabs[0].id, safe_replacement.clone());
            self.tabs[0].custom_title = None;
            self.tabs[0].doc = SlotDocument::new();
            self.active_index = 0;
            return Some(CloseTabOutcome {
                closed_id,
                active_id: safe_replacement.clone(),
                replacement_created: Some(safe_replacement),
            });
        }

        let removed = self.tabs.remove(idx);
        if idx < self.active_index {
            self.active_index -= 1;
        } else if self.active_index >= self.tabs.len() {
            self.active_index = self.tabs.len() - 1;
        }
        Some(CloseTabOutcome {
            closed_id: removed.id,
            active_id: self.tabs[self.active_index].id.clone(),
            replacement_created: None,
        })
    }

    pub fn rename_tab(&mut self, idx: usize, title: Option<String>) -> bool {
        let Some(entry) = self.tabs.get_mut(idx) else {
            return false;
        };
        let norm = normalize_custom_title(title);
        if entry.custom_title == norm {
            return false;
        }
        entry.custom_title = norm;
        true
    }

    /// Moves a tab from `from` to `to` while keeping the active tab pointing to the same tab ID.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        let active_id = self.tabs[self.active_index].id.clone();
        let entry = self.tabs.remove(from);
        self.tabs.insert(to, entry);
        self.active_index = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
        true
    }

    pub fn switch_tab(&mut self, idx: usize) -> bool {
        if idx >= self.tabs.len() || idx == self.active_index {
            return false;
        }
        self.active_index = idx;
        true
    }

    pub fn switch_tab_by_id(&mut self, id: &TabId) -> bool {
        let Some(idx) = self.index_of_id(id) else {
            return false;
        };
        self.switch_tab(idx)
    }

    pub fn next_tab(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.active_index = (self.active_index + 1) % self.tabs.len();
        true
    }

    pub fn prev_tab(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.active_index = (self.active_index + self.tabs.len() - 1) % self.tabs.len();
        true
    }

    pub fn export_all_tabs(&self) -> Vec<(TabId, String)> {
        self.tabs
            .iter()
            .map(|t| (t.id.clone(), t.doc.to_markdown()))
            .collect()
    }

    pub fn any_dirty(&self) -> bool {
        self.tabs.iter().any(|t| t.doc.is_dirty())
    }

    pub fn clear_all_dirty(&mut self) {
        for tab in &mut self.tabs {
            tab.doc.clear_dirty();
        }
    }

    /// Replaces a clean tab's markdown body and title from an external sync event.
    /// Returns `true` if content or title changed.
    pub fn reload_tab_markdown(
        &mut self,
        id: &TabId,
        markdown: &str,
        title: Option<String>,
    ) -> bool {
        let Some(idx) = self.index_of_id(id) else {
            return false;
        };
        let norm_title = normalize_custom_title(title);
        let tab = &mut self.tabs[idx];
        let body_same = tab.doc.to_markdown() == markdown;
        let title_same = tab.custom_title == norm_title;
        if body_same && title_same {
            return false;
        }
        if !body_same {
            let prev_sel = tab.doc.selection();
            let mut next_doc = SlotDocument::from_markdown(markdown);
            clamp_doc_selection(&mut next_doc, prev_sel);
            next_doc.clear_dirty();
            tab.doc = next_doc;
        }
        tab.custom_title = norm_title;
        true
    }

    /// Reconciles the tab strip against a merged manifest snapshot while preserving
    /// in-memory `SlotDocument` state (undo stack, caret) for unchanged tabs and keeping
    /// the current active tab focused whenever it still exists.
    pub fn reconcile_tabs(
        &mut self,
        incoming: Vec<(TabId, Option<String>, String)>,
        preferred_active: &TabId,
    ) -> bool {
        if incoming.is_empty() {
            return false;
        }
        let prev_active_id = self.active_tab_id().clone();
        let mut existing: std::collections::HashMap<TabId, TabEntry> =
            self.tabs.drain(..).map(|t| (t.id.clone(), t)).collect();

        const MAX_RECONCILE_TABS: usize = 256;
        let mut seen = std::collections::HashSet::new();
        let mut rebuilt = Vec::with_capacity(incoming.len().min(MAX_RECONCILE_TABS));
        for (id, title, md) in incoming {
            if rebuilt.len() >= MAX_RECONCILE_TABS || !TabId::is_safe(id.as_str()) {
                continue;
            }
            if !seen.insert(id.as_str().to_ascii_lowercase()) {
                continue;
            }
            let norm_title = normalize_custom_title(title);
            if let Some(mut old) = existing.remove(&id) {
                if old.doc.to_markdown() != md {
                    let prev_sel = old.doc.selection();
                    let mut next_doc = SlotDocument::from_markdown(&md);
                    clamp_doc_selection(&mut next_doc, prev_sel);
                    next_doc.clear_dirty();
                    old.doc = next_doc;
                }
                old.custom_title = norm_title;
                rebuilt.push(old);
            } else {
                let mut doc = SlotDocument::from_markdown(&md);
                doc.clear_dirty();
                rebuilt.push(TabEntry {
                    id,
                    custom_title: norm_title,
                    doc,
                });
            }
        }
        if rebuilt.is_empty() {
            rebuilt.push(TabEntry {
                id: TabId::from_seq(1),
                custom_title: None,
                doc: SlotDocument::new(),
            });
        }
        self.tabs = rebuilt;
        self.active_index = self
            .tabs
            .iter()
            .position(|t| t.id == prev_active_id)
            .or_else(|| self.tabs.iter().position(|t| t.id == *preferred_active))
            .unwrap_or(0);
        true
    }

    /// Removes a tab deleted externally (keeping at least one tab open).
    pub fn remove_tab_externally(&mut self, id: &TabId) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let Some(idx) = self.index_of_id(id) else {
            return false;
        };
        let active_id = self.active_tab_id().clone();
        self.tabs.remove(idx);
        if active_id == *id {
            self.active_index = idx.min(self.tabs.len() - 1);
        } else {
            self.active_index = self
                .tabs
                .iter()
                .position(|t| t.id == active_id)
                .unwrap_or(0);
        }
        true
    }

    pub fn assert_invariants(&self) {
        assert!(!self.tabs.is_empty(), "workspace must always have >= 1 tab");
        assert!(
            self.active_index < self.tabs.len(),
            "active_index {} out of bounds for len {}",
            self.active_index,
            self.tabs.len()
        );
        let mut seen = std::collections::HashSet::new();
        for tab in &self.tabs {
            assert!(
                TabId::is_safe(tab.id.as_str()),
                "unsafe tab id {:?}",
                tab.id
            );
            assert!(
                seen.insert(tab.id.as_str().to_ascii_lowercase()),
                "duplicate tab id {:?}",
                tab.id
            );
            tab.doc.assert_invariants();
        }
    }
}

fn clamp_pos_to_doc(doc: &SlotDocument, pos: Position) -> Position {
    let blocks = doc.blocks();
    if blocks.is_empty() {
        return Position::new(0, 0);
    }
    let block = pos.block.min(blocks.len() - 1);
    let text = &blocks[block].text;
    let mut offset = pos.offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    Position::new(block, offset)
}

fn clamp_doc_selection(doc: &mut SlotDocument, prev: Selection) {
    let head = clamp_pos_to_doc(doc, prev.head);
    let anchor = clamp_pos_to_doc(doc, prev.anchor);
    if anchor == head {
        doc.set_cursor(head, false);
    } else {
        doc.set_cursor(anchor, false);
        doc.set_cursor(head, true);
    }
}
