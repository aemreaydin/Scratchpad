use crate::editor_element::{
    EditorLayoutSnapshot, EditorTypography, WysiwygEditorElement, link_modifier_held,
};
use crate::settings_view::SettingsSection;
use crate::syntax::HighlightCache;
use crate::theme::{ScratchpadSpacing, Theme};
use async_channel::Sender;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollDelta,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, UTF16Selection, Window, accesskit, actions, div,
    prelude::FluentBuilder as _, px, rems,
};
use parking_lot::Mutex;
use scratchpad_core::{
    ApplyLinkOutcome, BlockKind, CancelReason, InlineMarks, LineAffinity, MatchSpan,
    PointerDownInput, PointerEffects, PointerGestureMachine, PointerTarget, Position, TabId,
    WindowDragAction, WorkspaceState,
};
use scratchpad_platform::{
    APP_BAR_GAP_LOGICAL, APP_BAR_GROUP_GAP_LOGICAL, DRAG_BAR_HEIGHT_LOGICAL,
    DRAG_GRIP_WIDTH_LOGICAL, EDITOR_PAD_BOTTOM_LOGICAL, EDITOR_PAD_TOP_LOGICAL, LogicalSize,
    MICRO_FOOTER_HEIGHT_LOGICAL, WindowController,
};
use scratchpad_storage::{AppMetadata, AppSettings, SavedWindowPos, StorageBackend, WindowCorner};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub fn primary_mod_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

