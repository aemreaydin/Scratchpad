pub mod error;
pub mod format;
pub mod fs_ops;
pub mod migration;
pub mod paths;
pub mod store;
pub mod sync;
pub mod vault;
pub mod vault_model;
pub mod workspace_store;

#[cfg(windows)]
pub mod win_fs;

pub use error::{StorageError, StorageResult};
pub use format::{
    MAX_DOC_BYTES, ParsedSnapshot, WalFrame, decode_wal_stream, encode_snapshot, encode_wal_frame,
    parse_snapshot,
};
pub use fs_ops::{is_cloud_filter_reparse_tag, is_symlink_or_junction};
pub use paths::default_storage_dir;
pub use store::{CommitStats, DurableDocStore, RecoveryReport, StoreConfig};
pub use vault::{VaultConfig, VaultStorage, WalDivergence};
pub use vault_model::{
    LOCAL_STATE_VERSION, LocalState, MAX_NOTE_FILENAME_BYTES, PORTABLE_SETTINGS_VERSION,
    PortableSettings, SYSTEM_FONT_SENTINEL, VAULT_MANIFEST_VERSION, VAULT_META_DIR,
    VAULT_THEMES_DIR, VAULT_TMP_DIR, VaultManifest, VaultSwitchMode, VaultTabEntry,
    generate_device_id, is_safe_note_filename, is_valid_device_id, normalize_font_for_portable,
    resolve_portable_font, sanitize_note_filename, sha256_canonical_markdown, sha256_hex,
};
pub use workspace_store::{
    AppMetadata, AppSettings, CUSTOM_THEME_PREFIX, DEFAULT_CONTENT_MAX_WIDTH, DEFAULT_FONT_FAMILY,
    DEFAULT_FONT_SIZE, DEFAULT_FONT_WEIGHT, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH,
    LEGACY_SLOT_COUNT, MANIFEST_SCHEMA_VERSION, MAX_CONTENT_MAX_WIDTH, MAX_FONT_SIZE,
    MAX_FONT_WEIGHT, MAX_WINDOW_DIMENSION, MIN_CONTENT_MAX_WIDTH, MIN_FONT_SIZE, MIN_FONT_WEIGHT,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SETTINGS_SCHEMA_VERSION, SavedWindowPos, StorageBackend,
    THEME_ID_DARK, THEME_ID_HIGH_CONTRAST, THEME_ID_LIGHT, THEME_ID_PAPER, TabManifest, TabRecord,
    ThemeId, UpdateHandoffReceipt, WindowCorner, WorkspaceStorage, is_safe_tab_id,
    is_valid_theme_id, sanitize_semver_string,
};
