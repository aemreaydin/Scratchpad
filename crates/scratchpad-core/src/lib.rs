pub mod editor;
pub mod markdown;
pub mod model;
pub mod workspace;

pub use editor::{EditOutcome, MatchSpan, SlotDocument};
pub use markdown::{from_markdown, to_markdown, to_plain_text};
pub use model::{Block, BlockKind, InlineMarks, InlineSpan, Position, Selection};
pub use workspace::{SLOT_COUNT, WorkspaceState};
