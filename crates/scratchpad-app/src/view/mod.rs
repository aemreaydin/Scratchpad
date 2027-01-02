mod input;
mod keymap;
mod render;
mod tabs;

pub use keymap::*;

use crate::editor_element::EditorLayoutSnapshot;
use crate::settings_view::SettingsSection;
use crate::sync_service::{ConflictSummary, SyncRuntimeState, SyncServiceHandle};
use crate::syntax::HighlightCache;
use crate::theme::{ScratchpadSpacing, Theme};
use async_channel::Sender;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Pixels, Point, ScrollHandle,
    Subscription, Window,
};
use parking_lot::Mutex;
use scratchpad_core::{
    CancelReason, MatchSpan, PointerGestureMachine, Position, TabId, WorkspaceState,
};
use scratchpad_platform::{LogicalSize, WindowController};
use scratchpad_storage::sync::{ActiveDirtyNote, SyncEvent, SyncProviderKind, SyncStatus};
use scratchpad_storage::{
    AppMetadata, AppSettings, SavedWindowPos, StorageBackend, WindowCorner, resolve_portable_font,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverMode {
    None,
    Find,
    Link,
    RenameTab,
}

#[derive(Debug, Clone, Copy)]
pub enum PositionCommand {
    DragMove {
        grab_frac_x: f32,
        grab_offset_y_logical: f32,
    },
    DragEnd,
    ApplyCorner(WindowCorner),
}

#[derive(Default)]
pub struct SaveGenerations {
    tabs: HashMap<String, u64>,
    renames: HashMap<String, u64>,
    active_tab: u64,
    reorder: u64,
}

pub struct SharedAppState {
    pub storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    pub controller: Arc<dyn WindowController>,
    pub raw_hwnd: AtomicIsize,
    pub prev_foreground: AtomicIsize,
    pub active_tab_id: Mutex<String>,
    pub pinned: Mutex<bool>,
    pub window_size: Mutex<LogicalSize>,
    pub manual_window_pos: Mutex<Option<SavedWindowPos>>,
    pub settings: Mutex<AppSettings>,
    pub last_run_version: Mutex<Option<String>>,
    pub pending_update_notice: Mutex<Option<String>>,
    pub pending_update_handoff: Mutex<Option<scratchpad_storage::UpdateHandoffReceipt>>,
    pub meta_save_gen: AtomicU64,
    pub save_gens: Mutex<SaveGenerations>,
    pub settings_open: AtomicBool,
    pub is_dragging: AtomicBool,
    pub in_size_move: Mutex<Arc<AtomicBool>>,
    pub pending_pos_cmd: Mutex<Option<PositionCommand>>,
    pub pos_wake_tx: Sender<()>,
    pub open_settings_tx: Sender<Option<SettingsSection>>,
    pub idle_wake_tx: Sender<()>,
    pub last_dismiss_instant: Mutex<Option<Instant>>,
    pub suppress_blur_until: Mutex<Option<Instant>>,
    pub render_count: AtomicUsize,
    pub last_render_qpc: AtomicI64,
    pub sync_handle: Mutex<Option<SyncServiceHandle>>,
    pub sync_runtime_state: Arc<Mutex<SyncRuntimeState>>,
    pub active_dirty_note: Arc<Mutex<Option<ActiveDirtyNote>>>,
}

impl SharedAppState {
    pub fn snapshot_metadata(&self) -> AppMetadata {
        let size = *self.window_size.lock();
        AppMetadata {
            active_slot: None,
            active_tab_id: Some(self.active_tab_id.lock().clone()),
            pinned: *self.pinned.lock(),
            window_width: size.width,
            window_height: size.height,
            manual_window_pos: *self.manual_window_pos.lock(),
            last_run_version: self.last_run_version.lock().clone(),
            pending_update_handoff: self.pending_update_handoff.lock().clone(),
            pending_update_notice_version: self.pending_update_notice.lock().clone(),
            settings: self.settings.lock().clone().sanitized(),
        }
        .sanitized()
    }

    pub fn notify_sync_local_write(&self) {
        if let Some(handle) = self.sync_handle.lock().as_ref() {
            handle.notify_local_write();
        }
    }

    pub fn save_metadata_ordered(&self, meta: &AppMetadata, save_gen: u64) {
        let mut guard = self.storage.lock();
        if self.meta_save_gen.load(Ordering::Acquire) == save_gen
            && guard.save_metadata(meta).is_ok()
        {
            drop(guard);
            self.notify_sync_local_write();
        }
    }

    pub fn next_meta_save_gen(&self) -> u64 {
        self.meta_save_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn next_tab_save_gen(&self, tab_id: &str) -> u64 {
        let mut gens = self.save_gens.lock();
        let entry = gens.tabs.entry(tab_id.to_owned()).or_insert(0);
        *entry += 1;
        *entry
    }

    pub fn next_rename_save_gen(&self, tab_id: &str) -> u64 {
        let mut gens = self.save_gens.lock();
        let entry = gens.renames.entry(tab_id.to_owned()).or_insert(0);
        *entry += 1;
        *entry
    }

    pub fn next_active_tab_save_gen(&self) -> u64 {
        let mut gens = self.save_gens.lock();
        gens.active_tab += 1;
        gens.active_tab
    }

    pub fn next_reorder_save_gen(&self) -> u64 {
        let mut gens = self.save_gens.lock();
        gens.reorder += 1;
        gens.reorder
    }

    pub fn bump_all_save_gens(&self) {
        let mut gens = self.save_gens.lock();
        for v in gens.tabs.values_mut() {
            *v += 1;
        }
        for v in gens.renames.values_mut() {
            *v += 1;
        }
        gens.active_tab += 1;
        gens.reorder += 1;
    }

    pub fn commit_tab_ordered(&self, tab_id: &str, md: &str, save_gen: u64) -> Result<(), String> {
        let mut guard = self.storage.lock();
        let is_latest = self.save_gens.lock().tabs.get(tab_id).copied().unwrap_or(0) == save_gen;
        if !is_latest {
            return Ok(());
        }
        let res = guard
            .commit_tab(tab_id, md)
            .map(|_| ())
            .map_err(|e| e.to_string());
        drop(guard);
        if res.is_ok() {
            let still_latest =
                self.save_gens.lock().tabs.get(tab_id).copied().unwrap_or(0) == save_gen;
            if still_latest {
                let mut dirty = self.active_dirty_note.lock();
                if dirty.as_ref().is_some_and(|d| d.tab_id == tab_id) {
                    *dirty = None;
                }
            }
            self.notify_sync_local_write();
        }
        res
    }

    pub fn is_latest_rename_gen(&self, tab_id: &str, save_gen: u64) -> bool {
        self.save_gens
            .lock()
            .renames
            .get(tab_id)
            .copied()
            .unwrap_or(0)
            == save_gen
    }

    pub fn is_latest_active_tab_gen(&self, save_gen: u64) -> bool {
        self.save_gens.lock().active_tab == save_gen
    }

    pub fn is_latest_reorder_gen(&self, save_gen: u64) -> bool {
        self.save_gens.lock().reorder == save_gen
    }
}

pub struct ScratchpadView {
    pub focus_handle: FocusHandle,
    tab_strip_scroll: ScrollHandle,
    popover_input_state: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    pub workspace: WorkspaceState,
    pub shared: Arc<SharedAppState>,
    metadata: AppMetadata,
    theme: Theme,
    spacing: ScratchpadSpacing,
    high_contrast: bool,
    pub last_layout: EditorLayoutSnapshot,
    pub gesture: PointerGestureMachine,
    gesture_epoch: Instant,
    auto_scroll_active: bool,
    last_pointer_pt: Point<Pixels>,
    last_ctrl_held: bool,
    pub hovered_link_url: Option<String>,
    pub pending_scroll_to_caret: bool,
    pub scroll_y: f32,
    last_footnote_origin: Option<Position>,
    popover: PopoverMode,
    pub find_matches: Vec<MatchSpan>,
    pub active_find_index: usize,
    pub status_pill: Option<(String, Instant)>,
    status_gen: u64,
    pub hotkey_error: Option<String>,
    pub setup_banner_dismissed: bool,
    pub pinned: bool,
    pub sync_status: SyncStatus,
    pub sync_provider_kind: SyncProviderKind,
    pub unresolved_conflicts: Vec<ConflictSummary>,
    pub dismissed_conflict_tabs: HashSet<String>,
    pending_save_generation: u64,
    tab_manifest_dirty: bool,
    pub highlight_cache: Mutex<HighlightCache>,
}

impl ScratchpadView {
    pub fn new(
        shared: Arc<SharedAppState>,
        theme: Theme,
        high_contrast: bool,
        hotkey_error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tabs, active_id, sync_provider_kind, unresolved_conflicts) = {
            let store = shared.storage.lock();
            let loaded = store
                .load_tabs()
                .into_iter()
                .map(|(rec, md)| (TabId(rec.id), rec.title, md))
                .collect();
            let active = TabId(store.active_tab_id().to_owned());
            let (kind, conflicts) = if let Some(vault) = store.as_vault() {
                let kind = if vault.is_custom_vault() {
                    SyncProviderKind::FolderByo
                } else {
                    SyncProviderKind::LocalOnly
                };
                let conflicts = vault
                    .list_conflict_tabs()
                    .into_iter()
                    .map(
                        |(conflict_tab_id, original_tab_id, conflict_file)| ConflictSummary {
                            conflict_tab_id,
                            original_tab_id,
                            conflict_file,
                        },
                    )
                    .collect();
                (kind, conflicts)
            } else {
                (SyncProviderKind::LocalOnly, Vec::new())
            };
            (loaded, active, kind, conflicts)
        };
        let initial_sync_status = if unresolved_conflicts.is_empty() {
            shared.sync_runtime_state.lock().status.clone()
        } else {
            SyncStatus::ConflictCount(unresolved_conflicts.len())
        };
        let workspace = WorkspaceState::from_tabs(tabs, Some(&active_id));
        *shared.active_tab_id.lock() = workspace.active_tab_id().as_str().to_owned();
        let meta = shared.snapshot_metadata();
        let initial_status = hotkey_error
            .as_ref()
            .map(|msg| (msg.clone(), Instant::now()));

        let popover_input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type to search…"));
        let sub = cx.subscribe_in(
            &popover_input_state,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    if this.popover == PopoverMode::Find {
                        let query = state.read(cx).value().to_string();
                        this.recompute_find_matches(&query);
                        this.jump_to_active_find(window, cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_popover(window, cx);
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );

        let a11y = scratchpad_platform::current::query_accessibility_settings();
        theme.sync_component_theme(
            high_contrast || theme.id.is_high_contrast(),
            a11y.reduced_motion,
            cx,
        );

        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            tab_strip_scroll: ScrollHandle::new(),
            popover_input_state,
            _subscriptions: vec![sub],
            workspace,
            shared,
            pinned: meta.pinned,
            sync_status: initial_sync_status,
            sync_provider_kind,
            unresolved_conflicts,
            dismissed_conflict_tabs: HashSet::new(),
            metadata: meta,
            theme,
            spacing: ScratchpadSpacing::default(),
            high_contrast,
            last_layout: EditorLayoutSnapshot::default(),
            gesture: PointerGestureMachine::default(),
            gesture_epoch: Instant::now(),
            auto_scroll_active: false,
            last_pointer_pt: Point::default(),
            last_ctrl_held: false,
            hovered_link_url: None,
            pending_scroll_to_caret: false,
            scroll_y: 0.0,
            last_footnote_origin: None,
            popover: PopoverMode::None,
            find_matches: Vec::new(),
            active_find_index: 0,
            status_pill: initial_status,
            status_gen: 0,
            hotkey_error,
            setup_banner_dismissed: false,
            pending_save_generation: 0,
            tab_manifest_dirty: false,
            highlight_cache: Mutex::new(HighlightCache::default()),
        }
    }

    pub fn popover_mode(&self) -> PopoverMode {
        self.popover
    }

    pub fn status_text(&self) -> Option<&str> {
        self.status_pill.as_ref().map(|(s, _)| s.as_str())
    }

    /// Footer text precedence at all widths (including 332px):
    /// hovered URL > caret URL > status_pill > word/char count.
    pub fn effective_footer_text(&self) -> String {
        if let Some(ref url) = self.hovered_link_url {
            return url.clone();
        }
        if let Some(url) = self.workspace.active().link_at_caret() {
            return url.to_owned();
        }
        if let Some((ref status, _)) = self.status_pill {
            return status.clone();
        }
        let words = self.workspace.active().word_count();
        let chars = self.workspace.active().char_count();
        format!("{words}w · {chars}c")
    }

    pub fn popover_input_entity(&self) -> &Entity<InputState> {
        &self.popover_input_state
    }

    pub fn editor_focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn apply_settings(
        &mut self,
        settings: AppSettings,
        os_high_contrast: bool,
        cx: &mut Context<Self>,
    ) {
        let clean = settings.sanitized();
        self.high_contrast = os_high_contrast;
        self.theme = Theme::effective(&clean.theme_id, os_high_contrast);
        let a11y = scratchpad_platform::current::query_accessibility_settings();
        self.theme.sync_component_theme(
            os_high_contrast || self.theme.id.is_high_contrast(),
            a11y.reduced_motion,
            cx,
        );
        self.metadata.settings = clean;
        self.metadata.manual_window_pos = *self.shared.manual_window_pos.lock();
        let sz = *self.shared.window_size.lock();
        self.metadata.window_width = sz.width;
        self.metadata.window_height = sz.height;
        self.workspace.active_mut().clear_preferred_x();
        cx.notify();
    }

    pub fn sync_window_geometry(&mut self, size: LogicalSize, pos: Option<SavedWindowPos>) {
        self.metadata.window_width = size.width;
        self.metadata.window_height = size.height;
        self.metadata.manual_window_pos = pos;
        if pos.is_some() {
            self.metadata.settings.window_corner = WindowCorner::Free;
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.set_status_for(msg, Duration::from_millis(1300), cx);
    }

    pub fn set_status_for(
        &mut self,
        msg: impl Into<String>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.status_gen = self.status_gen.wrapping_add(1);
        let status_gen = self.status_gen;
        self.status_pill = Some((msg.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |view, cx| {
                if view.status_gen == status_gen && view.status_pill.is_some() {
                    view.status_pill = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Captures active tab ID, UTF-16 cursor/selection anchor, and scroll offset for update handoff.
    pub fn capture_editor_restore(&self) -> (String, usize, usize, f32) {
        let active_id = self.workspace.active_tab_id().as_str().to_owned();
        let (range, reversed) = self.workspace.active().global_utf16_selection();
        let (anchor, cursor) = if reversed {
            (range.end, range.start)
        } else {
            (range.start, range.end)
        };
        (active_id, cursor, anchor, self.scroll_y.max(0.0))
    }

    /// Restores editor selection and scroll after an in-app update relaunch (clamped safely).
    pub fn restore_editor_state(
        &mut self,
        tab_id: Option<&str>,
        cursor_utf16: Option<usize>,
        anchor_utf16: Option<usize>,
        scroll_y: Option<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut tab_matched = tab_id.is_none();
        if let Some(target_id) = tab_id
            && let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
                self.workspace
                    .tab(i)
                    .is_some_and(|t| t.id.as_str() == target_id)
            })
        {
            self.workspace.switch_tab(ix);
            *self.shared.active_tab_id.lock() = self.workspace.active_tab_id().as_str().to_owned();
            tab_matched = true;
        }
        if tab_matched && let (Some(cursor), Some(anchor)) = (cursor_utf16, anchor_utf16) {
            let (start, end, reversed) = if cursor < anchor {
                (cursor, anchor, true)
            } else {
                (anchor, cursor, false)
            };
            self.workspace
                .active_mut()
                .set_selection_from_global_utf16(start..end, reversed);
        }
        if let Some(y) = scroll_y
            && y.is_finite()
            && y >= 0.0
        {
            self.scroll_y = y.min(1_000_000.0);
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// Shows the one-shot post-update confirmation pill once when the popup becomes visible.
    pub fn show_pending_update_notice_if_any(&mut self, cx: &mut Context<Self>) {
        let ver = self.shared.pending_update_notice.lock().take();
        if let Some(version) = ver {
            self.set_status_for(
                format!("Updated to Scratchpad {version}"),
                Duration::from_secs(5),
                cx,
            );
            let meta = self.shared.snapshot_metadata();
            let save_gen = self.shared.next_meta_save_gen();
            let shared = self.shared.clone();
            cx.background_executor()
                .spawn(async move {
                    shared.save_metadata_ordered(&meta, save_gen);
                })
                .detach();
        }
    }

    pub fn flush_sync_all(&mut self) {
        let _ = self.flush_sync_all_checked();
    }

    pub fn flush_sync_all_checked(&mut self) -> Result<(), String> {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        self.shared.bump_all_save_gens();
        let _ = self.shared.next_meta_save_gen();
        let exported: Vec<(String, String)> = self
            .workspace
            .export_all_tabs()
            .into_iter()
            .map(|(id, md)| (id.0, md))
            .collect();
        let active_id = self.workspace.active_tab_id().as_str().to_owned();
        *self.shared.active_tab_id.lock() = active_id.clone();
        *self.shared.pinned.lock() = self.pinned;
        self.metadata = self.shared.snapshot_metadata();
        let meta = self.metadata.clone();
        let ordered: Vec<String> = self
            .workspace
            .ordered_ids()
            .into_iter()
            .map(|id| id.0)
            .collect();
        let titles: Vec<(String, Option<String>)> = (0..self.workspace.tab_count())
            .filter_map(|i| {
                self.workspace
                    .tab(i)
                    .map(|t| (t.id.0.clone(), t.custom_title.clone()))
            })
            .collect();
        let mut store = self.shared.storage.lock();
        if self.tab_manifest_dirty {
            store
                .reorder_tabs(&ordered, &active_id)
                .map_err(|e| e.to_string())?;
            for (id, title) in titles {
                store.rename_tab(&id, title).map_err(|e| e.to_string())?;
            }
            self.tab_manifest_dirty = false;
        }
        let flushed_ids = store
            .flush_all_urgent(&exported, &active_id, Some(&meta))
            .map_err(|e| e.to_string())?;
        drop(store);
        *self.shared.active_dirty_note.lock() = None;
        self.shared.notify_sync_local_write();
        for idx in 0..self.workspace.tab_count() {
            if let Some(tab) = self.workspace.tab_mut(idx)
                && flushed_ids.iter().any(|id| id == tab.id.as_str())
            {
                tab.doc.clear_dirty();
            }
        }
        Ok(())
    }

    fn persist_metadata_bg(&mut self, cx: &mut Context<Self>) {
        *self.shared.active_tab_id.lock() = self.workspace.active_tab_id().as_str().to_owned();
        *self.shared.pinned.lock() = self.pinned;
        self.metadata = self.shared.snapshot_metadata();
        let meta = self.metadata.clone();
        let save_gen = self.shared.next_meta_save_gen();
        let shared = self.shared.clone();
        cx.background_executor()
            .spawn(async move {
                shared.save_metadata_ordered(&meta, save_gen);
            })
            .detach();
    }

    fn schedule_debounced_save(&mut self, cx: &mut Context<Self>) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let save_gen = self.pending_save_generation;
        let tab_id = self.workspace.active_tab_id().as_str().to_owned();
        let tab_gen = self.shared.next_tab_save_gen(&tab_id);
        let snapshot = self.workspace.active().to_markdown();
        *self.shared.active_dirty_note.lock() = Some(ActiveDirtyNote {
            tab_id: tab_id.clone(),
            markdown: snapshot.clone(),
        });
        let shared = self.shared.clone();

        cx.spawn(async move |this, cx| {
            // Short 180 ms debounce keeps typing at 0 ms disk latency on the UI thread.
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let still_latest = this
                .read_with(cx, |view, _| view.pending_save_generation == save_gen)
                .unwrap_or(false);
            if !still_latest {
                return;
            }
            let res = cx
                .background_executor()
                .spawn(async move { shared.commit_tab_ordered(&tab_id, &snapshot, tab_gen) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |view, cx| {
                    view.set_status(format!("Couldn't save: {err}"), cx);
                });
            }
        })
        .detach();
    }

    fn on_mutated(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.cancel_pointer_gesture(CancelReason::DocMutated);
        if self.popover == PopoverMode::Find {
            let query = self.popover_input_state.read(cx).value().to_string();
            self.recompute_find_matches(&query);
        }
        self.pending_scroll_to_caret = true;
        self.schedule_debounced_save(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_selection_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pending_scroll_to_caret = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Applies an asynchronous `SyncEvent` on the GPUI foreground thread without stealing OS focus.
    pub fn apply_sync_event(&mut self, event: SyncEvent, os_hc: bool, cx: &mut Context<Self>) {
        self.apply_sync_event_inner(event, os_hc, None, cx);
    }

    /// Window-aware variant that also notifies OS IME and cancels active pointer gestures on reload.
    pub fn apply_sync_event_in_window(
        &mut self,
        event: SyncEvent,
        os_hc: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_sync_event_inner(event, os_hc, Some(window), cx);
    }

    fn apply_sync_event_inner(
        &mut self,
        event: SyncEvent,
        os_hc: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match event {
            SyncEvent::StatusChanged(status) => {
                self.sync_status = status;
                self.refresh_sync_metadata();
                cx.notify();
            }
            SyncEvent::TabReloaded {
                tab_id,
                markdown,
                title,
                ..
            } => {
                // Guard against TOCTOU overwrite if the user typed unsaved edits on this tab.
                let is_live_dirty = self
                    .shared
                    .active_dirty_note
                    .lock()
                    .as_ref()
                    .is_some_and(|d| d.tab_id == tab_id);
                if !is_live_dirty
                    && self
                        .workspace
                        .reload_tab_markdown(&TabId(tab_id), &markdown, title)
                {
                    self.cancel_pointer_gesture(CancelReason::DocMutated);
                    if self.popover == PopoverMode::Find {
                        let query = self.popover_input_state.read(cx).value().to_string();
                        self.recompute_find_matches(&query);
                    }
                    if let Some(win) = window {
                        win.notify_text_input_changed(&self.focus_handle);
                    }
                    *self.highlight_cache.lock() = HighlightCache::default();
                    cx.notify();
                }
            }
            SyncEvent::TabsReconciled {
                tabs,
                active_tab_id,
                vault_switched,
            } => {
                // On vault switches, drop any old-vault dirty state so stale edits from the
                // previous vault never overwrite the newly opened vault's tabs.
                let live_dirty = if vault_switched {
                    *self.shared.active_dirty_note.lock() = None;
                    self.dismissed_conflict_tabs.clear();
                    None
                } else {
                    self.shared.active_dirty_note.lock().clone()
                };
                let incoming = tabs
                    .into_iter()
                    .map(|(rec, md)| {
                        let body = match &live_dirty {
                            Some(d) if d.tab_id == rec.id => d.markdown.clone(),
                            _ => md,
                        };
                        (TabId(rec.id), rec.title, body)
                    })
                    .collect();
                let changed = self
                    .workspace
                    .reconcile_tabs(incoming, &TabId(active_tab_id));
                self.refresh_sync_metadata();
                if changed {
                    self.cancel_pointer_gesture(CancelReason::DocMutated);
                    if self.popover == PopoverMode::Find {
                        let query = self.popover_input_state.read(cx).value().to_string();
                        self.recompute_find_matches(&query);
                    }
                    if let Some(win) = window {
                        win.notify_text_input_changed(&self.focus_handle);
                    }
                    *self.shared.active_tab_id.lock() =
                        self.workspace.active_tab_id().as_str().to_owned();
                    *self.highlight_cache.lock() = HighlightCache::default();
                }
                cx.notify();
            }
            SyncEvent::TabRemovedExternally { tab_id } => {
                self.dismissed_conflict_tabs.remove(&tab_id);
                let removed = self.workspace.remove_tab_externally(&TabId(tab_id));
                self.refresh_sync_metadata();
                if removed {
                    self.cancel_pointer_gesture(CancelReason::DocMutated);
                    if let Some(win) = window {
                        win.notify_text_input_changed(&self.focus_handle);
                    }
                    *self.shared.active_tab_id.lock() =
                        self.workspace.active_tab_id().as_str().to_owned();
                    *self.highlight_cache.lock() = HighlightCache::default();
                }
                cx.notify();
            }
            SyncEvent::ConflictCreated {
                original_tab_id,
                conflict_tab_id,
                conflict_file,
            } => {
                if !self
                    .unresolved_conflicts
                    .iter()
                    .any(|c| c.conflict_tab_id == conflict_tab_id)
                {
                    self.unresolved_conflicts.push(ConflictSummary {
                        conflict_tab_id: conflict_tab_id.clone(),
                        original_tab_id: Some(original_tab_id),
                        conflict_file: conflict_file.clone(),
                    });
                }
                self.dismissed_conflict_tabs.remove(&conflict_tab_id);
                self.sync_status = SyncStatus::ConflictCount(self.unresolved_conflicts.len());
                self.set_status(format!("Conflict saved: {conflict_file}"), cx);
            }
            SyncEvent::SettingsReloaded(portable) => {
                let updated = {
                    let mut s = self.shared.settings.lock();
                    s.font_family = resolve_portable_font(&portable.font_family);
                    s.font_size = portable.font_size;
                    s.font_weight = portable.font_weight;
                    s.content_max_width = portable.content_max_width;
                    s.theme_id = portable.theme_id;
                    s.clone().sanitized()
                };
                self.apply_settings(updated, os_hc, cx);
            }
            SyncEvent::ThemesReloaded => {
                // Custom themes are reloaded on the background sync worker; re-apply active theme.
                let s = self.shared.settings.lock().clone();
                self.apply_settings(s, os_hc, cx);
            }
            SyncEvent::SyncWarning(msg) => {
                self.set_status(msg, cx);
            }
        }
    }

    pub fn refresh_sync_metadata(&mut self) {
        // Non-blocking try_lock keeps UI responsive while sync worker holds storage.lock().
        let rt = if let Some(guard) = self.shared.storage.try_lock() {
            let Some(vault) = guard.as_vault() else {
                return;
            };
            let mut rt = self.shared.sync_runtime_state.lock();
            rt.refresh_from_vault(vault);
            rt.clone()
        } else {
            let rt = self.shared.sync_runtime_state.lock().clone();
            if rt.vault_dir.as_os_str().is_empty() {
                return;
            }
            rt
        };
        self.sync_provider_kind = if rt.is_custom_vault {
            SyncProviderKind::FolderByo
        } else {
            SyncProviderKind::LocalOnly
        };
        self.unresolved_conflicts = rt.unresolved_conflicts;
        if self.unresolved_conflicts.is_empty()
            && matches!(self.sync_status, SyncStatus::ConflictCount(_))
        {
            self.sync_status = SyncStatus::Idle;
        } else if !self.unresolved_conflicts.is_empty()
            && matches!(
                self.sync_status,
                SyncStatus::Idle | SyncStatus::ConflictCount(_)
            )
        {
            self.sync_status = SyncStatus::ConflictCount(self.unresolved_conflicts.len());
        }
    }

    pub(super) fn clear_conflict_for_closed_tab(&mut self, closed_id: &str) {
        self.dismissed_conflict_tabs.remove(closed_id);
        let before = self.unresolved_conflicts.len();
        self.unresolved_conflicts
            .retain(|c| c.conflict_tab_id != closed_id);
        if self.unresolved_conflicts.len() != before {
            let next_status = if self.unresolved_conflicts.is_empty() {
                SyncStatus::Idle
            } else {
                SyncStatus::ConflictCount(self.unresolved_conflicts.len())
            };
            if matches!(self.sync_status, SyncStatus::ConflictCount(_)) {
                self.sync_status = next_status.clone();
            }
            let mut rt = self.shared.sync_runtime_state.lock();
            rt.unresolved_conflicts
                .retain(|c| c.conflict_tab_id != closed_id);
            if matches!(rt.status, SyncStatus::ConflictCount(_)) {
                rt.status = next_status;
            }
        }
    }

    pub fn active_conflict(&self) -> Option<ConflictSummary> {
        let active_id = self.workspace.active_tab_id().as_str();
        if self.dismissed_conflict_tabs.contains(active_id) {
            return None;
        }
        self.unresolved_conflicts
            .iter()
            .find(|c| c.conflict_tab_id == active_id)
            .cloned()
    }

    pub fn conflict_original_label(&self, conflict: &ConflictSummary) -> String {
        if let Some(ref orig_id) = conflict.original_tab_id
            && let Some(tab) = (0..self.workspace.tab_count())
                .filter_map(|i| self.workspace.tab(i))
                .find(|t| t.id.as_str() == orig_id)
            && let Some(ref custom) = tab.custom_title
        {
            return custom.clone();
        }
        let lower = conflict.conflict_file.to_ascii_lowercase();
        let stem = lower
            .find(".conflict-")
            .map(|pos| &conflict.conflict_file[..pos])
            .unwrap_or("")
            .trim();
        if stem.is_empty() {
            "original note".to_owned()
        } else {
            stem.to_owned()
        }
    }

    pub fn focus_tab_by_id(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Explicit jump to a conflict tab restores a previously dismissed conflict banner.
        self.dismissed_conflict_tabs.remove(tab_id);
        self.switch_to_tab_by_id(&TabId(tab_id.to_owned()), window, cx);
    }

    pub fn open_conflict_original(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(conflict) = self.active_conflict()
            && let Some(orig_id) = conflict.original_tab_id
        {
            self.switch_to_tab_by_id(&TabId(orig_id), window, cx);
        }
    }

    pub fn dismiss_active_conflict_banner(&mut self, cx: &mut Context<Self>) {
        let active_id = self.workspace.active_tab_id().as_str().to_owned();
        self.dismissed_conflict_tabs.insert(active_id);
        cx.notify();
    }

    pub fn delete_active_conflict_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflict) = self.active_conflict() else {
            return;
        };
        let conflict_tab_id = conflict.conflict_tab_id.clone();
        let original_tab_id = conflict.original_tab_id.clone();
        let shared = self.shared.clone();
        let window_handle = window.window_handle();

        // Cancel any pending debounced save for the conflict tab before deleting on background thread.
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let _ = self.shared.next_tab_save_gen(&conflict_tab_id);
        {
            let mut dirty = self.shared.active_dirty_note.lock();
            if dirty.as_ref().is_some_and(|d| d.tab_id == conflict_tab_id) {
                *dirty = None;
            }
        }

        cx.spawn(async move |this, cx| {
            let cid = conflict_tab_id.clone();
            let shared_bg = shared.clone();
            let bg_res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = shared_bg.storage.lock();
                    let del_res = if let Some(vault) = guard.as_vault_mut() {
                        vault
                            .delete_tab_with_backup(&cid)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    } else {
                        guard
                            .close_tab(&cid, true)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    };
                    del_res?;
                    let tabs = guard.load_tabs();
                    let active_id = guard.active_tab_id().to_owned();
                    let remaining_conflicts = if let Some(vault) = guard.as_vault() {
                        let mut rt = shared_bg.sync_runtime_state.lock();
                        rt.refresh_from_vault(vault);
                        rt.unresolved_conflicts.len()
                    } else {
                        0
                    };
                    drop(guard);

                    let next_status = if remaining_conflicts == 0 {
                        SyncStatus::Idle
                    } else {
                        SyncStatus::ConflictCount(remaining_conflicts)
                    };
                    {
                        let mut rt = shared_bg.sync_runtime_state.lock();
                        if matches!(rt.status, SyncStatus::ConflictCount(_)) {
                            rt.status = next_status;
                        }
                    }
                    shared_bg.notify_sync_local_write();
                    if let Some(h) = shared_bg.sync_handle.lock().as_ref() {
                        h.reconcile_now();
                    }
                    Ok::<_, String>((tabs, active_id))
                })
                .await;

            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |view, cx| match bg_res {
                    Ok((tabs, fallback_active)) => {
                        view.dismissed_conflict_tabs.remove(&conflict_tab_id);
                        let live_dirty = view.shared.active_dirty_note.lock().clone();
                        let preferred = original_tab_id.unwrap_or(fallback_active);
                        let incoming = tabs
                            .into_iter()
                            .map(|(rec, md)| {
                                let body = match &live_dirty {
                                    Some(d) if d.tab_id == rec.id => d.markdown.clone(),
                                    _ => md,
                                };
                                (TabId(rec.id), rec.title, body)
                            })
                            .collect();
                        view.workspace.reconcile_tabs(incoming, &TabId(preferred));
                        view.refresh_sync_metadata();
                        *view.shared.active_tab_id.lock() =
                            view.workspace.active_tab_id().as_str().to_owned();
                        *view.highlight_cache.lock() = HighlightCache::default();
                        window.notify_text_input_changed(&view.focus_handle);
                        view.set_status("Conflict copy deleted (backup saved)", cx);
                    }
                    Err(err) => {
                        view.set_status(format!("Couldn't delete conflict copy: {err}"), cx);
                    }
                });
            });
        })
        .detach();
    }

    /// Returns `(label, aria_label, is_warning)` for the micro-footer sync badge,
    /// or `None` when running in single-machine `LocalOnly` mode with no conflicts.
    pub fn footer_sync_badge(&self) -> Option<(String, String, bool)> {
        if self.sync_provider_kind == SyncProviderKind::LocalOnly
            && !matches!(self.sync_status, SyncStatus::ConflictCount(_))
        {
            return None;
        }
        match &self.sync_status {
            SyncStatus::Idle => Some((
                "Synced".to_owned(),
                "Synced — click to open Sync settings".to_owned(),
                false,
            )),
            SyncStatus::Syncing => Some(("Syncing…".to_owned(), "Syncing notes".to_owned(), false)),
            SyncStatus::ConflictCount(n) => {
                let count = (*n).max(self.unresolved_conflicts.len()).max(1);
                let label = if count == 1 {
                    "1 conflict".to_owned()
                } else {
                    format!("{count} conflicts")
                };
                Some((label.clone(), format!("{label} — click to review"), true))
            }
            SyncStatus::FolderUnavailable { .. }
            | SyncStatus::SubscriptionInactive
            | SyncStatus::Error(_) => Some((
                "Sync paused".to_owned(),
                "Sync paused — click to open Sync settings".to_owned(),
                true,
            )),
        }
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        *self.shared.pinned.lock() = self.pinned;
        let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            self.shared.controller.set_always_on_top(hwnd, self.pinned);
        }
        self.persist_metadata_bg(cx);
        self.set_status(
            if self.pinned {
                "Pinned on top"
            } else {
                "Unpinned"
            },
            cx,
        );
    }

    fn dismiss_self(&mut self, cx: &mut Context<Self>) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let tab_id = self.workspace.active_tab_id().as_str().to_owned();
        let tab_gen = self.shared.next_tab_save_gen(&tab_id);
        let md = self.workspace.active().to_markdown();
        let shared = self.shared.clone();
        let shared_bg = shared.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = shared_bg.commit_tab_ordered(&tab_id, &md, tab_gen);
            })
            .detach();

        let hwnd = shared.raw_hwnd.load(Ordering::Acquire);
        let prev = shared.prev_foreground.swap(0, Ordering::AcqRel);
        if hwnd != 0 {
            shared
                .controller
                .hide_and_restore_focus(hwnd, (prev != 0).then_some(prev));
            shared.controller.trim_working_set();
            *shared.last_dismiss_instant.lock() = Some(Instant::now());
            let _ = shared.idle_wake_tx.try_send(());
        }
    }
}

impl Focusable for ScratchpadView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
