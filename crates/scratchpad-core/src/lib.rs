pub mod editor;
pub mod markdown;
pub mod model;
pub mod workspace;

pub use editor::{EditOutcome, LineAffinity, MatchSpan, SlotDocument, VisualCaret, VisualLayout};
pub use markdown::{from_markdown, to_markdown, to_plain_text};
pub use model::{Block, BlockKind, InlineMarks, InlineSpan, Position, Selection};
pub use workspace::{
    CloseTabOutcome, DEFAULT_NEW_TAB_TITLE, TabEntry, TabId, WorkspaceState, derive_tab_title,
    derive_tab_title_truncated, truncate_title_graphemes,
};
