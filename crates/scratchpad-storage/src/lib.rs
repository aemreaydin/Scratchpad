pub mod error;
pub mod format;
pub mod fs_ops;
pub mod store;
pub mod workspace_store;

#[cfg(windows)]
pub mod win_fs;

pub use error::{StorageError, StorageResult};
pub use format::{
    MAX_DOC_BYTES, ParsedSnapshot, WalFrame, decode_wal_stream, encode_snapshot, encode_wal_frame,
    parse_snapshot,
};
pub use store::{CommitStats, DurableDocStore, RecoveryReport, StoreConfig};
pub use workspace_store::{
    AppMetadata, AppSettings, DEFAULT_CONTENT_MAX_WIDTH, DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE,
    DEFAULT_FONT_WEIGHT, MAX_CONTENT_MAX_WIDTH, MAX_FONT_SIZE, MAX_FONT_WEIGHT,
    MIN_CONTENT_MAX_WIDTH, MIN_FONT_SIZE, MIN_FONT_WEIGHT, SETTINGS_SCHEMA_VERSION,
    SavedWindowPos, StorageBackend, ThemeId, WORKSPACE_SLOTS, WindowCorner, WorkspaceStorage,
    default_storage_dir,
};