pub fn alt_mod_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Option"
    } else {
        "Alt"
    }
}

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
        JumpBackFootnote,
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
    let bindings = [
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
        KeyBinding::new("cmd-[", JumpBackFootnote, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-.", Blockquote, Some("Scratchpad")),
        KeyBinding::new("tab", Indent, Some("Scratchpad")),
        KeyBinding::new("shift-tab", Outdent, Some("Scratchpad")),
        KeyBinding::new("alt-up", MoveLineUp, Some("Scratchpad")),
        KeyBinding::new("alt-down", MoveLineDown, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-k", DeleteLine, Some("Scratchpad")),
        KeyBinding::new("cmd-z", Undo, Some("Scratchpad")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Scratchpad")),
        KeyBinding::new("cmd-y", Redo, Some("Scratchpad")),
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
    ];
    #[cfg(not(target_os = "macos"))]
    let bindings = [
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
        KeyBinding::new("ctrl-[", JumpBackFootnote, Some("Scratchpad")),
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
    ];
    cx.bind_keys(bindings);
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
    pub meta_save_gen: AtomicU64,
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
            last_run_version: self.last_run_version.lock().clone(),
            pending_update_handoff: None,
            pending_update_notice_version: self.pending_update_notice.lock().clone(),
            settings: self.settings.lock().clone().sanitized(),
        }
        .sanitized()
    }

    pub fn save_metadata_ordered(&self, meta: &AppMetadata, save_gen: u64) {
        let mut guard = self.storage.lock();
        if self.meta_save_gen.load(Ordering::Acquire) == save_gen {
            let _ = guard.save_metadata(meta);
        }
    }

    pub fn next_meta_save_gen(&self) -> u64 {
        self.meta_save_gen.fetch_add(1, Ordering::AcqRel) + 1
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
    pub hotkey_error: Option<String>,
    pub setup_banner_dismissed: bool,
    pub pinned: bool,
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

    pub fn has_open_popover(&self) -> bool {
        self.popover != PopoverMode::None
    }

    fn open_popover(
        &mut self,
        mode: PopoverMode,
        initial: String,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = mode;
        self.find_matches.clear();
        self.active_find_index = 0;
        self.popover_input_state.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial, window, cx);
            if mode == PopoverMode::RenameTab {
                input.select_all(window, cx);
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = PopoverMode::None;
        self.find_matches.clear();
        self.active_find_index = 0;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn commit_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_value = self.popover_input_state.read(cx).value().to_string();
        match self.popover {
            PopoverMode::Find => {
                self.recompute_find_matches(&current_value);
                if !self.find_matches.is_empty() {
                    self.active_find_index = (self.active_find_index + 1) % self.find_matches.len();
                    self.jump_to_active_find(window, cx);
                }
            }
            PopoverMode::Link => {
                let url = current_value.trim().to_owned();
                self.close_popover(window, cx);
                match self.workspace.active_mut().apply_link_checked(&url) {
                    ApplyLinkOutcome::Applied => self.on_mutated(window, cx),
                    ApplyLinkOutcome::InvalidUrl => {
                        self.set_status("Use an http://, https://, or mailto: link.", cx);
                    }
                    ApplyLinkOutcome::NotAllowedInContext => {
                        self.set_status(
                            "Links can't be added inside code or horizontal rules.",
                            cx,
                        );
                    }
                    ApplyLinkOutcome::LimitExceeded => {
                        self.set_status("Tab reached the 16 MB limit.", cx);
                    }
                }
            }
            PopoverMode::RenameTab => {
                self.close_popover(window, cx);
                self.commit_rename_tab(&current_value, cx);
            }
            PopoverMode::None => {}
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
        self.status_pill = Some((msg.into(), Instant::now()));
        cx.notify();
        let clear_after = duration.saturating_sub(Duration::from_millis(100));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |view, cx| {
                if let Some((_, ts)) = view.status_pill
                    && ts.elapsed() >= clear_after
                {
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
        if let Some(target_id) = tab_id
            && let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
                self.workspace
                    .tab(i)
                    .is_some_and(|t| t.id.as_str() == target_id)
            })
        {
            self.workspace.switch_tab(ix);
        }
        if let (Some(cursor), Some(anchor)) = (cursor_utf16, anchor_utf16) {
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
        let snapshot = self.workspace.active().to_markdown();
        let storage = self.shared.storage.clone();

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
            let storage_bg = storage.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = storage_bg.lock();
                    guard.commit_tab(&tab_id, &snapshot)
                })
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

    fn recompute_find_matches(&mut self, query: &str) {
        self.find_matches = self.workspace.active().find_matches(query);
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

    fn switch_to_tab_by_id(&mut self, id: &TabId, window: &Window, cx: &mut Context<Self>) {
        if let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
            self.workspace
                .tab(i)
                .is_some_and(|t| t.id.as_str() == id.as_str())
        }) {
            self.switch_to_tab(ix, window, cx);
        }
    }

    fn switch_to_tab(&mut self, ix: usize, window: &Window, cx: &mut Context<Self>) {
        if ix >= self.workspace.tab_count() {
            return;
        }
        self.cancel_pointer_gesture(CancelReason::TabChange);
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let old_id = self.workspace.active_tab_id().as_str().to_owned();
        let old_md = self.workspace.active().to_markdown();
        if self.workspace.switch_tab(ix) {
            self.scroll_y = 0.0;
            self.last_footnote_origin = None;
            self.popover = PopoverMode::None;
            self.find_matches.clear();
            let new_id = self.workspace.active_tab_id().as_str().to_owned();
            let storage = self.shared.storage.clone();
            *self.shared.active_tab_id.lock() = new_id.clone();
            self.metadata = self.shared.snapshot_metadata();
            let meta = self.metadata.clone();
            let save_gen = self.shared.next_meta_save_gen();
            let shared = self.shared.clone();
            cx.background_executor()
                .spawn(async move {
                    {
                        let mut guard = storage.lock();
                        let _ = guard.commit_tab(&old_id, &old_md);
                        let _ = guard.set_active_tab(&new_id);
                    }
                    shared.save_metadata_ordered(&meta, save_gen);
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(ix);
            self.set_status(self.workspace.tab_title(ix), cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn create_new_tab(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.cancel_pointer_gesture(CancelReason::TabChange);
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
                if let Some(new_ix) =
                    self.workspace
                        .create_tab(TabId(new_rec.id), new_rec.title, "", true)
                {
                    self.scroll_y = 0.0;
                    self.last_footnote_origin = None;
                    self.popover = PopoverMode::None;
                    self.find_matches.clear();
                    self.persist_metadata_bg(cx);
                    self.tab_strip_scroll.scroll_to_item(new_ix);
                    window.notify_text_input_changed(&self.focus_handle);
                    cx.notify();
                }
            }
            Err(err) => {
                self.set_status(format!("Couldn't create tab: {err}"), cx);
            }
        }
    }

    fn close_tab_by_id(&mut self, id: &TabId, window: &Window, cx: &mut Context<Self>) {
        if let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
            self.workspace
                .tab(i)
                .is_some_and(|t| t.id.as_str() == id.as_str())
        }) {
            self.close_tab_at(ix, window, cx);
        }
    }

    fn close_tab_at(&mut self, ix: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(entry) = self.workspace.tab(ix) else {
            return;
        };
        let closing_id = entry.id.as_str().to_owned();
        self.cancel_pointer_gesture(CancelReason::TabChange);
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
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
                if self.workspace.close_tab(ix, repl_id).is_some() {
                    self.scroll_y = 0.0;
                    self.last_footnote_origin = None;
                    self.popover = PopoverMode::None;
                    self.find_matches.clear();
                    self.persist_metadata_bg(cx);
                    let active_ix = self.workspace.active_tab_index();
                    self.tab_strip_scroll.scroll_to_item(active_ix);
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
            self.tab_manifest_dirty = true;
            let ordered: Vec<String> = self
                .workspace
                .ordered_ids()
                .into_iter()
                .map(|id| id.0)
                .collect();
            let active_id = self.workspace.active_tab_id().as_str().to_owned();
            let storage = self.shared.storage.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = storage.lock();
                    let _ = guard.reorder_tabs(&ordered, &active_id);
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(to);
            cx.notify();
        }
    }

    fn commit_rename_tab(&mut self, raw: &str, cx: &mut Context<Self>) {
        let ix = self.workspace.active_tab_index();
        let title_opt = (!raw.trim().is_empty()).then(|| raw.trim().to_owned());
        self.workspace.rename_tab(ix, title_opt.clone());
        self.tab_manifest_dirty = true;
        let id = self.workspace.active_tab_id().as_str().to_owned();
        let storage = self.shared.storage.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = storage.lock();
                let _ = guard.rename_tab(&id, title_opt);
            })
            .detach();
        self.set_status(self.workspace.tab_title(ix), cx);
        cx.notify();
    }

    // --- Window drag & pointer gesture handlers ---

    fn build_pointer_target(&self, pt: Point<Pixels>, ctrl_held: bool) -> PointerTarget {
        let doc = self.workspace.active();
        let (region, pos, affinity) = self.last_layout.classify_point(
            pt,
            ctrl_held,
            |p| doc.footnote_ref_at(p).is_some(),
            |p| {
                doc.blocks()
                    .get(p.block)
                    .is_some_and(|b| b.link_at(p.offset).is_some())
            },
        );
        let word_range = doc.word_range_at(pos);
        let line_range = doc.block_range(pos.block);
        let doc_range = doc.doc_range();
        PointerTarget {
            region,
            pos,
            affinity,
            word_range,
            line_range,
            doc_range,
        }
    }

    fn jump_to_footnote(
        &mut self,
        id: &str,
        origin: Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(def_block) = self.workspace.active().find_footnote_def(id) {
            self.last_footnote_origin = Some(origin);
            self.workspace
                .active_mut()
                .set_cursor(Position::new(def_block, 0), false);
            self.pending_scroll_to_caret = true;
            self.on_selection_changed(window, cx);
        } else {
            self.set_status(format!("Footnote [{id}] not found"), cx);
        }
    }

    fn auto_scroll_dir_for(&self, pt: Point<Pixels>) -> i8 {
        let cb = self.last_layout.canvas_bounds;
        if cb.size.height <= px(0.0) {
            return 0;
        }
        if pt.y < cb.top() {
            -1
        } else if pt.y > cb.bottom() {
            1
        } else {
            0
        }
    }

    pub fn cancel_pointer_gesture(&mut self, reason: CancelReason) {
        if matches!(
            reason,
            CancelReason::Blur | CancelReason::TabChange | CancelReason::DocMutated
        ) {
            self.hovered_link_url = None;
        }
        let effects = self.gesture.cancel(reason);
        if let Some(WindowDragAction::End) = effects.window_drag {
            self.finish_window_drag();
        }
    }

    fn sync_double_click_params(&mut self, window: &Window) {
        let dpi = (window.scale_factor().max(0.5) * 96.0).round() as u32;
        let m = scratchpad_platform::current::double_click_metrics_for_dpi(dpi);
        self.gesture
            .set_double_click_params(m.interval_ms as u64, m.width_px, m.height_px);
    }

    fn apply_pointer_effects(
        &mut self,
        effects: PointerEffects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(action) = effects.window_drag {
            match action {
                WindowDragAction::Move {
                    grab_frac_x,
                    grab_offset_y_logical,
                } => {
                    *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragMove {
                        grab_frac_x,
                        grab_offset_y_logical,
                    });
                    let _ = self.shared.pos_wake_tx.try_send(());
                }
                WindowDragAction::End => {
                    self.finish_window_drag();
                }
            }
        }
        if let Some(block_idx) = effects.toggle_checkbox {
            let had_marked = self.workspace.active().marked_range().is_some();
            if self
                .workspace
                .active_mut()
                .toggle_checklist_at_block(block_idx)
            {
                if self.popover == PopoverMode::Find {
                    let query = self.popover_input_state.read(cx).value().to_string();
                    self.recompute_find_matches(&query);
                }
                self.schedule_debounced_save(cx);
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            } else if had_marked {
                window.notify_text_input_changed(&self.focus_handle);
            }
            return;
        }
        if let Some(block_idx) = effects.open_footnote {
            let ref_info = {
                let target = self.build_pointer_target(self.last_pointer_pt, true);
                let doc = self.workspace.active();
                doc.blocks()
                    .get(block_idx)
                    .and_then(|b| b.footnote_ref_at(target.pos.offset).map(str::to_owned))
                    .map(|id| (id, target.pos))
            };
            if let Some((id, origin)) = ref_info {
                self.jump_to_footnote(&id, origin, window, cx);
            }
            return;
        }
        if let Some(block_idx) = effects.open_link {
            let url_opt = {
                let target = self.build_pointer_target(self.last_pointer_pt, true);
                let doc = self.workspace.active();
                doc.blocks()
                    .get(block_idx)
                    .and_then(|b| b.link_at(target.pos.offset).map(str::to_owned))
            };
            if let Some(url) = url_opt {
                scratchpad_platform::current::open_url_safe(&url);
            }
            return;
        }
        if let Some((anchor, head, affinity)) = effects.selection {
            let had_marked = self.workspace.active().marked_range().is_some();
            self.workspace
                .active_mut()
                .set_selection_range(anchor, head, affinity);
            if had_marked {
                window.notify_text_input_changed(&self.focus_handle);
            }
            self.on_selection_changed(window, cx);
        }
        if effects.auto_scroll_dir != 0 && self.gesture.is_selecting() && !self.auto_scroll_active {
            self.auto_scroll_active = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(32))
                        .await;
                    let keep_going = this
                        .update_in(cx, |view, window, cx| {
                            if !view.gesture.is_selecting() {
                                view.auto_scroll_active = false;
                                return false;
                            }
                            let dir = view.gesture.auto_scroll_dir();
                            if dir == 0 {
                                view.auto_scroll_active = false;
                                return false;
                            }
                            let max_scroll = view.last_layout.max_scroll();
                            let next = (view.scroll_y + dir as f32 * 18.0).clamp(0.0, max_scroll);
                            if (next - view.scroll_y).abs() > 0.5 {
                                view.scroll_y = next;
                                let pt = view.last_pointer_pt;
                                let target = view.build_pointer_target(pt, view.last_ctrl_held);
                                let eff = view.gesture.pointer_move(target, true, dir);
                                view.apply_pointer_effects(eff, window, cx);
                                cx.notify();
                                true
                            } else {
                                view.auto_scroll_active = false;
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }
    }
    fn on_start_window_drag(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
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
        let coord_scale = scratchpad_platform::current::window_coord_scale(window.scale_factor());
        let w = rect.width.max(1) as f32;
        let grab_frac_x = ((cx_px - rect.x) as f32 / w).clamp(0.0, 1.0);
        let grab_offset_y_logical = ((cy_px - rect.y).max(0) as f32) / coord_scale;
        self.gesture
            .start_window_drag(grab_frac_x, grab_offset_y_logical);
        self.shared.is_dragging.store(true, Ordering::Release);
    }

    pub fn handle_global_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link_mod = link_modifier_held(&event.modifiers);
        let ctrl_changed = self.last_ctrl_held != link_mod;
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let next_hover = {
            let doc = self.workspace.active();
            self.last_layout.link_at_point(event.position, |p| {
                doc.blocks().get(p.block).and_then(|b| b.link_at(p.offset))
            })
        };
        let hover_changed = self.hovered_link_url.as_deref() != next_hover;
        if hover_changed {
            self.hovered_link_url = next_hover.map(str::to_owned);
        }
        if self.gesture.is_idle() {
            if ctrl_changed || hover_changed {
                cx.notify();
            }
            return;
        }
        let left_pressed = event.pressed_button == Some(MouseButton::Left);
        let dir = if self.gesture.is_selecting() {
            self.auto_scroll_dir_for(event.position)
        } else {
            0
        };
        let target = self.build_pointer_target(event.position, link_mod);
        let effects = self.gesture.pointer_move(target, left_pressed, dir);
        self.apply_pointer_effects(effects, window, cx);
    }

    pub fn handle_global_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left || self.gesture.is_idle() {
            return;
        }
        let link_mod = link_modifier_held(&event.modifiers);
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let target = self.build_pointer_target(event.position, link_mod);
        let effects = self.gesture.pointer_up(target.region);
        self.apply_pointer_effects(effects, window, cx);
    }

    fn finish_window_drag(&mut self) {
        self.shared.is_dragging.store(false, Ordering::Release);
        *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragEnd);
        let _ = self.shared.pos_wake_tx.try_send(());
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.sync_double_click_params(window);
        let link_mod = link_modifier_held(&event.modifiers);
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let target = self.build_pointer_target(event.position, link_mod);
        let scale = window.scale_factor().max(0.5);
        let x_px = (f32::from(event.position.x) * scale).round() as i32;
        let y_px = (f32::from(event.position.y) * scale).round() as i32;
        let now_ms = self.gesture_epoch.elapsed().as_millis() as u64;
        let current_anchor = self.workspace.active().selection().anchor;
        let effects = self.gesture.pointer_down(PointerDownInput {
            target,
            shift: event.modifiers.shift,
            ctrl: link_mod,
            current_anchor,
            x: x_px,
            y: y_px,
            now_ms,
        });
        self.apply_pointer_effects(effects, window, cx);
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

    fn handle_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            return;
        }
        if self.workspace.active_mut().backspace().mutated {
            self.on_mutated(window, cx);
        }
    }

    fn handle_edit_outcome(
        &mut self,
        outcome: scratchpad_core::EditOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if outcome.mutated {
            self.on_mutated(window, cx);
        } else if outcome.limit_exceeded {
            self.set_status("Tab reached the 16 MB limit.", cx);
        }
    }

    fn handle_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            self.commit_popover(window, cx);
            return;
        }
        let outcome = self.workspace.active_mut().insert_newline();
        self.handle_edit_outcome(outcome, window, cx);
    }

    fn handle_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gesture.is_idle() {
            self.cancel_pointer_gesture(CancelReason::Escape);
            cx.notify();
            return;
        }
        if self.has_open_popover() {
            self.close_popover(window, cx);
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
            return;
        }
        let outcome = self.workspace.active_mut().paste_plain_text(&text);
        self.handle_edit_outcome(outcome, window, cx);
    }

    fn handle_paste_raw(&mut self, _: &PasteRaw, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.has_open_popover() {
            return;
        }
        let outcome = self.workspace.active_mut().paste_raw_text(&text);
        self.handle_edit_outcome(outcome, window, cx);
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

    fn render_popover(
        &self,
        border_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (id, icon, aria_label, suffix_text) = match self.popover {
            PopoverMode::None => return None,
            PopoverMode::Find => {
                let total = self.find_matches.len();
                let cur = if total == 0 {
                    0
                } else {
                    self.active_find_index + 1
                };
                (
                    "popover-find",
                    gpui_kit::assets::IconName::Search,
                    "Find in tab",
                    Some(format!("{cur}/{total}")),
                )
            }
            PopoverMode::Link => (
                "popover-link",
                gpui_kit::assets::IconName::Link,
                "Link URL",
                None,
            ),
            PopoverMode::RenameTab => (
                "popover-rename-tab",
                gpui_kit::assets::IconName::Pencil,
                "Rename tab",
                None,
            ),
        };

        let close_btn = Button::new("popover-close-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip("Close (Esc)")
            .accessibility_label("Close")
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_popover(window, cx);
            }));

        Some(
            h_flex()
                .id(id)
                .test_support()
                .key_context("ScratchpadPopover")
                .on_action(cx.listener(Self::handle_escape))
                .max_w_full()
                .min_w_0()
                .w(rems(18.0))
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .bg(cx.theme().popover)
                .border(border_width)
                .border_color(cx.theme().ring)
                .rounded(cx.theme().radius)
                .shadow_sm()
                .child(
                    Input::new(&self.popover_input_state)
                        .id("popover-input")
                        .xsmall()
                        .appearance(false)
                        .prefix(
                            Icon::new(icon)
                                .xsmall()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .aria_label(aria_label)
                        .flex_1()
                        .min_w_0(),
                )
                .when_some(suffix_text, |el, count| {
                    el.child(
                        div()
                            .id("find-match-count")
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(count),
                    )
                })
                .child(close_btn),
        )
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
            return;
        }
        let outcome = self
            .workspace
            .active_mut()
            .replace_global_utf16_range(range_utf16, new_text);
        self.handle_edit_outcome(outcome, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            return;
        }
        let outcome = self
            .workspace
            .active_mut()
            .replace_and_mark_global_utf16_range(range_utf16, new_text, new_selected_range_utf16);
        self.handle_edit_outcome(outcome, window, cx);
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

        let popover_focused = self.has_open_popover()
            && self
                .popover_input_state
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let is_focused = self.focus_handle.contains_focused(window, cx) || popover_focused;
        let is_hc = self.high_contrast || self.theme.id.is_high_contrast();
        let border_color = if is_focused {
            cx.theme().ring
        } else {
            cx.theme().border
        };
        let border_width = if is_hc { px(2.0) } else { px(1.0) };
        let corner_radius = scratchpad_platform::current::window_corner_radius(
            self.shared.raw_hwnd.load(Ordering::Acquire),
        );
        let typography = EditorTypography::from(&self.metadata.settings);
        let spacing = self.spacing;
        let mod_label = primary_mod_label();

        let active_ix = self.workspace.active_tab_index();
        let tab_count = self.workspace.tab_count();
        let pinned = self.pinned;
        let show_pinned_pill = pinned
            && self.hovered_link_url.is_none()
            && self.workspace.active().link_at_caret().is_none()
            && self.status_pill.is_none();
        let status_text = self.effective_footer_text();

        let mut tab_bar = TabBar::new("workspace-tab-list")
            .underline()
            .xsmall()
            .selected_index(active_ix)
            .track_scroll(&self.tab_strip_scroll)
            .flex_initial()
            .min_w_0()
            .h_full()
            .max_width(rems(8.5).to_pixels(window.rem_size()));

        for ix in 0..tab_count {
            let is_active = ix == active_ix;
            let tab_id = self
                .workspace
                .tab(ix)
                .map(|t| t.id.clone())
                .unwrap_or_else(|| TabId::from_seq(ix as u64 + 1));
            let tab_id_click = tab_id.clone();
            let tab_id_close = tab_id.clone();
            let full_title = self.workspace.tab_title(ix);
            let tab_label = self.workspace.tab_label(ix, 24);
            let occupied = self.workspace.tab_occupied(ix);
            let a11y_label = if occupied {
                full_title.clone()
            } else {
                format!("{full_title}, empty")
            };
            let ent_click = cx.entity().clone();
            let ent_close = cx.entity().clone();

            let mut tab = Tab::new().label(tab_label).aria_label(a11y_label).on_click(
                move |event, window, cx| {
                    ent_click.update(cx, |view, cx| {
                        if event.click_count() >= 2
                            && view.workspace.active_tab_id().as_str() == tab_id_click.as_str()
                        {
                            let cur_ix = view.workspace.active_tab_index();
                            let initial = view
                                .workspace
                                .custom_title(cur_ix)
                                .map(str::to_owned)
                                .unwrap_or_else(|| view.workspace.tab_title(cur_ix));
                            view.open_popover(
                                PopoverMode::RenameTab,
                                initial,
                                "Blank uses heading",
                                window,
                                cx,
                            );
                        } else {
                            view.switch_to_tab_by_id(&tab_id_click, window, cx);
                        }
                    });
                },
            );

            if is_active && tab_count > 1 {
                let close_id = SharedString::from(format!("close-tab-{}", tab_id_close.as_str()));
                let close_btn = Button::new(close_id)
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(format!("Close {full_title}"))
                    .tooltip(format!("Close tab ({mod_label}+Shift+W)"))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        ent_close.update(cx, |view, cx| {
                            view.close_tab_by_id(&tab_id_close, window, cx);
                        });
                    });
                tab = tab.suffix(close_btn);
            }
            tab_bar = tab_bar.child(tab);
        }

        let new_tab_btn = Button::new("new-tab-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .accessibility_label("New tab")
            .tooltip(format!("New tab ({mod_label}+T)"))
            .on_click(cx.listener(|view, _, window, cx| {
                view.create_new_tab(window, cx);
            }));

        let settings_btn = Button::new("settings-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Settings)
            .accessibility_label("Settings")
            .tooltip(format!("Settings… ({mod_label}+,)"))
            .on_click(cx.listener(|view, _, _, _| {
                let _ = view.shared.open_settings_tx.try_send(None);
            }));

        let grip_dot = || {
            div()
                .size(px(2.5))
                .rounded_full()
                .bg(cx.theme().muted_foreground)
        };
        let drag_handle = div()
            .id("window-drag-handle")
            .aria_label("Move window")
            .flex_none()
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

        let popover_el = self.render_popover(border_width, cx);

        div()
            .id("scratchpad-root")
            .test_support()
            .role(accesskit::Role::Document)
            .aria_label("Scratchpad editor")
            .key_context("Scratchpad")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .overflow_hidden()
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
                let outcome = v.workspace.active_mut().insert_soft_break();
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_word_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_word_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveUp, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveDown, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_down_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_word_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_word_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectUp, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectDown, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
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
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::BOLD);
                if outcome.mutated {
                    v.on_mutated(w, cx);
                } else if outcome.limit_exceeded {
                    v.set_status("Tab reached the 16 MB limit.", cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleItalic, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::ITALIC);
                if outcome.mutated {
                    v.on_mutated(w, cx);
                } else if outcome.limit_exceeded {
                    v.set_status("Tab reached the 16 MB limit.", cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleStrike, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::STRIKETHROUGH);
                if outcome.mutated {
                    v.on_mutated(w, cx);
                } else if outcome.limit_exceeded {
                    v.set_status("Tab reached the 16 MB limit.", cx);
                } else {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|v, _: &ToggleCode, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::CODE);
                if outcome.mutated {
                    v.on_mutated(w, cx);
                } else if outcome.limit_exceeded {
                    v.set_status("Tab reached the 16 MB limit.", cx);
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
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(1));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading2, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(2));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading3, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(3));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Paragraph, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Paragraph);
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &BulletList, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::BulletList { indent: 0 });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &NumberedList, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::NumberedList { indent: 0 });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Checklist, w, cx| {
                let outcome =
                    v.workspace
                        .active_mut()
                        .toggle_block_kind_checked(BlockKind::Checklist {
                            indent: 0,
                            checked: false,
                        });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleChecklistOrOpenLink, w, cx| {
                if let Some(id) = v.workspace.active().footnote_ref_at_caret() {
                    let id = id.to_owned();
                    let origin = v.workspace.active().selection().head;
                    v.jump_to_footnote(&id, origin, w, cx);
                    return;
                }
                if let Some(url) = v.workspace.active().link_at_caret() {
                    let url = url.to_owned();
                    scratchpad_platform::current::open_url_safe(&url);
                    return;
                }
                if v.workspace.active_mut().toggle_checklist_checked() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &JumpBackFootnote, w, cx| {
                if let Some(origin) = v.last_footnote_origin.take() {
                    v.workspace.active_mut().set_cursor(origin, false);
                    v.pending_scroll_to_caret = true;
                    v.on_selection_changed(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Blockquote, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Blockquote);
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleCodeBlock, w, cx| {
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::CodeBlock { language: None });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Indent, w, cx| {
                let outcome = v.workspace.active_mut().indent_checked();
                v.handle_edit_outcome(outcome, w, cx);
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
                v.cancel_pointer_gesture(CancelReason::DocMutated);
                if v.workspace.active_mut().undo() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Redo, w, cx| {
                v.cancel_pointer_gesture(CancelReason::DocMutated);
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
            .on_action(cx.listener(move |v, _: &ClearTab, w, cx| {
                if v.workspace.active_mut().clear_slot() {
                    v.last_footnote_origin = None;
                    v.on_mutated(w, cx);
                    v.set_status(format!("Cleared — {mod_label}+Z to undo"), cx);
                }
            }))
            .on_action(cx.listener(|v, _: &OpenFind, w, cx| {
                v.open_popover(PopoverMode::Find, String::new(), "Find in tab…", w, cx);
            }))
            .on_action(cx.listener(|v, _: &OpenLinkPill, w, cx| {
                let initial = v
                    .workspace
                    .active()
                    .link_at_caret()
                    .unwrap_or("")
                    .to_owned();
                v.open_popover(PopoverMode::Link, initial, "https://…", w, cx);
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
                let ix = v.workspace.active_tab_index();
                v.close_tab_at(ix, w, cx);
            }))
            .on_action(cx.listener(|v, _: &RenameTab, w, cx| {
                let ix = v.workspace.active_tab_index();
                let initial = v
                    .workspace
                    .custom_title(ix)
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.workspace.tab_title(ix));
                v.open_popover(PopoverMode::RenameTab, initial, "Blank uses heading", w, cx);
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
            // Slim draggable app bar with gpui_kit::component TabBar, + and Settings buttons, drag grip.
            .child(
                h_flex()
                    .id("scratchpad-app-bar")
                    .h(px(DRAG_BAR_HEIGHT_LOGICAL))
                    .w_full()
                    .items_center()
                    .bg(cx.theme().background)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
                    .child(
                        div()
                            .flex_none()
                            .w(px(spacing.app_bar_pad_x))
                            .h_full()
                            .border_b_1()
                            .border_color(cx.theme().border),
                    )
                    .child(tab_bar)
                    .child(
                        h_flex()
                            .flex_grow(1.0)
                            .flex_shrink_0()
                            .h_full()
                            .items_center()
                            .justify_between()
                            .pl(px(APP_BAR_GAP_LOGICAL))
                            .pr(px(spacing.app_bar_pad_x))
                            .gap(px(APP_BAR_GROUP_GAP_LOGICAL))
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(new_tab_btn)
                            .child(
                                h_flex()
                                    .flex_none()
                                    .h_full()
                                    .items_center()
                                    .gap(px(APP_BAR_GAP_LOGICAL))
                                    .child(settings_btn)
                                    .child(drag_handle),
                            ),
                    ),
            )
            // Non-blocking setup/conflict banner when global shortcut needs attention
            .when_some(
                (!self.setup_banner_dismissed)
                    .then(|| self.hotkey_error.clone())
                    .flatten(),
                |this, err| {
                    let ent_fix = cx.entity().clone();
                    let ent_dismiss = ent_fix.clone();
                    this.child(
                        h_flex()
                            .id("setup-attention-banner")
                            .role(accesskit::Role::Alert)
                            .w_full()
                            .px_3()
                            .py(px(6.0))
                            .bg(cx.theme().popover)
                            .border_b_1()
                            .border_color(cx.theme().danger)
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(cx.theme().danger)
                                    .child(err),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("setup-banner-fix-btn")
                                            .primary()
                                            .xsmall()
                                            .label("Fix setup")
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
                                            }),
                                    )
                                    .child(
                                        Button::new("setup-banner-dismiss-btn")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Close)
                                            .accessibility_label("Dismiss notice")
                                            .on_click(move |_, _, cx| {
                                                ent_dismiss.update(cx, |v, cx| {
                                                    v.setup_banner_dismissed = true;
                                                    cx.notify();
                                                });
                                            }),
                                    ),
                            ),
                    )
                },
            )
            // Main distraction-free writing canvas (custom Element preserving flat-block WYSIWYG + IME).
            .child(
                div()
                    .id("scratchpad-editor-canvas")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .px(px(spacing.editor_pad_x))
                    .pt(px(EDITOR_PAD_TOP_LOGICAL))
                    .pb(px(EDITOR_PAD_BOTTOM_LOGICAL))
                    .overflow_hidden()
                    .cursor_text()
                    .on_hover(cx.listener(|v, hovered, _, cx| {
                        if !hovered && v.hovered_link_url.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_scroll(cx.listener(Self::on_scroll_wheel))
                    .child(WysiwygEditorElement {
                        view: cx.entity().clone(),
                        theme: self.theme.clone(),
                        typography,
                    })
                    .when_some(popover_el, |this, pill| {
                        this.child(
                            div()
                                .absolute()
                                .top_2()
                                .left_3()
                                .right_3()
                                .flex()
                                .justify_end()
                                .child(pill),
                        )
                    }),
            )
            // Slim 22 px micro-footer (clickable Unpin badge when pinned + word & char count)
            .child(
                h_flex()
                    .id("scratchpad-footer")
                    .role(accesskit::Role::Status)
                    .h(px(MICRO_FOOTER_HEIGHT_LOGICAL))
                    .w_full()
                    .min_w_0()
                    .px(px(spacing.footer_pad_x))
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .when(show_pinned_pill, |this| {
                        let ent_unpin = cx.entity().clone();
                        this.child(
                            Button::new("footer-unpin-btn")
                                .ghost()
                                .xsmall()
                                .label("Pinned ×")
                                .accessibility_label("Unpin window")
                                .on_click(move |_, _, cx| {
                                    ent_unpin.update(cx, |v, cx| v.toggle_pin(cx));
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("scratchpad-status-text")
                            .test_support()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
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
