use crate::editor_element::{EditorLayoutSnapshot, EditorTypography, WysiwygEditorElement};
use crate::theme::{Theme, as_hsla};
use async_channel::Sender;
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, SharedString, UTF16Selection, Window, accesskit, actions, div, prelude::*, px,
};
use parking_lot::Mutex;
use scratchpad_core::{
    BlockKind, InlineMarks, LineAffinity, MatchSpan, SLOT_COUNT, WorkspaceState,
};
use scratchpad_platform::WindowController;
use scratchpad_storage::{
    AppMetadata, AppSettings, SavedWindowPos, StorageBackend, ThemeId, WindowCorner,
};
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
        ClearSlot,
        OpenFind,
        OpenLinkPill,
        OpenSettings,
        EscapeAction,
        DismissWindow,
        TogglePin,
        Slot1,
        Slot2,
        Slot3,
        Slot4,
        Slot5,
        NextSlot,
        PrevSlot,
        QuitApp,
    ]
);

pub fn bind_scratchpad_keys(cx: &mut App) {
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
        KeyBinding::new("ctrl-shift-delete", ClearSlot, Some("Scratchpad")),
        KeyBinding::new("ctrl-f", OpenFind, Some("Scratchpad")),
        KeyBinding::new("ctrl-k", OpenLinkPill, Some("Scratchpad")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Scratchpad")),
        KeyBinding::new("escape", EscapeAction, Some("Scratchpad")),
        KeyBinding::new("ctrl-w", DismissWindow, Some("Scratchpad")),
        KeyBinding::new("alt-f4", DismissWindow, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-p", TogglePin, Some("Scratchpad")),
        KeyBinding::new("ctrl-1", Slot1, Some("Scratchpad")),
        KeyBinding::new("ctrl-2", Slot2, Some("Scratchpad")),
        KeyBinding::new("ctrl-3", Slot3, Some("Scratchpad")),
        KeyBinding::new("ctrl-4", Slot4, Some("Scratchpad")),
        KeyBinding::new("ctrl-5", Slot5, Some("Scratchpad")),
        KeyBinding::new("ctrl-tab", NextSlot, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-tab", PrevSlot, Some("Scratchpad")),
        KeyBinding::new("ctrl-shift-q", QuitApp, Some("Scratchpad")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverMode {
    None,
    Find,
    Link,
}

#[derive(Debug, Clone, Copy)]
pub enum PositionCommand {
    DragMove { grab_frac_x: f32, grab_offset_y: i32 },
    DragEnd,
    ApplyCorner(WindowCorner),
}

pub struct SharedAppState {
    pub storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    pub controller: Arc<dyn WindowController>,
    pub raw_hwnd: AtomicIsize,
    pub prev_foreground: AtomicIsize,
    pub active_slot: AtomicUsize,
    pub pinned: Mutex<bool>,
    pub manual_window_pos: Mutex<Option<SavedWindowPos>>,
    pub settings: Mutex<AppSettings>,
    pub settings_open: AtomicBool,
    pub is_dragging: AtomicBool,
    pub pending_pos_cmd: Mutex<Option<PositionCommand>>,
    pub pos_wake_tx: Sender<()>,
    pub open_settings_tx: Sender<()>,
    pub idle_wake_tx: Sender<()>,
    pub last_dismiss_instant: Mutex<Option<Instant>>,
    pub render_count: AtomicUsize,
    pub last_render_qpc: AtomicI64,
}

pub struct ScratchpadView {
    pub focus_handle: FocusHandle,
    pub workspace: WorkspaceState,
    pub shared: Arc<SharedAppState>,
    pub metadata: AppMetadata,
    pub theme: Theme,
    pub high_contrast: bool,
    pub last_layout: EditorLayoutSnapshot,
    pub is_selecting: bool,
    pub drag_grab: Option<(f32, i32)>,
    pub pending_scroll_to_caret: bool,
    pub scroll_y: f32,
    pub popover: PopoverMode,
    pub popover_input: String,
    pub find_matches: Vec<MatchSpan>,
    pub active_find_index: usize,
    pub status_pill: Option<(String, Instant)>,
    pub pinned: bool,
    pub pending_save_generation: u64,
}

impl ScratchpadView {
    pub fn new(
        shared: Arc<SharedAppState>,
        theme: Theme,
        high_contrast: bool,
        hotkey_hint: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let slots: Vec<String> = {
            let store = shared.storage.lock();
            (0..SLOT_COUNT)
                .map(|i| store.load_slot(i).to_owned())
                .collect()
        };
        let meta = AppMetadata {
            active_slot: shared.active_slot.load(Ordering::Acquire).min(SLOT_COUNT - 1),
            pinned: *shared.pinned.lock(),
            window_width: 580.0,
            window_height: 440.0,
            manual_window_pos: *shared.manual_window_pos.lock(),
            settings: shared.settings.lock().clone().sanitized(),
        };

        let initial_status = if hotkey_hint.starts_with("Hotkey conflict:") {
            Some((hotkey_hint, Instant::now()))
        } else {
            None
        };

        Self {
            focus_handle: cx.focus_handle(),
            workspace: WorkspaceState::from_markdown_slots(&slots, meta.active_slot),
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
            pending_save_generation: 0,
        }
    }

    pub fn apply_settings(&mut self, settings: AppSettings, os_high_contrast: bool, cx: &mut Context<Self>) {
        let clean = settings.sanitized();
        self.high_contrast = os_high_contrast;
        self.theme = Theme::effective(clean.theme_id, os_high_contrast);
        self.metadata.settings = clean;
        self.metadata.manual_window_pos = *self.shared.manual_window_pos.lock();
        self.workspace.active_mut().clear_preferred_x();
        cx.notify();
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
        let exported = self.workspace.export_all_markdown();
        self.metadata.active_slot = self.workspace.active_slot_index();
        self.metadata.pinned = self.pinned;
        self.metadata.settings = self.shared.settings.lock().clone().sanitized();
        let meta = self.metadata.clone();
        let mut store = self.shared.storage.lock();
        let _ = store.flush_all_urgent(&exported);
        let _ = store.save_metadata(&meta);
        self.workspace.clear_all_dirty();
    }

    fn schedule_debounced_save(&mut self, cx: &mut Context<Self>) {
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let save_gen = self.pending_save_generation;
        let slot_idx = self.workspace.active_slot_index();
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
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = storage_bg.lock();
                    guard.commit_slot(slot_idx, &snapshot)
                })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |view, cx| {
                    view.set_status(format!("Save warning: {err}"), cx);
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
            doc.set_cursor(scratchpad_core::Position::new(m.block, m.range.start), false);
            doc.set_cursor(scratchpad_core::Position::new(m.block, m.range.end), true);
            self.on_selection_changed(window, cx);
        }
    }

    fn dismiss_self(&mut self, cx: &mut Context<Self>) {
        // Persist active edits before hiding and trimming working set.
        let slot_idx = self.workspace.active_slot_index();
        let md = self.workspace.active().to_markdown();
        let storage = self.shared.storage.clone();
        let shared = self.shared.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.commit_slot(slot_idx, &md);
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

    fn switch_to_slot(&mut self, idx: usize, window: &Window, cx: &mut Context<Self>) {
        // Flush departing slot asynchronously
        let old_idx = self.workspace.active_slot_index();
        let old_md = self.workspace.active().to_markdown();
        if self.workspace.switch_slot(idx) {
            self.scroll_y = 0.0;
            self.popover = PopoverMode::None;
            self.find_matches.clear();
            let storage = self.shared.storage.clone();
            let new_idx = self.workspace.active_slot_index();
            self.shared.active_slot.store(new_idx, Ordering::Release);
            self.metadata.active_slot = new_idx;
            self.metadata.pinned = self.pinned;
            self.metadata.manual_window_pos = *self.shared.manual_window_pos.lock();
            self.metadata.settings = self.shared.settings.lock().clone().sanitized();
            let meta = self.metadata.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = storage.lock();
                    let _ = guard.commit_slot(old_idx, &old_md);
                    let _ = guard.save_metadata(&meta);
                })
                .detach();
            self.set_status(self.workspace.slot_tab_title(new_idx), cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    // --- Window drag handlers ---

    fn on_start_window_drag(
        &mut self,
        _event: &MouseDownEvent,
        _window: &mut Window,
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
        let w = rect.width.max(1) as f32;
        let grab_frac_x = ((cx_px - rect.x) as f32 / w).clamp(0.0, 1.0);
        let grab_offset_y = (cy_px - rect.y).max(0);
        self.drag_grab = Some((grab_frac_x, grab_offset_y));
        self.shared.is_dragging.store(true, Ordering::Release);
    }

    fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if let Some((grab_frac_x, grab_offset_y)) = self.drag_grab {
            if event.pressed_button != Some(MouseButton::Left) {
                self.finish_window_drag();
            } else {
                *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragMove {
                    grab_frac_x,
                    grab_offset_y,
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

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if let Some(block_idx) = self.last_layout.hit_test_checkbox(event.position) {
            if self.workspace.active_mut().toggle_checklist_at_block(block_idx) {
                self.on_mutated(window, cx);
            }
            return;
        }
        let (pos, affinity) = self.last_layout.hit_test_position_with_affinity(event.position);
        if event.modifiers.control
            && let Some(url) = self.workspace.active().blocks()[pos.block].link_at(pos.offset)
        {
            #[cfg(windows)]
            scratchpad_platform::windows_adapter::open_url_safe(url);
            return;
        }
        self.is_selecting = true;
        self.workspace
            .active_mut()
            .set_cursor_with_affinity(pos, event.modifiers.shift, affinity);
        self.on_selection_changed(window, cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        let (pos, affinity) = self.last_layout.hit_test_position_with_affinity(event.position);
        self.workspace
            .active_mut()
            .set_cursor_with_affinity(pos, true, affinity);
        self.on_selection_changed(window, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_scroll_wheel(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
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
                    self.set_status("Invalid URL (use http/https/mailto)", cx);
                }
                return;
            }
            PopoverMode::None => {}
        }
        if self.workspace.active_mut().insert_newline().mutated {
            self.on_mutated(window, cx);
        }
    }

    fn handle_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        // Tier 1: close transient popover
        if self.has_open_popover() {
            self.popover = PopoverMode::None;
            self.popover_input.clear();
            self.find_matches.clear();
            cx.notify();
            return;
        }
        // Tier 2: unmark active IME composition
        if self.workspace.active().marked_range().is_some() {
            self.workspace.active_mut().unmark_text();
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        // Tier 3: collapse non-empty selection
        if self.workspace.active_mut().collapse_selection() {
            self.on_selection_changed(window, cx);
            return;
        }
        // Tier 4: dismiss scratchpad & restore previous foreground window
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
        #[cfg(windows)]
        {
            let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
            if scratchpad_platform::windows_adapter::write_clipboard_text(
                (hwnd != 0).then_some(hwnd),
                text,
                false,
            )
            .is_ok()
            {
                return;
            }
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
        #[cfg(windows)]
        self.shared
            .last_render_qpc
            .store(scratchpad_platform::windows_adapter::qpc_now(), Ordering::SeqCst);

        let is_focused = self.focus_handle.is_focused(window);
        let theme = self.theme;
        let border_color = if is_focused {
            theme.border_focused
        } else {
            theme.border_idle
        };
        let border_width = if self.high_contrast || theme.id == ThemeId::HighContrast {
            px(2.0)
        } else {
            px(1.0)
        };
        let typography = EditorTypography::from(&self.metadata.settings);

        let active_slot = self.workspace.active_slot_index();
        let words = self.workspace.active().word_count();
        let chars = self.workspace.active().char_count();
        let pinned = self.pinned;
        let status_text = self
            .status_pill
            .as_ref()
            .map(|(s, _)| s.clone())
            .unwrap_or_else(|| {
                if pinned {
                    format!("PIN · {words}w · {chars}c")
                } else {
                    format!("{words}w · {chars}c")
                }
            });

        let is_hc = self.high_contrast || theme.id == ThemeId::HighContrast;
        let slot_tabs = (0..SLOT_COUNT).map(|idx| {
            let is_active = idx == active_slot;
            let occupied = self.workspace.slot_occupied(idx);
            let full_title = self.workspace.slot_tab_title(idx);
            let tab_label = self.workspace.slot_tab_label(idx, 32);
            let a11y_label = if occupied {
                format!("{full_title} (slot {})", idx + 1)
            } else {
                format!("{full_title} (empty)")
            };
            let ent_click = cx.entity().clone();
            let ent_a11y = ent_click.clone();
            div()
                .id(SharedString::from(format!("slot-tab-{idx}")))
                .role(accesskit::Role::Tab)
                .aria_label(a11y_label)
                .aria_keyshortcuts(format!("Control+{}", idx + 1))
                .aria_selected(is_active)
                .aria_position_in_set(idx + 1)
                .aria_size_of_set(SLOT_COUNT)
                .flex_1()
                .min_w_0()
                .h(px(24.0))
                .px(px(6.0))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(4.0))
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
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(move |_, window, cx| {
                    ent_click.update(cx, |view, cx| {
                        view.switch_to_slot(idx, window, cx);
                    });
                })
                .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                    ent_a11y.update(cx, |view, cx| {
                        view.switch_to_slot(idx, window, cx);
                    });
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_center()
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
                )
                .when(is_active, |this| {
                    this.child(
                        div()
                            .absolute()
                            .bottom(px(0.0))
                            .left(px(4.0))
                            .right(px(4.0))
                            .h(px(2.0))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                })
        });

        let grip_dot = || {
            div()
                .size(px(2.5))
                .rounded_full()
                .bg(theme.text_muted)
        };
        let drag_handle = div()
            .id("window-drag-handle")
            .aria_label("Move window")
            .flex_none()
            .w(px(28.0))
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
                    .child(div().flex().gap(px(2.5)).child(grip_dot()).child(grip_dot()))
                    .child(div().flex().gap(px(2.5)).child(grip_dot()).child(grip_dot()))
                    .child(div().flex().gap(px(2.5)).child(grip_dot()).child(grip_dot())),
            );

        let popover_el = match self.popover {
            PopoverMode::None => None,
            PopoverMode::Find => Some(
                div()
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
                    .child(format!(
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
                    )),
            ),
            PopoverMode::Link => Some(
                div()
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
                    .child(format!(
                        "Link URL: {}",
                        if self.popover_input.is_empty() {
                            "https://…"
                        } else {
                            &self.popover_input
                        }
                    )),
            ),
        };

        div()
            .id("scratchpad-root")
            .role(accesskit::Role::Document)
            .aria_label("Scratchpad editor")
            .key_context("Scratchpad")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .border(border_width)
            .border_color(border_color)
            .rounded(px(8.0))
            .overflow_hidden()
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            // Action bindings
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
                v.workspace.active_mut().move_line_start_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &LineEnd, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_line_end_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLineStart, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_line_start_visual(true, &layout);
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
                if v.workspace.active_mut().toggle_mark(InlineMarks::STRIKETHROUGH) {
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
                v.workspace.active_mut().toggle_block_kind(BlockKind::Heading(1));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading2, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::Heading(2));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading3, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::Heading(3));
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Paragraph, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::Paragraph);
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &BulletList, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::BulletList { indent: 0 });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &NumberedList, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::NumberedList { indent: 0 });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &Checklist, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::Checklist {
                    indent: 0,
                    checked: false,
                });
                v.on_mutated(w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleChecklistOrOpenLink, w, cx| {
                if let Some(url) = v.workspace.active().link_at_caret() {
                    let url = url.to_owned();
                    #[cfg(windows)]
                    scratchpad_platform::windows_adapter::open_url_safe(&url);
                    return;
                }
                if v.workspace.active_mut().toggle_checklist_checked() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Blockquote, w, cx| {
                v.workspace.active_mut().toggle_block_kind(BlockKind::Blockquote);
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
            .on_action(cx.listener(|v, _: &ClearSlot, w, cx| {
                if v.workspace.active_mut().clear_slot() {
                    v.on_mutated(w, cx);
                    v.set_status("Cleared — Ctrl+Z to undo", cx);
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
                let _ = v.shared.open_settings_tx.try_send(());
            }))
            .on_action(cx.listener(Self::handle_escape))
            .on_action(cx.listener(|v, _: &DismissWindow, _, cx| {
                v.dismiss_self(cx);
            }))
            .on_action(cx.listener(|v, _: &TogglePin, _, cx| {
                v.pinned = !v.pinned;
                *v.shared.pinned.lock() = v.pinned;
                let hwnd = v.shared.raw_hwnd.load(Ordering::Acquire);
                if hwnd != 0 {
                    v.shared.controller.set_always_on_top(hwnd, v.pinned);
                }
                let storage = v.shared.storage.clone();
                v.metadata.active_slot = v.workspace.active_slot_index();
                v.metadata.pinned = v.pinned;
                v.metadata.manual_window_pos = *v.shared.manual_window_pos.lock();
                v.metadata.settings = v.shared.settings.lock().clone().sanitized();
                let meta = v.metadata.clone();
                cx.background_executor()
                    .spawn(async move {
                        let mut guard = storage.lock();
                        let _ = guard.save_metadata(&meta);
                    })
                    .detach();
                v.set_status(if v.pinned { "Pinned on top" } else { "Unpinned" }, cx);
            }))
            .on_action(cx.listener(|v, _: &Slot1, w, cx| v.switch_to_slot(0, w, cx)))
            .on_action(cx.listener(|v, _: &Slot2, w, cx| v.switch_to_slot(1, w, cx)))
            .on_action(cx.listener(|v, _: &Slot3, w, cx| v.switch_to_slot(2, w, cx)))
            .on_action(cx.listener(|v, _: &Slot4, w, cx| v.switch_to_slot(3, w, cx)))
            .on_action(cx.listener(|v, _: &Slot5, w, cx| v.switch_to_slot(4, w, cx)))
            .on_action(cx.listener(|v, _: &NextSlot, w, cx| {
                let next = (v.workspace.active_slot_index() + 1) % SLOT_COUNT;
                v.switch_to_slot(next, w, cx);
            }))
            .on_action(cx.listener(|v, _: &PrevSlot, w, cx| {
                let prev = (v.workspace.active_slot_index() + SLOT_COUNT - 1) % SLOT_COUNT;
                v.switch_to_slot(prev, w, cx);
            }))
            .on_action(cx.listener(|v, _: &QuitApp, _, cx| {
                v.flush_sync_all();
                cx.quit();
            }))
            // Slim draggable app bar with heading-aware slot tabs + guaranteed grip handle
            .child(
                div()
                    .id("scratchpad-app-bar")
                    .h(px(32.0))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .bg(theme.bg)
                    .border_b_1()
                    .border_color(if is_hc {
                        theme.border_control
                    } else {
                        theme.border_idle
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
                    .child(
                        div()
                            .id("slot-tab-list")
                            .role(accesskit::Role::TabList)
                            .aria_orientation(accesskit::Orientation::Horizontal)
                            .aria_label("Scratchpad slots")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .overflow_hidden()
                            .children(slot_tabs),
                    )
                    .child(drag_handle),
            )
            // Main distraction-free writing canvas
            .child(
                div()
                    .flex_1()
                    .relative()
                    .px(px(20.0))
                    .pt(px(14.0))
                    .pb(px(6.0))
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll(cx.listener(Self::on_scroll_wheel))
                    .child(WysiwygEditorElement {
                        view: cx.entity().clone(),
                        theme,
                        typography,
                    })
                    .when_some(popover_el, |this, pill| {
                        this.child(div().absolute().top(px(8.0)).right(px(12.0)).child(pill))
                    }),
            )
            // Non-interactive micro-footer (status / word & char count only)
            .child(
                div()
                    .h(px(20.0))
                    .px(px(18.0))
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(status_text),
                    ),
            )
    }
}
