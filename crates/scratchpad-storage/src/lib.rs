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
pub use fs_ops::{
    IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_MASK, PathCloudState,
    REPARSE_TAG_NAME_SURROGATE_BIT, inspect_cloud_path, is_microsoft_cloud_placeholder_tag,
    set_thread_no_dataless_materialization,
};
pub use store::{CommitStats, DurableDocStore, RecoveryReport, StoreConfig};
pub use workspace_store::{
    AppMetadata, AppSettings, CUSTOM_THEME_PREFIX, DEFAULT_CONTENT_MAX_WIDTH, DEFAULT_FONT_FAMILY,
    DEFAULT_FONT_SIZE, DEFAULT_FONT_WEIGHT, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH,
    LEGACY_SLOT_COUNT, MANIFEST_SCHEMA_VERSION, MAX_CONTENT_MAX_WIDTH, MAX_FONT_SIZE,
    MAX_FONT_WEIGHT, MAX_WINDOW_DIMENSION, MIN_CONTENT_MAX_WIDTH, MIN_FONT_SIZE, MIN_FONT_WEIGHT,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SETTINGS_SCHEMA_VERSION, SavedWindowPos, StorageBackend,
    THEME_ID_DARK, THEME_ID_HIGH_CONTRAST, THEME_ID_LIGHT, THEME_ID_PAPER, TabManifest, TabRecord,
    ThemeId, WindowCorner, WorkspaceStorage, default_storage_dir, generate_ulid_tab_id,
    is_safe_tab_id, is_valid_theme_id,
};
