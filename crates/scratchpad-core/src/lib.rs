pub mod editor;
pub mod markdown;
pub mod model;
pub mod pointer;
pub mod workspace;

pub const MAX_DOC_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MARKDOWN_PASTE_BYTES: usize = 512 * 1024;
pub const MAX_URL_BYTES: usize = 8192;
pub const MAX_BLOCKQUOTE_DEPTH: u8 = 6;
pub const MAX_TABLE_COLS: usize = 32;
pub const MAX_LINK_REF_DEFS: usize = 4096;
pub const MAX_LINK_REF_LABEL_BYTES: usize = 256;
pub const MAX_EXPANDED_REF_LINK_BYTES: usize = 1024 * 1024;
pub const MAX_IMAGE_ALT_BYTES: usize = 1024;
pub const MAX_IMAGE_TITLE_BYTES: usize = 1024;

pub use editor::{
    ApplyLinkOutcome, EditOutcome, LineAffinity, MatchSpan, SlotDocument, VisualCaret,
    VisualLayout, is_safe_image_source, is_safe_url, normalize_link_ref_label,
};
pub use markdown::{emoji_glyph, from_markdown, to_markdown, to_plain_text};
pub use model::{
    Block, BlockKind, CalloutKind, FootnoteRef, InlineEmoji, InlineImage, InlineMarks, InlineSpan,
    MAX_LIST_INDENT, Position, Selection, TableAlign, is_valid_footnote_id, word_range_at,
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
