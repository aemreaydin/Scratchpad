use crate::editor_element::{EditorLayoutSnapshot, EditorTypography, WysiwygEditorElement};
use crate::settings_view::SettingsSection;
use crate::sync_coordinator::SyncCoordinator;
use crate::syntax::HighlightCache;
use crate::theme::{Theme, as_hsla};
use async_channel::Sender;
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, ScrollHandle, SharedString, UTF16Selection, Window, accesskit, actions, div,
    prelude::*, px,
};
use parking_lot::Mutex;
use scratchpad_core::{BlockKind, InlineMarks, LineAffinity, MatchSpan, TabId, WorkspaceState};
use scratchpad_platform::{
    APP_BAR_GAP_LOGICAL, DRAG_BAR_HEIGHT_LOGICAL, DRAG_GRIP_MARGIN_LEFT_LOGICAL,
    DRAG_GRIP_WIDTH_LOGICAL, EDITOR_PAD_BOTTOM_LOGICAL, EDITOR_PAD_TOP_LOGICAL, LogicalSize,
    MICRO_FOOTER_HEIGHT_LOGICAL, NEW_TAB_BUTTON_WIDTH_LOGICAL, SETTINGS_BUTTON_WIDTH_LOGICAL,
    WindowController,
};
use scratchpad_storage::{AppMetadata, AppSettings, SavedWindowPos, StorageBackend, WindowCorner};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

actions!(
    scratchpad,
    [
        Backspace,
        Delete,
        BackspaceWord,
        DeleteWord,
        Enter,
        SoftBreak,
        MoveLeft,
        MoveRight,
        MoveWordLeft,
        MoveWordRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectUp,
        SelectDown,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd,
        DocStart,
        DocEnd,
        SelectAll,
        ToggleBold,
        ToggleItalic,
        ToggleStrike,
        ToggleCode,
        ToggleCodeBlock,
        ClearFormatting,
        Heading1,
        Heading2,
        Heading3,
        Paragraph,
        BulletList,
        NumberedList,
        Checklist,
        ToggleChecklistOrOpenLink,
        Blockquote,
        Indent,
        Outdent,
        MoveLineUp,
        MoveLineDown,
        DeleteLine,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        PasteRaw,
        CopyAllMarkdown,
        CopyAllPlain,
        ClearTab,
        OpenFind,
        OpenLinkPill,
        OpenSettings,
        EscapeAction,
        DismissWindow,
        TogglePin,
        NewTab,
        CloseTab,
        RenameTab,
        MoveTabLeft,
        MoveTabRight,
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        Tab5,
        Tab6,
        Tab7,
        Tab8,
        Tab9,
        NextTab,
        PrevTab,
        QuitApp,
    ]
);

