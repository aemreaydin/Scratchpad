pub mod editor;
pub mod markdown;
pub mod model;
pub mod pointer;
pub mod workspace;

pub const MAX_DOC_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MARKDOWN_PASTE_BYTES: usize = 512 * 1024;
pub const MAX_URL_BYTES: usize = 8192;

pub use editor::{
    ApplyLinkOutcome, EditOutcome, LineAffinity, MatchSpan, SlotDocument, VisualCaret, VisualLayout,
};
pub use markdown::{from_markdown, to_markdown, to_plain_text};
pub use model::{
    Block, BlockKind, FootnoteRef, InlineMarks, InlineSpan, Position, Selection,
    is_valid_footnote_id, word_range_at,
};
pub use pointer::{
    AnchorSeed, CancelReason, ClickRecord, DragSession, EditorCursor, EditorHitRegion,
    PointerDownInput, PointerEffects, PointerGestureMachine, PointerState, PointerTarget,
    SelectGranularity, WindowDragAction,
};
pub use workspace::{
    CloseTabOutcome, DEFAULT_NEW_TAB_TITLE, TabEntry, TabId, WorkspaceState, derive_tab_title,
    derive_tab_title_truncated, truncate_title_graphemes,
};
