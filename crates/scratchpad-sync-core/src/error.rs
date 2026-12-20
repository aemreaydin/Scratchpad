use scratchpad_crypto::CryptoError;
use std::path::PathBuf;
use thiserror::Error;

/// Structured sync engine errors (never embeds user document text or key bytes).
#[derive(Debug, Error)]
pub enum SyncError {
    #[error("sync is not configured")]
    NotConfigured,
    #[error("sync folder rejected unsafe symlink or reparse point at {path}")]
    UnsafeReparsePoint { path: PathBuf },
    #[error("cloud file provider offline or placeholder unavailable at {path}")]
    CloudProviderUnavailable { path: PathBuf },
    #[error("recovery key required to join encrypted sync folder")]
    RecoveryKeyRequired,
    #[error("vault marker mismatch or corrupt")]
    InvalidVaultMarker,
    #[error("invalid sync payload: {detail}")]
    InvalidPayload { detail: String },
    #[error("cryptographic error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("secret storage error: {detail}")]
    SecretStore { detail: String },
    #[error("io error during {op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },
}

pub type SyncResult<T> = Result<T, SyncError>;
