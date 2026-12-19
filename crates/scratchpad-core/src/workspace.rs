use crate::editor::SlotDocument;
use crate::model::{Block, BlockKind};
use unicode_segmentation::UnicodeSegmentation;

pub const SLOT_COUNT: usize = 5;

fn normalize_title_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Derives a normalized tab title for a slot without mutating or caching document state.
/// Preference: first non-empty `Heading`, then first non-empty non-`HorizontalRule` block,
/// else `"Slot {slot_index + 1}"`.
pub fn derive_slot_title(blocks: &[Block], slot_index: usize) -> String {
    for block in blocks {
        if matches!(block.kind, BlockKind::Heading(_)) {
            let norm = normalize_title_whitespace(&block.text);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    for block in blocks {
        if block.kind != BlockKind::HorizontalRule {
            let norm = normalize_title_whitespace(&block.text);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    format!("Slot {}", slot_index + 1)
}

/// Grapheme-safe truncated tab label derived from [`derive_slot_title`].
pub fn derive_slot_title_truncated(
    blocks: &[Block],
    slot_index: usize,
    max_graphemes: usize,
) -> String {
    let full = derive_slot_title(blocks, slot_index);
    if max_graphemes == 0 {
        return String::new();
    }
    let count = full.graphemes(true).count();
    if count <= max_graphemes {
        return full;
    }
    let keep = max_graphemes.saturating_sub(1);
    let mut out: String = full.graphemes(true).take(keep).collect();
    out.push('…');
    out
}

/// OS-agnostic multi-slot scratchpad state (5 Tot-inspired bounded slots).
#[derive(Debug, Clone)]
pub struct WorkspaceState {
    slots: [SlotDocument; SLOT_COUNT],
    active_slot: usize,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceState {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| SlotDocument::new()),
            active_slot: 0,
        }
    }

    pub fn from_markdown_slots(contents: &[String], active_slot: usize) -> Self {
        let slots = std::array::from_fn(|idx| {
            contents
                .get(idx)
                .map_or_else(SlotDocument::new, |md| SlotDocument::from_markdown(md))
        });
        Self {
            slots,
            active_slot: active_slot.min(SLOT_COUNT - 1),
        }
    }

    pub fn active_slot_index(&self) -> usize {
        self.active_slot
    }

    pub fn active(&self) -> &SlotDocument {
        &self.slots[self.active_slot]
    }

    pub fn active_mut(&mut self) -> &mut SlotDocument {
        &mut self.slots[self.active_slot]
    }

    pub fn slot(&self, idx: usize) -> &SlotDocument {
        &self.slots[idx.min(SLOT_COUNT - 1)]
    }

    pub fn slot_mut(&mut self, idx: usize) -> &mut SlotDocument {
        &mut self.slots[idx.min(SLOT_COUNT - 1)]
    }

    pub fn switch_slot(&mut self, idx: usize) -> bool {
        let clamped = idx.min(SLOT_COUNT - 1);
        if clamped == self.active_slot {
            return false;
        }
        self.active_slot = clamped;
        true
    }

    pub fn next_slot(&mut self) {
        self.active_slot = (self.active_slot + 1) % SLOT_COUNT;
    }

    pub fn prev_slot(&mut self) {
        self.active_slot = (self.active_slot + SLOT_COUNT - 1) % SLOT_COUNT;
    }

    pub fn slot_occupied(&self, idx: usize) -> bool {
        !self.slot(idx).is_empty()
    }

    pub fn slot_tab_title(&self, idx: usize) -> String {
        let clamped = idx.min(SLOT_COUNT - 1);
        derive_slot_title(self.slots[clamped].blocks(), clamped)
    }

    pub fn slot_tab_label(&self, idx: usize, max_graphemes: usize) -> String {
        let clamped = idx.min(SLOT_COUNT - 1);
        derive_slot_title_truncated(self.slots[clamped].blocks(), clamped, max_graphemes)
    }

    pub fn export_all_markdown(&self) -> [String; SLOT_COUNT] {
        std::array::from_fn(|idx| self.slots[idx].to_markdown())
    }

    pub fn any_dirty(&self) -> bool {
        self.slots.iter().any(SlotDocument::is_dirty)
    }

    pub fn clear_all_dirty(&mut self) {
        for slot in &mut self.slots {
            slot.clear_dirty();
        }
    }
}
