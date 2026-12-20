use thiserror::Error;

/// Structured cryptographic errors. Variants intentionally never embed key material,
/// pairing codes, or decrypted user content so they remain safe under `install_privacy_panic_hook()`.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("invalid recovery key format")]
    InvalidRecoveryKeyFormat,
    #[error("recovery key checksum mismatch")]
    InvalidRecoveryKeyChecksum,
    #[error("invalid key length")]
    InvalidKeyLength,
    #[error("envelope truncated or malformed")]
    MalformedEnvelope,
    #[error("unsupported envelope version {0}")]
    UnsupportedVersion(u8),
    #[error("unsupported envelope type {0}")]
    UnsupportedEnvelopeType(u8),
    #[error("payload exceeds maximum allowed size")]
    PayloadTooLarge,
    #[error("epoch {received} rejected (minimum accepted {min_accepted})")]
    EpochRollback { received: u64, min_accepted: u64 },
    #[error("unknown or revoked writer device")]
    UnknownWriterDevice,
    #[error("signature verification failed")]
    SignatureInvalid,
    #[error("key commitment verification failed")]
    KeyCommitmentMismatch,
    #[error("authenticated decryption failed")]
    DecryptionFailed,
    #[error("invalid padding")]
    InvalidPadding,
    #[error("no matching wrapped epoch share for this recipient")]
    ShareNotFound,
}

pub type CryptoResult<T> = Result<T, CryptoError>;