pub fn bind_scratchpad_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("Scratchpad")),
        KeyBinding::new("delete", Delete, Some("Scratchpad")),
        KeyBinding::new("alt-backspace", BackspaceWord, Some("Scratchpad")),
        KeyBinding::new("alt-delete", DeleteWord, Some("Scratchpad")),
        KeyBinding::new("enter", Enter, Some("Scratchpad")),
        KeyBinding::new("shift-enter", SoftBreak, Some("Scratchpad")),
        KeyBinding::new("left", MoveLeft, Some("Scratchpad")),
        KeyBinding::new("right", MoveRight, Some("Scratchpad")),
        KeyBinding::new("alt-left", MoveWordLeft, Some("Scratchpad")),
        KeyBinding::new("alt-right", MoveWordRight, Some("Scratchpad")),
        KeyBinding::new("up", MoveUp, Some("Scratchpad")),
        KeyBinding::new("down", MoveDown, Some("Scratchpad")),
        KeyBinding::new("shift-left", SelectLeft, Some("Scratchpad")),
        KeyBinding::new("shift-right", SelectRight, Some("Scratchpad")),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some("Scratchpad")),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some("Scratchpad")),
        KeyBinding::new("shift-up", SelectUp, Some("Scratchpad")),
        KeyBinding::new("shift-down", SelectDown, Some("Scratchpad")),
        KeyBinding::new("home", LineStart, Some("Scratchpad")),
        KeyBinding::new("end", LineEnd, Some("Scratchpad")),
        KeyBinding::new("cmd-left", LineStart, Some("Scratchpad")),
        KeyBinding::new("cmd-right", LineEnd, Some("Scratchpad")),
        KeyBinding::new("ctrl-a", LineStart, Some("Scratchpad")),
        KeyBinding::new("ctrl-e", LineEnd, Some("Scratchpad")),
        KeyBinding::new("shift-home", SelectLineStart, Some("Scratchpad")),
        KeyBinding::new("shift-end", SelectLineEnd, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-left", SelectLineStart, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-right", SelectLineEnd, Some("Scratchpad")),
        KeyBinding::new("cmd-up", DocStart, Some("Scratchpad")),
        KeyBinding::new("cmd-down", DocEnd, Some("Scratchpad")),
        KeyBinding::new("cmd-home", DocStart, Some("Scratchpad")),
        KeyBinding::new("cmd-end", DocEnd, Some("Scratchpad")),
        KeyBinding::new("cmd-a", SelectAll, Some("Scratchpad")),
        KeyBinding::new("cmd-b", ToggleBold, Some("Scratchpad")),
        KeyBinding::new("cmd-i", ToggleItalic, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-s", ToggleStrike, Some("Scratchpad")),
        KeyBinding::new("cmd-e", ToggleCode, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-e", ToggleCodeBlock, Some("Scratchpad")),
        KeyBinding::new("cmd-`", ToggleCode, Some("Scratchpad")),
        KeyBinding::new("cmd-\\", ClearFormatting, Some("Scratchpad")),
        KeyBinding::new("cmd-alt-1", Heading1, Some("Scratchpad")),
        KeyBinding::new("cmd-alt-2", Heading2, Some("Scratchpad")),
        KeyBinding::new("cmd-alt-3", Heading3, Some("Scratchpad")),
        KeyBinding::new("cmd-alt-0", Paragraph, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-8", BulletList, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-7", NumberedList, Some("Scratchpad")),
        KeyBinding::new("cmd-l", Checklist, Some("Scratchpad")),
        KeyBinding::new("cmd-enter", ToggleChecklistOrOpenLink, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-.", Blockquote, Some("Scratchpad")),
        KeyBinding::new("tab", Indent, Some("Scratchpad")),
        KeyBinding::new("shift-tab", Outdent, Some("Scratchpad")),
        KeyBinding::new("alt-up", MoveLineUp, Some("Scratchpad")),
        KeyBinding::new("alt-down", MoveLineDown, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-k", DeleteLine, Some("Scratchpad")),
        KeyBinding::new("cmd-z", Undo, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Scratchpad")),
        KeyBinding::new("cmd-c", Copy, Some("Scratchpad")),
        KeyBinding::new("cmd-x", Cut, Some("Scratchpad")),
        KeyBinding::new("cmd-v", Paste, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-v", PasteRaw, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-c", CopyAllMarkdown, Some("Scratchpad")),
        KeyBinding::new("cmd-alt-c", CopyAllPlain, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-backspace", ClearTab, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-delete", ClearTab, Some("Scratchpad")),
        KeyBinding::new("cmd-f", OpenFind, Some("Scratchpad")),
        KeyBinding::new("cmd-k", OpenLinkPill, Some("Scratchpad")),
        KeyBinding::new("cmd-,", OpenSettings, Some("Scratchpad")),
        KeyBinding::new("escape", EscapeAction, Some("Scratchpad")),
        KeyBinding::new("cmd-w", DismissWindow, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-p", TogglePin, Some("Scratchpad")),
        KeyBinding::new("cmd-t", NewTab, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-w", CloseTab, Some("Scratchpad")),
        KeyBinding::new("f2", RenameTab, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-pageup", MoveTabLeft, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-pagedown", MoveTabRight, Some("Scratchpad")),
        KeyBinding::new("cmd-1", Tab1, Some("Scratchpad")),
        KeyBinding::new("cmd-2", Tab2, Some("Scratchpad")),
        KeyBinding::new("cmd-3", Tab3, Some("Scratchpad")),
        KeyBinding::new("cmd-4", Tab4, Some("Scratchpad")),
        KeyBinding::new("cmd-5", Tab5, Some("Scratchpad")),
        KeyBinding::new("cmd-6", Tab6, Some("Scratchpad")),
        KeyBinding::new("cmd-7", Tab7, Some("Scratchpad")),
        KeyBinding::new("cmd-8", Tab8, Some("Scratchpad")),
        KeyBinding::new("cmd-9", Tab9, Some("Scratchpad")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-]", NextTab, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-[", PrevTab, Some("Scratchpad")),
        KeyBinding::new("cmd-q", QuitApp, Some("Scratchpad")),
    ]);

    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("Scratchpad")),
        KeyBinding::new("delete", Delete, Some("Scratchpad")),
        KeyBinding::new("ctrl-backspace", BackspaceWord, Some("Scratchpad")),
        KeyBinding::new("ctrl-delete", DeleteWord, Some("Scratchpad")),
        KeyBinding::new("enter", Enter, Some("Scratchpad")),
        KeyBinding::new("shift-enter", SoftBreak, Some("Scratchpad")),
        KeyBinding::new("left", MoveLeft, Some("Scratchpad")),
        KeyBinding::new("right", MoveRight, Some("Scratchpad")),
        KeyBinding::new("ctrl-left", MoveWordLeft, Some("Scratchpad")),
        KeyBinding::new("ctrl-right", MoveWordRight, Some("Scratchpad")),
        KeyBinding::new("up", MoveUp, Some("Scratchpad")),
        KeyBinding::new("down", MoveDown, Some("Scratchpad")),
        KeyBinding::new("shift-left", SelectLeft, Some("Scratchpad")),
        KeyBinding::new("shift-right", SelectRight, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("Scratchpad")),
        KeyBinding::new("shift-up", SelectUp, Some("Scratchpad")),
        KeyBinding::new("shift-down", SelectDown, Some("Scratchpad")),
        KeyBinding::new("home", LineStart, Some("Scratchpad")),
        KeyBinding::new("end", LineEnd, Some("Scratchpad")),
        KeyBinding::new("shift-home", SelectLineStart, Some("Scratchpad")),
        KeyBinding::new("shift-end", SelectLineEnd, Some("Scratchpad")),
        KeyBinding::new("ctrl-home", DocStart, Some("Scratchpad")),
        KeyBinding::new("ctrl-end", DocEnd, Some("Scratchpad")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Scratchpad")),
        KeyBinding::new("ctrl-b", ToggleBold, Some("Scratchpad")),
        KeyBinding::new("ctrl-i", ToggleItalic, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-s", ToggleStrike, Some("Scratchpad")),
        KeyBinding::new("ctrl-e", ToggleCode, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-e", ToggleCodeBlock, Some("Scratchpad")),
        KeyBinding::new("ctrl-`", ToggleCode, Some("Scratchpad")),
        KeyBinding::new("ctrl-\\", ClearFormatting, Some("Scratchpad")),
        KeyBinding::new("ctrl-alt-1", Heading1, Some("Scratchpad")),
        KeyBinding::new("ctrl-alt-2", Heading2, Some("Scratchpad")),
        KeyBinding::new("ctrl-alt-3", Heading3, Some("Scratchpad")),
        KeyBinding::new("ctrl-alt-0", Paragraph, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-8", BulletList, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-7", NumberedList, Some("Scratchpad")),
        KeyBinding::new("ctrl-l", Checklist, Some("Scratchpad")),
        KeyBinding::new("ctrl-enter", ToggleChecklistOrOpenLink, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-.", Blockquote, Some("Scratchpad")),
        KeyBinding::new("tab", Indent, Some("Scratchpad")),
        KeyBinding::new("shift-tab", Outdent, Some("Scratchpad")),
        KeyBinding::new("alt-up", MoveLineUp, Some("Scratchpad")),
        KeyBinding::new("alt-down", MoveLineDown, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-k", DeleteLine, Some("Scratchpad")),
        KeyBinding::new("ctrl-z", Undo, Some("Scratchpad")),
        KeyBinding::new("ctrl-y", Redo, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("Scratchpad")),
        KeyBinding::new("ctrl-c", Copy, Some("Scratchpad")),
        KeyBinding::new("ctrl-x", Cut, Some("Scratchpad")),
        KeyBinding::new("ctrl-v", Paste, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-v", PasteRaw, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-c", CopyAllMarkdown, Some("Scratchpad")),
        KeyBinding::new("ctrl-alt-c", CopyAllPlain, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-delete", ClearTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-f", OpenFind, Some("Scratchpad")),
        KeyBinding::new("ctrl-k", OpenLinkPill, Some("Scratchpad")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Scratchpad")),
        KeyBinding::new("escape", EscapeAction, Some("Scratchpad")),
        KeyBinding::new("ctrl-w", DismissWindow, Some("Scratchpad")),
        KeyBinding::new("alt-f4", DismissWindow, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-p", TogglePin, Some("Scratchpad")),
        KeyBinding::new("ctrl-t", NewTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-w", CloseTab, Some("Scratchpad")),
        KeyBinding::new("f2", RenameTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-pageup", MoveTabLeft, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-pagedown", MoveTabRight, Some("Scratchpad")),
        KeyBinding::new("ctrl-1", Tab1, Some("Scratchpad")),
        KeyBinding::new("ctrl-2", Tab2, Some("Scratchpad")),
        KeyBinding::new("ctrl-3", Tab3, Some("Scratchpad")),
        KeyBinding::new("ctrl-4", Tab4, Some("Scratchpad")),
        KeyBinding::new("ctrl-5", Tab5, Some("Scratchpad")),
        KeyBinding::new("ctrl-6", Tab6, Some("Scratchpad")),
        KeyBinding::new("ctrl-7", Tab7, Some("Scratchpad")),
        KeyBinding::new("ctrl-8", Tab8, Some("Scratchpad")),
        KeyBinding::new("ctrl-9", Tab9, Some("Scratchpad")),
        KeyBinding::new("alt-1", Tab1, Some("Scratchpad")),
        KeyBinding::new("alt-2", Tab2, Some("Scratchpad")),
        KeyBinding::new("alt-3", Tab3, Some("Scratchpad")),
        KeyBinding::new("alt-4", Tab4, Some("Scratchpad")),
        KeyBinding::new("alt-5", Tab5, Some("Scratchpad")),
        KeyBinding::new("alt-6", Tab6, Some("Scratchpad")),
        KeyBinding::new("alt-7", Tab7, Some("Scratchpad")),
        KeyBinding::new("alt-8", Tab8, Some("Scratchpad")),
        KeyBinding::new("alt-9", Tab9, Some("Scratchpad")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-q", QuitApp, Some("Scratchpad")),
    ]);
}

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

pub struct SharedAppState {
    pub storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    pub sync_coordinator: Option<Arc<SyncCoordinator>>,
    pub controller: Arc<dyn WindowController>,
    pub raw_hwnd: AtomicIsize,
    pub prev_foreground: AtomicIsize,
    pub active_tab_id: Mutex<String>,
    pub pinned: Mutex<bool>,
    pub window_size: Mutex<LogicalSize>,
    pub manual_window_pos: Mutex<Option<SavedWindowPos>>,
    pub settings: Mutex<AppSettings>,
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
            settings: self.settings.lock().clone().sanitized(),
        }
        .sanitized()
    }
}

pub struct ScratchpadView {
    pub focus_handle: FocusHandle,
    pub tab_strip_scroll: ScrollHandle,
    pub workspace: WorkspaceState,
    pub shared: Arc<SharedAppState>,
    pub metadata: AppMetadata,
    pub theme: Theme,
    pub high_contrast: bool,
    pub last_layout: EditorLayoutSnapshot,
    pub is_selecting: bool,
    pub drag_grab: Option<(f32, f32)>,
    pub pending_scroll_to_caret: bool,
    pub scroll_y: f32,
    pub popover: PopoverMode,
    pub popover_input: String,
    pub find_matches: Vec<MatchSpan>,
    pub active_find_index: usize,
    pub status_pill: Option<(String, Instant)>,
    pub hotkey_error: Option<String>,
    pub setup_banner_dismissed: bool,
    pub pinned: bool,
    pub pending_save_generation: u64,
    pub highlight_cache: Mutex<HighlightCache>,
}

impl ScratchpadView {
    pub fn new(
        shared: Arc<SharedAppState>,
        theme: Theme,
        high_contrast: bool,
        hotkey_error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tabs, active_id) = {
            let store = shared.storage.lock();
            let loaded = store
                .load_tabs()
                .into_iter()
                .map(|(rec, md)| (TabId(rec.id), rec.title, md))
                .collect();
            let active = TabId(store.active_tab_id().to_owned());
            (loaded, active)
        };
        let workspace = WorkspaceState::from_tabs(tabs, Some(&active_id));
        *shared.active_tab_id.lock() = workspace.active_tab_id().as_str().to_owned();
        let meta = shared.snapshot_metadata();

        let initial_status = hotkey_error
            .as_ref()
            .map(|msg| (msg.clone(), Instant::now()));

        Self {
            focus_handle: cx.focus_handle(),
            tab_strip_scroll: ScrollHandle::new(),
            workspace,
            shared,
            pinned: meta.pinned,
            metadata: meta,
            theme,
            high_contrast,
            last_layout: EditorLayoutSnapshot::default(),
            is_selecting: false,
            drag_grab: None,
            pending_scroll_to_caret: false,
            scroll_y: 0.0,
            popover: PopoverMode::None,
            popover_input: String::new(),
            find_matches: Vec::new(),
            active_find_index: 0,
            status_pill: initial_status,
            hotkey_error,
            setup_banner_dismissed: false,
            pending_save_generation: 0,
            highlight_cache: Mutex::new(HighlightCache::default()),
        }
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

    pub fn has_open_popover(&self) -> bool {
        self.popover != PopoverMode::None
    }

    pub fn set_status(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status_pill = Some((msg.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1300))
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some((_, ts)) = view.status_pill
                    && ts.elapsed() >= Duration::from_millis(1200)
                {
                    view.status_pill = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn flush_sync_all(&mut self) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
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
        let mut store = self.shared.storage.lock();
        if let Ok(flushed_ids) = store.flush_all_urgent(&exported, &active_id, Some(&meta)) {
            for idx in 0..self.workspace.tab_count() {
                if let Some(tab) = self.workspace.tab_mut(idx)
                    && flushed_ids.iter().any(|id| id == tab.id.as_str())
                {
                    tab.doc.clear_dirty();
                }
            }
        }
        drop(store);
        if let Some(ref sync) = self.shared.sync_coordinator {
            sync.notify_local_change();
        }
    }

    /// Reconciles inbound synced tabs into the live editor without interrupting active IME composition.
    pub fn apply_remote_tabs(
        &mut self,
        tabs: Vec<(String, Option<String>, String)>,
        cx: &mut Context<Self>,
    ) {
        if tabs.is_empty() {
            return;
        }
        let active_id = self.workspace.active_tab_id().clone();
        let active_has_ime = self.workspace.active().marked_range().is_some();
        let active_prev_md = self.workspace.active().to_markdown();
        let active_prev_sel = self.workspace.active().selection();

        let incoming: Vec<(TabId, Option<String>, String)> = tabs
            .into_iter()
            .map(|(id, title, body)| {
                if active_has_ime && id == active_id.as_str() {
                    (TabId(id), title, active_prev_md.clone())
                } else {
                    (TabId(id), title, body)
                }
            })
            .collect();

        let mut next_ws = WorkspaceState::from_tabs(incoming, Some(&active_id));
        if next_ws.active_tab_id() == &active_id && next_ws.active().to_markdown() == active_prev_md
        {
            next_ws
                .active_mut()
                .set_cursor(active_prev_sel.anchor, false);
            if active_prev_sel.head != active_prev_sel.anchor {
                next_ws.active_mut().set_cursor(active_prev_sel.head, true);
            }
        }
        self.workspace = next_ws;
        *self.shared.active_tab_id.lock() = self.workspace.active_tab_id().as_str().to_owned();
        if self.popover == PopoverMode::Find {
            self.recompute_find_matches();
        }
        self.set_status("Synced updates", cx);
        cx.notify();
    }

    fn keep_conflict_tab_as_normal(&mut self, window: &Window, cx: &mut Context<Self>) {
        let idx = self.workspace.active_tab_index();
        let raw_title = self
            .workspace
            .custom_title(idx)
            .map(|t| t.trim_end_matches(" (Conflict)").trim().to_owned())
            .filter(|t| !t.is_empty());
        let body = self.workspace.active().to_markdown();
        let closing_id = self.workspace.active_tab_id().as_str().to_owned();

        let created = {
            let mut store = self.shared.storage.lock();
            store.create_tab(raw_title, &body, true)
        };
        if let Ok(new_rec) = created {
            let _ = self
                .workspace
                .create_tab(TabId(new_rec.id), new_rec.title, &body, true);
            let close_idx = self.workspace.index_of_id(&TabId(closing_id));
            if let Some(ci) = close_idx {
                self.close_tab_at(ci, window, cx);
            } else {
                self.set_status("Saved conflict copy as a normal tab", cx);
                cx.notify();
            }
        }
    }

    fn persist_metadata_bg(&mut self, cx: &mut Context<Self>) {
        *self.shared.active_tab_id.lock() = self.workspace.active_tab_id().as_str().to_owned();
        *self.shared.pinned.lock() = self.pinned;
        self.metadata = self.shared.snapshot_metadata();
        let meta = self.metadata.clone();
        let storage = self.shared.storage.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.save_metadata(&meta);
            })
            .detach();
    }

    fn schedule_debounced_save(&mut self, cx: &mut Context<Self>) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let save_gen = self.pending_save_generation;
        let tab_id = self.workspace.active_tab_id().as_str().to_owned();
        let snapshot = self.workspace.active().to_markdown();
        let storage = self.shared.storage.clone();

        cx.spawn(async move |this, cx| {
            // Short 180 ms debounce keeps typing at 0 ms disk latency on the UI thread while persisting rapidly.
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let still_latest = this
                .read_with(cx, |view, _| view.pending_save_generation == save_gen)
                .unwrap_or(false);
            if !still_latest {
                return;
            }
            let storage_bg = storage.clone();
            let sync_bg = this
                .read_with(cx, |view, _| view.shared.sync_coordinator.clone())
                .ok()
                .flatten();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = storage_bg.lock();
                    guard.commit_tab(&tab_id, &snapshot)
                })
                .await;
            if res.is_ok()
                && let Some(sync) = sync_bg
            {
                sync.notify_local_change();
            }
            if let Err(err) = res {
                let _ = this.update(cx, |view, cx| {
                    view.set_status(format!("Couldn't save: {err}"), cx);
                });
            }
        })
        .detach();
    }

    fn on_mutated(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.popover == PopoverMode::Find {
            self.recompute_find_matches();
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

    fn recompute_find_matches(&mut self) {
        self.find_matches = self.workspace.active().find_matches(&self.popover_input);
        if self.active_find_index >= self.find_matches.len() {
            self.active_find_index = 0;
        }
    }

    fn jump_to_active_find(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(m) = self.find_matches.get(self.active_find_index).cloned() {
            let doc = self.workspace.active_mut();
            doc.set_cursor(
                scratchpad_core::Position::new(m.block, m.range.start),
                false,
            );
            doc.set_cursor(scratchpad_core::Position::new(m.block, m.range.end), true);
            self.on_selection_changed(window, cx);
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
        let tab_id = self.workspace.active_tab_id().as_str().to_owned();
        let md = self.workspace.active().to_markdown();
        let storage = self.shared.storage.clone();
        let shared = self.shared.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.commit_tab(&tab_id, &md);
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

    fn switch_to_tab(&mut self, idx: usize, window: &Window, cx: &mut Context<Self>) {
        if idx >= self.workspace.tab_count() {
            return;
        }
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let old_id = self.workspace.active_tab_id().as_str().to_owned();
        let old_md = self.workspace.active().to_markdown();
        if self.workspace.switch_tab(idx) {
            self.scroll_y = 0.0;
            self.popover = PopoverMode::None;
            self.popover_input.clear();
            self.find_matches.clear();
            let new_id = self.workspace.active_tab_id().as_str().to_owned();
            let storage = self.shared.storage.clone();
            *self.shared.active_tab_id.lock() = new_id.clone();
            self.metadata = self.shared.snapshot_metadata();
            let meta = self.metadata.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = storage.lock();
                    let _ = guard.commit_tab(&old_id, &old_md);
                    let _ = guard.set_active_tab(&new_id);
                    let _ = guard.save_metadata(&meta);
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(idx);
            self.set_status(self.workspace.tab_title(idx), cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn create_new_tab(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let old_id = self.workspace.active_tab_id().as_str().to_owned();
        let old_md = self.workspace.active().to_markdown();
        let rec = {
            let mut store = self.shared.storage.lock();
            let _ = store.commit_tab(&old_id, &old_md);
            store.create_tab(None, "", true)
        };
        match rec {
            Ok(new_rec) => {
                if let Some(new_idx) =
                    self.workspace
                        .create_tab(TabId(new_rec.id), new_rec.title, "", true)
                {
                    self.scroll_y = 0.0;
                    self.popover = PopoverMode::None;
                    self.popover_input.clear();
                    self.find_matches.clear();
                    self.persist_metadata_bg(cx);
                    if let Some(ref sync) = self.shared.sync_coordinator {
                        sync.notify_local_change();
                    }
                    self.tab_strip_scroll.scroll_to_item(new_idx);
                    window.notify_text_input_changed(&self.focus_handle);
                    cx.notify();
                }
            }
            Err(err) => {
                self.set_status(format!("Couldn't create tab: {err}"), cx);
            }
        }
    }

    fn close_tab_at(&mut self, idx: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(entry) = self.workspace.tab(idx) else {
            return;
        };
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let closing_id = entry.id.as_str().to_owned();
        let res = {
            let mut store = self.shared.storage.lock();
            store.close_tab(&closing_id, true)
        };
        match res {
            Ok((_next_active, replacement)) => {
                let repl_id = replacement
                    .as_ref()
                    .map(|r| TabId(r.id.clone()))
                    .unwrap_or_else(|| TabId::from_seq(1));
                if self.workspace.close_tab(idx, repl_id).is_some() {
                    self.scroll_y = 0.0;
                    self.popover = PopoverMode::None;
                    self.popover_input.clear();
                    self.find_matches.clear();
                    self.persist_metadata_bg(cx);
                    if let Some(ref sync) = self.shared.sync_coordinator {
                        sync.notify_local_change();
                    }
                    let active_idx = self.workspace.active_tab_index();
                    self.tab_strip_scroll.scroll_to_item(active_idx);
                    window.notify_text_input_changed(&self.focus_handle);
                    cx.notify();
                }
            }
            Err(err) => {
                self.set_status(format!("Couldn't close tab: {err}"), cx);
            }
        }
    }

    fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.workspace.tab_count();
        if len <= 1 {
            return;
        }
        let from = self.workspace.active_tab_index();
        let to = (from as isize + delta).clamp(0, len as isize - 1) as usize;
        if self.workspace.move_tab(from, to) {
            let ordered: Vec<String> = self
                .workspace
                .ordered_ids()
                .into_iter()
                .map(|id| id.0)
                .collect();
            let active_id = self.workspace.active_tab_id().as_str().to_owned();
            let storage = self.shared.storage.clone();
            let sync = self.shared.sync_coordinator.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = storage.lock();
                    let _ = guard.reorder_tabs(&ordered, &active_id);
                    if let Some(s) = sync {
                        s.notify_local_change();
                    }
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(to);
            cx.notify();
        }
    }

    fn commit_rename_tab(&mut self, raw: &str, cx: &mut Context<Self>) {
        let idx = self.workspace.active_tab_index();
        let title_opt = (!raw.trim().is_empty()).then(|| raw.trim().to_owned());
        self.workspace.rename_tab(idx, title_opt.clone());
        let id = self.workspace.active_tab_id().as_str().to_owned();
        let storage = self.shared.storage.clone();
        let sync = self.shared.sync_coordinator.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.rename_tab(&id, title_opt);
                if let Some(s) = sync {
                    s.notify_local_change();
                }
            })
            .detach();
        self.set_status(self.workspace.tab_title(idx), cx);
        cx.notify();
    }

    // --- Window drag handlers ---

    fn on_start_window_drag(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
        if hwnd == 0 {
            return;
        }
        let (Some((cx_px, cy_px)), Some(rect)) = (
            self.shared.controller.cursor_screen_pos(),
            self.shared.controller.window_rect(hwnd),
        ) else {
            return;
        };
        #[cfg(target_os = "macos")]
        let coord_scale = 1.0_f32;
        #[cfg(not(target_os = "macos"))]
        let coord_scale = window.scale_factor().max(0.5);
        let _ = window;
        let w = rect.width.max(1) as f32;
        let grab_frac_x = ((cx_px - rect.x) as f32 / w).clamp(0.0, 1.0);
        let grab_offset_y_logical = ((cy_px - rect.y).max(0) as f32) / coord_scale;
        self.drag_grab = Some((grab_frac_x, grab_offset_y_logical));
        self.shared.is_dragging.store(true, Ordering::Release);
    }

    fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if let Some((grab_frac_x, grab_offset_y_logical)) = self.drag_grab {
            if event.pressed_button != Some(MouseButton::Left) {
                self.finish_window_drag();
            } else {
                *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragMove {
                    grab_frac_x,
                    grab_offset_y_logical,
                });
                let _ = self.shared.pos_wake_tx.try_send(());
            }
        }
    }

    fn on_root_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.drag_grab.is_some() {
            self.finish_window_drag();
        }
    }

    fn finish_window_drag(&mut self) {
        self.drag_grab = None;
        *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragEnd);
        let _ = self.shared.pos_wake_tx.try_send(());
    }

    // --- Mouse handlers ---

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if let Some(block_idx) = self.last_layout.hit_test_checkbox(event.position) {
            if self
                .workspace
                .active_mut()
                .toggle_checklist_at_block(block_idx)
            {
                self.on_mutated(window, cx);
            }
            return;
        }
        let (pos, affinity) = self
            .last_layout
            .hit_test_position_with_affinity(event.position);
        let link_mod = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        if link_mod
            && let Some(url) = self.workspace.active().blocks()[pos.block].link_at(pos.offset)
        {
            scratchpad_platform::current::open_url_safe(url);
            return;
        }
        self.is_selecting = true;
        self.workspace
            .active_mut()
            .set_cursor_with_affinity(pos, event.modifiers.shift, affinity);
        self.on_selection_changed(window, cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        let (pos, affinity) = self
            .last_layout
            .hit_test_position_with_affinity(event.position);
        self.workspace
            .active_mut()
            .set_cursor_with_affinity(pos, true, affinity);
        self.on_selection_changed(window, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta_y = match event.delta {
            ScrollDelta::Lines(p) => -p.y * 28.0,
            ScrollDelta::Pixels(p) => -f32::from(p.y),
        };
        let max_scroll = self.last_layout.max_scroll();
        self.scroll_y = (self.scroll_y + delta_y).clamp(0.0, max_scroll);
        cx.notify();
    }

    // --- Action handlers ---

    fn handle_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            self.popover_input.pop();
            if self.popover == PopoverMode::Find {
                self.recompute_find_matches();
            }
            cx.notify();
            return;
        }
        if self.workspace.active_mut().backspace().mutated {
            self.on_mutated(window, cx);
        }
    }

    fn handle_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        match self.popover {
            PopoverMode::Find => {
                if !self.find_matches.is_empty() {
                    self.active_find_index = (self.active_find_index + 1) % self.find_matches.len();
                    self.jump_to_active_find(window, cx);
                }
                return;
            }
            PopoverMode::Link => {
                let url = self.popover_input.trim().to_owned();
                self.popover = PopoverMode::None;
                self.popover_input.clear();
                if self.workspace.active_mut().apply_link(&url) {
                    self.on_mutated(window, cx);
                } else {
                    self.set_status("Use an http://, https://, or mailto: link", cx);
                }
                return;
            }
            PopoverMode::RenameTab => {
                let next_title = self.popover_input.clone();
                self.popover = PopoverMode::None;
                self.popover_input.clear();
                self.commit_rename_tab(&next_title, cx);
                return;
            }
            PopoverMode::None => {}
        }
        if self.workspace.active_mut().insert_newline().mutated {
            self.on_mutated(window, cx);
        }
    }

    fn handle_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            self.popover = PopoverMode::None;
            self.popover_input.clear();
            self.find_matches.clear();
            cx.notify();
            return;
        }
        if self.workspace.active().marked_range().is_some() {
            self.workspace.active_mut().unmark_text();
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        if self.workspace.active_mut().collapse_selection() {
            self.on_selection_changed(window, cx);
            return;
        }
        self.dismiss_self(cx);
    }

    fn handle_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(md) = self.workspace.active().selected_markdown() {
            self.write_clipboard(&md, cx);
        }
    }

    fn handle_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(md) = self.workspace.active().selected_markdown() {
            self.write_clipboard(&md, cx);
            if self.workspace.active_mut().backspace().mutated {
                self.on_mutated(window, cx);
            }
        }
    }

    fn handle_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.has_open_popover() {
            self.popover_input.push_str(text.trim());
            if self.popover == PopoverMode::Find {
                self.recompute_find_matches();
            }
            cx.notify();
            return;
        }
        if self.workspace.active_mut().paste_plain_text(&text).mutated {
            self.on_mutated(window, cx);
        }
    }

    fn handle_paste_raw(&mut self, _: &PasteRaw, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.workspace.active_mut().paste_raw_text(&text).mutated {
            self.on_mutated(window, cx);
        }
    }

    fn write_clipboard(&self, text: &str, cx: &mut Context<Self>) {
        let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
        if scratchpad_platform::current::write_clipboard_text(
            (hwnd != 0).then_some(hwnd),
            text,
            false,
        )
        .is_ok()
        {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    }
}

