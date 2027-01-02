use crate::error::StorageError;
use crate::sync::ledger::{SyncLedger, VaultRelPath};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncProviderKind {
    LocalOnly,
    FolderByo,
    Hosted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncStatus {
    Idle,
    Syncing,
    FolderUnavailable { reason: String },
    ConflictCount(usize),
    SubscriptionInactive,
    Error(String),
}

#[derive(Debug, Error)]
pub enum SyncError {
    #[error(transparent)]
    Storage(#[from] StorageError),

    #[error("vault folder unavailable at {path}: {detail}")]
    FolderUnavailable { path: PathBuf, detail: String },

    #[error("invalid remote sync payload: {detail}")]
    InvalidRemoteData { detail: String },

    #[error("authentication required")]
    AuthRequired,

    #[error("hosted sync subscription is inactive")]
    SubscriptionInactive,

    #[error("transient sync error: {detail}")]
    Transient { detail: String },

    #[error("permanent sync error: {detail}")]
    Permanent { detail: String },
}

pub type SyncResult<T> = Result<T, SyncError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteChangeKind {
    Upsert {
        bytes: Vec<u8>,
        sha256: String,
        size_bytes: u64,
        mtime_unix_ms: i64,
        remote_rev: Option<u64>,
    },
    Delete {
        remote_rev: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteChange {
    pub path: VaultRelPath,
    pub kind: RemoteChangeKind,
}

impl RemoteChange {
    pub fn incoming_sha256(&self) -> Option<&str> {
        match &self.kind {
            RemoteChangeKind::Upsert { sha256, .. } => Some(sha256.as_str()),
            RemoteChangeKind::Delete { .. } => None,
        }
    }

    pub fn remote_rev(&self) -> Option<u64> {
        match &self.kind {
            RemoteChangeKind::Upsert { remote_rev, .. }
            | RemoteChangeKind::Delete { remote_rev } => *remote_rev,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalChangeKind {
    Upsert { bytes: Vec<u8>, sha256: String },
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalChange {
    pub path: VaultRelPath,
    pub base_sha256: Option<String>,
    pub base_remote_rev: Option<u64>,
    pub kind: LocalChangeKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullBatch {
    pub changes: Vec<RemoteChange>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushItemOutcome {
    Accepted {
        path: VaultRelPath,
        sha256: Option<String>,
        size_bytes: u64,
        mtime_unix_ms: i64,
        remote_rev: Option<u64>,
    },
    Conflict {
        path: VaultRelPath,
        server_change: RemoteChange,
    },
}

/// Unified sync transport contract shared by Phase 1 (`FolderSyncProvider`)
/// and Phase 2 (`HostedSyncProvider`).
pub trait SyncProvider: Send + Sync {
    fn kind(&self) -> SyncProviderKind;
    fn pull_changes(&self, cursor: Option<&str>, ledger: &SyncLedger) -> SyncResult<PullBatch>;
    fn push_changes(
        &self,
        changes: &[LocalChange],
        ledger: &SyncLedger,
    ) -> SyncResult<Vec<PushItemOutcome>>;
    fn is_available(&self) -> bool;
}
