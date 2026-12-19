pub mod editor;
pub mod markdown;
pub mod model;
pub mod workspace;

pub use editor::{EditOutcome, LineAffinity, MatchSpan, SlotDocument, VisualCaret, VisualLayout};
pub use markdown::{from_markdown, to_markdown, to_plain_text};
pub use model::{Block, BlockKind, InlineMarks, InlineSpan, Position, Selection};
pub use workspace::{
    SLOT_COUNT, WorkspaceState, derive_slot_title, derive_slot_title_truncated,
};