impl Focusable for ScratchpadView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for ScratchpadView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (text, actual) = self
            .workspace
            .active()
            .text_for_global_utf16_range(range_utf16);
        actual_range.replace(actual);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (range, reversed) = self.workspace.active().global_utf16_selection();
        Some(UTF16Selection { range, reversed })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .active_mut()
            .set_selection_from_global_utf16(range_utf16, false);
        self.on_selection_changed(window, cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let doc = self.workspace.active();
        let last = doc.blocks().len() - 1;
        let end = scratchpad_core::Position::new(last, doc.blocks()[last].text.len());
        Some(doc.pos_to_global_utf16(end))
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.workspace.active().global_utf16_marked_range()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.active_mut().unmark_text();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            if !new_text.contains('\n') {
                self.popover_input.push_str(new_text);
                if self.popover == PopoverMode::Find {
                    self.recompute_find_matches();
                    self.jump_to_active_find(window, cx);
                }
                cx.notify();
            }
            return;
        }
        if self
            .workspace
            .active_mut()
            .replace_global_utf16_range(range_utf16, new_text)
            .mutated
        {
            self.on_mutated(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .active_mut()
            .replace_and_mark_global_utf16_range(range_utf16, new_text, new_selected_range_utf16)
            .mutated
        {
            self.on_mutated(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let doc = self.workspace.active();
        let pos = doc.global_utf16_to_pos(range_utf16.start);
        let affinity = if pos == doc.selection().head {
            doc.caret_affinity()
        } else {
            LineAffinity::Downstream
        };
        self.last_layout.caret_bounds(pos, affinity)
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        if range_utf16.start == range_utf16.end {
            return self
                .bounds_for_range(range_utf16, bounds, window, cx)
                .into_iter()
                .collect();
        }
        let doc = self.workspace.active();
        let start = doc.global_utf16_to_pos(range_utf16.start);
        let end = doc.global_utf16_to_pos(range_utf16.end);
        let rects = self.last_layout.selection_rects(start, end);
        if rects.is_empty() {
            self.bounds_for_range(range_utf16, bounds, window, cx)
                .into_iter()
                .collect()
        } else {
            rects
        }
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let pos = self.last_layout.hit_test_position(point);
        Some(self.workspace.active().pos_to_global_utf16(pos))
    }
}

impl Render for ScratchpadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shared.render_count.fetch_add(1, Ordering::SeqCst);
        self.shared
            .last_render_qpc
            .store(scratchpad_platform::current::qpc_now(), Ordering::SeqCst);

        let is_focused = self.focus_handle.is_focused(window);
        let theme = self.theme.clone();
        let is_hc = self.high_contrast || theme.id.is_high_contrast();
        let border_color = if is_focused {
            theme.border_focused
        } else {
            theme.border_idle
        };
        let border_width = if is_hc { px(2.0) } else { px(1.0) };
        let corner_radius = scratchpad_platform::current::window_corner_radius(
            self.shared.raw_hwnd.load(Ordering::Acquire),
        );
        let typography = EditorTypography::from(&self.metadata.settings);

        let active_idx = self.workspace.active_tab_index();
        let tab_count = self.workspace.tab_count();
        let words = self.workspace.active().word_count();
        let chars = self.workspace.active().char_count();
        let pinned = self.pinned;
        let show_pinned_pill = pinned && self.status_pill.is_none();
        let status_text = self
            .status_pill
            .as_ref()
            .map(|(s, _)| s.clone())
            .unwrap_or_else(|| format!("{words}w · {chars}c"));

        let tab_items = (0..tab_count).map(|idx| {
            let is_active = idx == active_idx;
            let occupied = self.workspace.tab_occupied(idx);
            let full_title = self.workspace.tab_title(idx);
            let tab_label = self.workspace.tab_label(idx, 24);
            let a11y_label = if occupied {
                full_title.clone()
            } else {
                format!("{full_title}, empty")
            };
            let ent_click = cx.entity().clone();
            let ent_mid = ent_click.clone();
            let ent_close = ent_click.clone();
            let ent_a11y = ent_click.clone();
            let ent_close_a11y = ent_click.clone();

            div()
                .flex_none()
                .h(px(24.0))
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .rounded(px(5.0))
                .bg(if is_active && !is_hc {
                    as_hsla(theme.surface_elevated)
                } else {
                    gpui::transparent_black()
                })
                .border(if is_hc { px(1.5) } else { px(0.0) })
                .border_color(if is_active {
                    as_hsla(theme.accent)
                } else if is_hc {
                    as_hsla(theme.border_idle)
                } else {
                    gpui::transparent_black()
                })
                .child(
                    div()
                        .id(SharedString::from(format!("workspace-tab-{idx}")))
                        .role(accesskit::Role::Tab)
                        .aria_label(a11y_label)
                        .when(idx < 9, |el| {
                            let prefix = if cfg!(target_os = "macos") {
                                "Meta"
                            } else {
                                "Control"
                            };
                            el.aria_keyshortcuts(format!("{prefix}+{}", idx + 1))
                        })
                        .aria_selected(is_active)
                        .aria_position_in_set(idx + 1)
                        .aria_size_of_set(tab_count)
                        .max_w(px(136.0))
                        .min_w(if is_active && tab_count > 1 {
                            px(52.0)
                        } else {
                            px(44.0)
                        })
                        .h_full()
                        .pl(px(8.0))
                        .pr(if is_active && tab_count > 1 {
                            px(4.0)
                        } else {
                            px(8.0)
                        })
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                            cx.stop_propagation();
                            ent_mid.update(cx, |view, cx| {
                                view.close_tab_at(idx, window, cx);
                            });
                        })
                        .on_click(move |event, window, cx| {
                            ent_click.update(cx, |view, cx| {
                                if event.click_count() >= 2
                                    && idx == view.workspace.active_tab_index()
                                {
                                    view.popover = PopoverMode::RenameTab;
                                    view.popover_input = view
                                        .workspace
                                        .custom_title(idx)
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| view.workspace.tab_title(idx));
                                    cx.notify();
                                } else {
                                    view.switch_to_tab(idx, window, cx);
                                }
                            });
                        })
                        .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                            ent_a11y.update(cx, |view, cx| {
                                view.switch_to_tab(idx, window, cx);
                            });
                        })
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                })
                                .truncate()
                                .child(tab_label),
                        ),
                )
                .when(is_active && tab_count > 1, |this| {
                    // Sibling of Role::Tab for valid ARIA semantics and >= 24x24 px hit target.
                    this.child(
                        div()
                            .id(SharedString::from(format!("close-tab-{idx}")))
                            .role(accesskit::Role::Button)
                            .aria_label(format!("Close {full_title}"))
                            .aria_keyshortcuts(if cfg!(target_os = "macos") {
                                "Meta+Shift+W"
                            } else {
                                "Control+Shift+W"
                            })
                            .flex_none()
                            .size(px(24.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.code_bg).text_color(theme.text_primary))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                ent_close.update(cx, |view, cx| {
                                    view.close_tab_at(idx, window, cx);
                                });
                            })
                            .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                                ent_close_a11y.update(cx, |view, cx| {
                                    view.close_tab_at(idx, window, cx);
                                });
                            })
                            .child("×"),
                    )
                })
                .when(is_active, |this| {
                    this.child(
                        div()
                            .absolute()
                            .bottom(px(0.0))
                            .left(px(5.0))
                            .right(px(5.0))
                            .h(px(2.0))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                })
        });

        let ent_new = cx.entity().clone();
        let ent_new_a11y = ent_new.clone();
        let new_tab_btn = div()
            .id("new-tab-btn")
            .role(accesskit::Role::Button)
            .aria_label("New tab")
            .aria_keyshortcuts(if cfg!(target_os = "macos") {
                "Meta+T"
            } else {
                "Control+T"
            })
            .flex_none()
            .size(px(NEW_TAB_BUTTON_WIDTH_LOGICAL))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .text_color(theme.text_muted)
            .hover(|s| s.bg(theme.surface_elevated).text_color(theme.text_primary))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                ent_new.update(cx, |view, cx| {
                    view.create_new_tab(window, cx);
                });
            })
            .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                ent_new_a11y.update(cx, |view, cx| {
                    view.create_new_tab(window, cx);
                });
            })
            .child("+");

        let ent_set = cx.entity().clone();
        let ent_set_a11y = ent_set.clone();
        let settings_btn = div()
            .id("settings-btn")
            .role(accesskit::Role::Button)
            .aria_label("Settings")
            .aria_keyshortcuts(if cfg!(target_os = "macos") {
                "Meta+,"
            } else {
                "Control+,"
            })
            .flex_none()
            .size(px(SETTINGS_BUTTON_WIDTH_LOGICAL))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .text_color(theme.text_muted)
            .hover(|s| s.bg(theme.surface_elevated).text_color(theme.text_primary))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(move |_, _, cx| {
                ent_set.update(cx, |view, _| {
                    let _ = view.shared.open_settings_tx.try_send(None);
                });
            })
            .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                ent_set_a11y.update(cx, |view, _| {
                    let _ = view.shared.open_settings_tx.try_send(None);
                });
            })
            .child("\u{2699}\u{fe0e}");

        let grip_dot = || div().size(px(2.5)).rounded_full().bg(theme.text_muted);
        let drag_handle = div()
            .id("window-drag-handle")
            .aria_label("Move window")
            .flex_none()
            .ml(px(DRAG_GRIP_MARGIN_LEFT_LOGICAL))
            .w(px(DRAG_GRIP_WIDTH_LOGICAL))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_move()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    ),
            );

        let popover_el = match self.popover {
            PopoverMode::None => None,
            PopoverMode::Find => Some(
                div()
                    .id("popover-find")
                    .role(accesskit::Role::Search)
                    .aria_label("Find in tab")
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.accent)
                    .rounded_md()
                    .text_xs()
                    .text_color(theme.text_primary)
                    .child(div().min_w_0().truncate().child(format!(
                        "Find: {} ({}/{})",
                        if self.popover_input.is_empty() {
                            "type to search…"
                        } else {
                            &self.popover_input
                        },
                        if self.find_matches.is_empty() {
                            0
                        } else {
                            self.active_find_index + 1
                        },
                        self.find_matches.len()
                    ))),
            ),
            PopoverMode::Link => Some(
                div()
                    .id("popover-link")
                    .role(accesskit::Role::TextInput)
                    .aria_label("Link URL")
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.accent)
                    .rounded_md()
                    .text_xs()
                    .text_color(theme.text_primary)
                    .child(div().min_w_0().truncate().child(format!(
                        "Link: {}",
                        if self.popover_input.is_empty() {
                            "https://…"
                        } else {
                            &self.popover_input
                        }
                    ))),
            ),
            PopoverMode::RenameTab => Some(
                div()
                    .id("popover-rename-tab")
                    .role(accesskit::Role::TextInput)
                    .aria_label("Rename tab")
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.accent)
                    .rounded_md()
                    .text_xs()
                    .text_color(theme.text_primary)
                    .child(div().min_w_0().truncate().child(format!(
                        "Rename: {}",
                        if self.popover_input.is_empty() {
                            "Blank uses heading"
                        } else {
                            &self.popover_input
                        }
                    ))),
            ),
        };

        div()
            .id("scratchpad-root")
            .role(accesskit::Role::Document)
            .aria_label("Scratchpad editor")
            .key_context("Scratchpad")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .overflow_hidden()
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .capture_any_mouse_down(cx.listener(|v, _, window, cx| {
                if !window.is_window_active() {
                    #[cfg(target_os = "macos")]
                    {
                        let hwnd = v.shared.raw_hwnd.load(Ordering::Acquire);
                        if hwnd != 0 {
                            v.shared.controller.show_and_focus(hwnd);
                        }
                    }
                    cx.activate(true);
                    window.activate_window();
                    window.focus(&v.focus_handle, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_backspace))
            .on_action(cx.listener(|v, _: &Delete, w, cx| {
                if v.workspace.active_mut().delete().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &BackspaceWord, w, cx| {
                if v.workspace.active_mut().backspace_word().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &DeleteWord, w, cx| {
                if v.workspace.active_mut().delete_word().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_enter))
            .on_action(cx.listener(|v, _: &SoftBreak, w, cx| {
                if v.workspace.active_mut().insert_soft_break().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &MoveLeft, w, cx| {
                v.workspace.active_mut().move_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveRight, w, cx| {
                v.workspace.active_mut().move_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordLeft, w, cx| {
                v.workspace.active_mut().move_word_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordRight, w, cx| {
                v.workspace.active_mut().move_word_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveUp, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveDown, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_down_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLeft, w, cx| {
                v.workspace.active_mut().move_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectRight, w, cx| {
                v.workspace.active_mut().move_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordLeft, w, cx| {
                v.workspace.active_mut().move_word_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordRight, w, cx| {
                v.workspace.active_mut().move_word_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectUp, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectDown, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_down_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &LineStart, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_start_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &LineEnd, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_end_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLineStart, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_start_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLineEnd, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_line_end_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &DocStart, w, cx| {
                v.workspace.active_mut().move_doc_start(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &DocEnd, w, cx| {
                v.workspace.active_mut().move_doc_end(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectAll, w, cx| {
                v.workspace.active_mut().select_all();
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleBold, w, cx| {
                if v.workspace.active_mut().toggle_mark(InlineMarks::BOLD) {
                    v.on_mutated(w, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleItalic, w, cx| {
                if v.workspace.active_mut().toggle_mark(InlineMarks::ITALIC) {
                    v.on_mutated(w, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleStrike, w, cx| {
                if v.workspace
                    .active_mut()
                    .toggle_mark(InlineMarks::STRIKETHROUGH)
                {
                    v.on_mutated(w, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleCode, w, cx| {
                if v.workspace.active_mut().toggle_mark(InlineMarks::CODE) {
                    v.on_mutated(w, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ClearFormatting, w, cx| {
                if v.workspace.active_mut().clear_inline_formatting() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Heading1, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Heading(1));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading2, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Heading(2));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading3, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Heading(3));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Paragraph, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Paragraph);
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &BulletList, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::BulletList { indent: 0 });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &NumberedList, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::NumberedList { indent: 0 });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Checklist, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Checklist {
                        indent: 0,
                        checked: false,
                    });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleChecklistOrOpenLink, w, cx| {
                if let Some(url) = v.workspace.active().link_at_caret() {
                    let url = url.to_owned();
                    scratchpad_platform::current::open_url_safe(&url);
                    return;
                }
                if v.workspace.active_mut().toggle_checklist_checked() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Blockquote, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::Blockquote);
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleCodeBlock, w, cx| {
                v.workspace
                    .active_mut()
                    .toggle_block_kind(BlockKind::CodeBlock { language: None });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Indent, w, cx| {
                if v.workspace.active_mut().indent() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Outdent, w, cx| {
                if v.workspace.active_mut().outdent() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &MoveLineUp, w, cx| {
                if v.workspace.active_mut().move_line_up() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &MoveLineDown, w, cx| {
                if v.workspace.active_mut().move_line_down() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &DeleteLine, w, cx| {
                if v.workspace.active_mut().delete_current_line() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Undo, w, cx| {
                if v.workspace.active_mut().undo() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Redo, w, cx| {
                if v.workspace.active_mut().redo() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_copy))
            .on_action(cx.listener(Self::handle_cut))
            .on_action(cx.listener(Self::handle_paste))
            .on_action(cx.listener(Self::handle_paste_raw))
            .on_action(cx.listener(|v, _: &CopyAllMarkdown, _, cx| {
                let md = v.workspace.active().to_markdown();
                v.write_clipboard(&md, cx);
                v.set_status("Copied Markdown", cx);
            }))
            .on_action(cx.listener(|v, _: &CopyAllPlain, _, cx| {
                let plain = v.workspace.active().to_plain_text();
                v.write_clipboard(&plain, cx);
                v.set_status("Copied plain text", cx);
            }))
            .on_action(cx.listener(|v, _: &ClearTab, w, cx| {
                if v.workspace.active_mut().clear_slot() {
                    v.on_mutated(w, cx);
                    v.set_status(
                        if cfg!(target_os = "macos") {
                            "Cleared — ⌘Z to undo"
                        } else {
                            "Cleared — Ctrl+Z to undo"
                        },
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|v, _: &OpenFind, _, cx| {
                v.popover = PopoverMode::Find;
                v.popover_input.clear();
                v.find_matches.clear();
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &OpenLinkPill, _, cx| {
                v.popover = PopoverMode::Link;
                v.popover_input.clear();
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &OpenSettings, _, _cx| {
                let _ = v.shared.open_settings_tx.try_send(None);
            }))
            .on_action(cx.listener(Self::handle_escape))
            .on_action(cx.listener(|v, _: &DismissWindow, _, cx| {
                v.dismiss_self(cx);
            }))
            .on_action(cx.listener(|v, _: &TogglePin, _, cx| {
                v.toggle_pin(cx);
            }))
            .on_action(cx.listener(|v, _: &NewTab, w, cx| v.create_new_tab(w, cx)))
            .on_action(cx.listener(|v, _: &CloseTab, w, cx| {
                let idx = v.workspace.active_tab_index();
                v.close_tab_at(idx, w, cx);
            }))
            .on_action(cx.listener(|v, _: &RenameTab, _, cx| {
                let idx = v.workspace.active_tab_index();
                v.popover = PopoverMode::RenameTab;
                v.popover_input = v
                    .workspace
                    .custom_title(idx)
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.workspace.tab_title(idx));
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &MoveTabLeft, _, cx| v.move_active_tab(-1, cx)))
            .on_action(cx.listener(|v, _: &MoveTabRight, _, cx| v.move_active_tab(1, cx)))
            .on_action(cx.listener(|v, _: &Tab1, w, cx| v.switch_to_tab(0, w, cx)))
            .on_action(cx.listener(|v, _: &Tab2, w, cx| v.switch_to_tab(1, w, cx)))
            .on_action(cx.listener(|v, _: &Tab3, w, cx| v.switch_to_tab(2, w, cx)))
            .on_action(cx.listener(|v, _: &Tab4, w, cx| v.switch_to_tab(3, w, cx)))
            .on_action(cx.listener(|v, _: &Tab5, w, cx| v.switch_to_tab(4, w, cx)))
            .on_action(cx.listener(|v, _: &Tab6, w, cx| v.switch_to_tab(5, w, cx)))
            .on_action(cx.listener(|v, _: &Tab7, w, cx| v.switch_to_tab(6, w, cx)))
            .on_action(cx.listener(|v, _: &Tab8, w, cx| v.switch_to_tab(7, w, cx)))
            .on_action(cx.listener(|v, _: &Tab9, w, cx| v.switch_to_tab(8, w, cx)))
            .on_action(cx.listener(|v, _: &NextTab, w, cx| {
                let count = v.workspace.tab_count();
                if count > 1 {
                    let next = (v.workspace.active_tab_index() + 1) % count;
                    v.switch_to_tab(next, w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &PrevTab, w, cx| {
                let count = v.workspace.tab_count();
                if count > 1 {
                    let prev = (v.workspace.active_tab_index() + count - 1) % count;
                    v.switch_to_tab(prev, w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &QuitApp, _, cx| {
                v.flush_sync_all();
                cx.quit();
            }))
            // Slim draggable app bar with scrollable dynamic tabs, + button, and drag grip
            .child(
                div()
                    .id("scratchpad-app-bar")
                    .h(px(DRAG_BAR_HEIGHT_LOGICAL))
                    .w_full()
                    .px(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(APP_BAR_GAP_LOGICAL))
                    .border_b_1()
                    .border_color(if is_hc {
                        theme.border_control
                    } else {
                        theme.border_idle
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
                    .child(
                        div()
                            .id("workspace-tab-list")
                            .role(accesskit::Role::TabList)
                            .aria_orientation(accesskit::Orientation::Horizontal)
                            .aria_label("Open tabs")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .overflow_x_scroll()
                            .track_scroll(&self.tab_strip_scroll)
                            .children(tab_items),
                    )
                    .child(new_tab_btn)
                    .child(settings_btn)
                    .child(drag_handle),
            )
            // Non-blocking macOS setup/conflict banner when global shortcut needs attention
            .when_some(
                (!self.setup_banner_dismissed)
                    .then(|| self.hotkey_error.clone())
                    .flatten(),
                |this, err| {
                    let ent_fix = cx.entity().clone();
                    let ent_dismiss = ent_fix.clone();
                    this.child(
                        div()
                            .id("setup-attention-banner")
                            .role(accesskit::Role::Alert)
                            .w_full()
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(theme.surface_elevated)
                            .border_b_1()
                            .border_color(theme.error_text)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_size(px(11.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(theme.error_text)
                                    .child(err),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("setup-banner-fix-btn")
                                            .role(accesskit::Role::Button)
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .bg(theme.accent)
                                            .text_color(theme.accent_text)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, _, cx| {
                                                ent_fix.update(cx, |v, _| {
                                                    #[cfg(target_os = "macos")]
                                                    let target = Some(SettingsSection::Permissions);
                                                    #[cfg(not(target_os = "macos"))]
                                                    let target =
                                                        Some(SettingsSection::ShortcutsPrivacy);
                                                    let _ =
                                                        v.shared.open_settings_tx.try_send(target);
                                                });
                                            })
                                            .child("Fix setup"),
                                    )
                                    .child(
                                        div()
                                            .id("setup-banner-dismiss-btn")
                                            .role(accesskit::Role::Button)
                                            .aria_label("Dismiss notice")
                                            .px(px(4.0))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, _, cx| {
                                                ent_dismiss.update(cx, |v, cx| {
                                                    v.setup_banner_dismissed = true;
                                                    cx.notify();
                                                });
                                            })
                                            .child("×"),
                                    ),
                            ),
                    )
                },
            )
            // Non-destructive sync conflict tab banner (shown only on deterministic `tab-cf-*` copies)
            .when(
                self.workspace
                    .active_tab_id()
                    .as_str()
                    .starts_with("tab-cf-"),
                |this| {
                    let ent_keep = cx.entity().clone();
                    let ent_del = ent_keep.clone();
                    this.child(
                        div()
                            .id("sync-conflict-banner")
                            .role(accesskit::Role::Alert)
                            .w_full()
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(theme.surface_elevated)
                            .border_b_1()
                            .border_color(theme.border_focused)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_size(px(11.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(theme.text_primary)
                                    .child("Conflict copy from another device"),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("sync-conflict-keep-btn")
                                            .role(accesskit::Role::Button)
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .bg(theme.accent)
                                            .text_color(theme.accent_text)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, window, cx| {
                                                ent_keep.update(cx, |v, cx| {
                                                    v.keep_conflict_tab_as_normal(window, cx);
                                                });
                                            })
                                            .child("Keep as tab"),
                                    )
                                    .child(
                                        div()
                                            .id("sync-conflict-delete-btn")
                                            .role(accesskit::Role::Button)
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .bg(theme.surface_elevated)
                                            .border_1()
                                            .border_color(theme.border_idle)
                                            .text_color(theme.text_muted)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, window, cx| {
                                                ent_del.update(cx, |v, cx| {
                                                    let idx = v.workspace.active_tab_index();
                                                    v.close_tab_at(idx, window, cx);
                                                });
                                            })
                                            .child("Delete copy"),
                                    ),
                            ),
                    )
                },
            )
            // Main distraction-free writing canvas
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .px(px(20.0))
                    .pt(px(EDITOR_PAD_TOP_LOGICAL))
                    .pb(px(EDITOR_PAD_BOTTOM_LOGICAL))
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll(cx.listener(Self::on_scroll_wheel))
                    .child(WysiwygEditorElement {
                        view: cx.entity().clone(),
                        theme: theme.clone(),
                        typography,
                    })
                    .when_some(popover_el, |this, pill| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(8.0))
                                .left(px(12.0))
                                .right(px(12.0))
                                .flex()
                                .justify_end()
                                .child(pill),
                        )
                    }),
            )
            // Slim 22 px micro-footer (clickable Unpin badge when pinned + word & char count)
            .child(
                div()
                    .id("scratchpad-footer")
                    .role(accesskit::Role::Status)
                    .h(px(MICRO_FOOTER_HEIGHT_LOGICAL))
                    .w_full()
                    .min_w_0()
                    .px(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .when(show_pinned_pill, |this| {
                        let ent_unpin = cx.entity().clone();
                        let ent_unpin_a11y = ent_unpin.clone();
                        this.child(
                            div()
                                .id("footer-unpin-btn")
                                .role(accesskit::Role::Button)
                                .aria_label("Unpin window")
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.accent)
                                .hover(|s| s.bg(theme.surface_elevated))
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    cx.stop_propagation();
                                    ent_unpin.update(cx, |v, cx| v.toggle_pin(cx));
                                })
                                .on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                                    ent_unpin_a11y.update(cx, |v, cx| v.toggle_pin(cx));
                                })
                                .child("Pinned ×"),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(status_text),
                    ),
            )
            // Seamless outer border overlay matching native window corner radius (painted above children)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(corner_radius))
                    .border(border_width)
                    .border_color(border_color),
            )
    }
}
