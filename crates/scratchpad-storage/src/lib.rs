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
pub use workspace_store::{AppMetadata, StorageBackend, WorkspaceStorage, default_storage_dir};
