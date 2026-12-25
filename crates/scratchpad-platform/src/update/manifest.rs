use super::crypto::{decode_base64, decode_hex};
use super::semver::SemVer;
use crate::is_allowed_external_url;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_ALGORITHM: &str = "ecdsa-p256-sha256-p1363";
pub const MAX_CLOCK_SKEW_SECS: i64 = 3600;
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const MAX_SIGNATURE_BYTES: usize = 4 * 1024;
pub const MAX_ASSET_BYTES: u64 = 250 * 1024 * 1024;
pub const MAX_MANIFEST_LIFETIME_SECS: i64 = 180 * 86_400;

pub const DEFAULT_RELEASE_REPO: &str = "aemreaydin/Scratchpad";
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/aemreaydin/Scratchpad/releases/latest/download/update-manifest.json";
pub const DEFAULT_RELEASES_PAGE_URL: &str = "https://github.com/aemreaydin/Scratchpad/releases";

pub const ALLOWED_ASSET_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    Active,
    Deprecated,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedManifestKey {
    pub key_id: &'static str,
    pub pubkey_p256_xy: [u8; 64],
    pub status: KeyStatus,
    pub not_after_unix: Option<i64>,
}

/// Pinned production ECDSA P-256 public keys for `update-manifest.json.sig`.
pub const TRUSTED_MANIFEST_KEYS: &[TrustedManifestKey] = &[TrustedManifestKey {
    key_id: "2026-release-1",
    pubkey_p256_xy: [
        0x7c, 0xe7, 0x6d, 0x47, 0xff, 0x50, 0x0f, 0x36, 0x2f, 0xd6, 0xf7, 0xee, 0x65, 0xc0, 0xa3,
        0x13, 0x07, 0x4f, 0xa7, 0x61, 0xae, 0x90, 0xca, 0x5f, 0x89, 0xbd, 0x10, 0x8d, 0x55, 0x00,
        0x42, 0xd5, 0x8e, 0xb8, 0x49, 0x3f, 0xf1, 0x48, 0x84, 0x84, 0x28, 0x1e, 0x8c, 0xbc, 0x31,
        0xca, 0xde, 0xa9, 0x55, 0x77, 0x12, 0x27, 0xa3, 0xac, 0xbe, 0xdb, 0x81, 0x66, 0x49, 0xe9,
        0x52, 0xc6, 0xbf, 0xc0,
    ],
    status: KeyStatus::Active,
    not_after_unix: None,
}];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Prerelease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    NsisInstaller,
    PortableZip,
    MacOsDmg,
    MacOsAppZip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAsset {
    pub os: String,
    pub arch: String,
    pub kind: AssetKind,
    pub filename: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256_hex: String,
    #[serde(default)]
    pub authenticode_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authenticode_thumbprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos_team_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub schema_version: u32,
    pub sequence: u64,
    pub version: String,
    pub channel: UpdateChannel,
    pub published_at_unix: i64,
    pub expires_at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_supported_version: Option<String>,
    #[serde(default)]
    pub yanked: bool,
    #[serde(default)]
    pub release_notes: String,
    pub release_url: String,
    pub assets: Vec<ManifestAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSignature {
    pub key_id: String,
    pub algorithm: String,
    pub signature_base64: String,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ManifestVerifyError {
    #[error("manifest exceeds maximum allowed size")]
    Oversized,
    #[error("manifest signature JSON is invalid: {0}")]
    InvalidSignatureEnvelope(String),
    #[error("unsupported signature algorithm '{0}'")]
    UnsupportedAlgorithm(String),
    #[error("signing key '{0}' is not trusted")]
    UntrustedKey(String),
    #[error("signing key '{0}' has been revoked")]
    RevokedKey(String),
    #[error("signing key '{0}' has expired")]
    ExpiredKey(String),
    #[error("manifest signature verification failed")]
    BadSignature,
    #[error("manifest JSON is invalid: {0}")]
    InvalidManifest(String),
    #[error("unsupported manifest schema version {0}")]
    UnsupportedSchema(u32),
    #[error("manifest has expired (freeze protection)")]
    ManifestExpired,
    #[error("manifest timestamp is too far in the future")]
    FutureTimestamp,
    #[error("manifest sequence {got} is older than previously seen {seen} (rollback rejected)")]
    SequenceRollback { got: u64, seen: u64 },
    #[error("manifest timestamp {got} is older than previously seen {seen} (rollback rejected)")]
    TimestampRollback { got: i64, seen: i64 },
    #[error("release {0} has been yanked")]
    ReleaseYanked(String),
    #[error("prerelease {0} rejected on stable channel")]
    PrereleaseRejected(String),
    #[error("version '{candidate}' is not newer than current '{current}'")]
    NotNewer { candidate: String, current: String },
    #[error("current version '{current}' is below minimum supported '{min_supported}'")]
    BelowMinimumSupported {
        current: String,
        min_supported: String,
    },
    #[error("no matching asset for os={os}, arch={arch}, kind={kind:?}")]
    MissingMatchingAsset {
        os: String,
        arch: String,
        kind: AssetKind,
    },
    #[error("asset URL rejected: {0}")]
    DisallowedUrl(String),
    #[error("asset size {0} is invalid or exceeds limit")]
    InvalidAssetSize(u64),
    #[error("asset SHA-256 hash is invalid")]
    InvalidAssetHash,
}

pub trait CryptoProvider: Send + Sync {
    fn sha256(&self, data: &[u8]) -> Result<[u8; 32], String>;
    fn verify_ecdsa_p256_p1363(
        &self,
        pubkey_xy: &[u8; 64],
        message: &[u8],
        sig_rs: &[u8; 64],
    ) -> Result<bool, String>;
}

#[derive(Debug, Clone)]
pub struct ManifestPolicy<'a> {
    pub current_version: &'a SemVer,
    pub target_os: &'a str,
    pub target_arch: &'a str,
    pub desired_kind: AssetKind,
    pub allow_prerelease: bool,
    pub now_unix: i64,
    pub last_seen_seq: Option<u64>,
    pub last_seen_timestamp: Option<i64>,
    pub trusted_keys: &'a [TrustedManifestKey],
    pub allow_insecure_loopback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdateOffer {
    pub version: SemVer,
    pub sequence: u64,
    pub published_at_unix: i64,
    pub channel: UpdateChannel,
    pub release_notes: String,
    pub release_url: String,
    pub asset: ManifestAsset,
    pub expected_sha256: [u8; 32],
}

pub fn extract_url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    if rest.contains('#') || rest.contains('\\') {
        return None;
    }
    let authority = rest.split(['/', '?']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let after = &authority[end + 1..];
        if !after.is_empty()
            && !after
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok())
        {
            return None;
        }
        return Some(&authority[..=end]);
    }
    if let Some((host, port_str)) = authority.split_once(':') {
        if port_str.is_empty() || port_str.parse::<u16>().is_err() {
            return None;
        }
        return Some(host);
    }
    Some(authority)
}

pub fn extract_url_port(url: &str) -> Option<u16> {
    let (default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        (443u16, r)
    } else {
        let r = url.strip_prefix("http://")?;
        (80u16, r)
    };
    let authority = rest.split(['/', '?']).next()?;
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let after = &authority[end + 1..];
        if after.is_empty() {
            return Some(default_port);
        }
        return after.strip_prefix(':')?.parse::<u16>().ok();
    }
    match authority.split_once(':') {
        Some((_, p)) => p.parse::<u16>().ok(),
        None => Some(default_port),
    }
}

pub fn is_allowed_update_url(url: &str, allow_insecure_loopback: bool) -> bool {
    let trimmed = url.trim();
    if !is_allowed_external_url(trimmed) || trimmed.contains('#') || trimmed.contains('\\') {
        return false;
    }
    let (Some(host), Some(port)) = (extract_url_host(trimmed), extract_url_port(trimmed)) else {
        return false;
    };
    let host_lc = host.to_ascii_lowercase();
    if trimmed.starts_with("http://") {
        return allow_insecure_loopback && matches!(host_lc.as_str(), "127.0.0.1" | "[::1]");
    }
    if !trimmed.starts_with("https://") {
        return false;
    }
    if allow_insecure_loopback && matches!(host_lc.as_str(), "127.0.0.1" | "[::1]") {
        return true;
    }
    if port != 443 {
        return false;
    }
    if host_lc == "github.com" {
        let after_scheme = trimmed
            .get(8..)
            .filter(|_| {
                trimmed
                    .get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            })
            .unwrap_or("");
        let path_start = after_scheme.find('/').unwrap_or(after_scheme.len());
        let path = after_scheme[path_start..].split('?').next().unwrap_or("");
        if path.split('/').any(|seg| seg == "..") {
            return false;
        }
        return path == "/aemreaydin/Scratchpad/releases"
            || path.starts_with("/aemreaydin/Scratchpad/releases/");
    }
    ALLOWED_ASSET_HOSTS
        .iter()
        .any(|allowed| *allowed != "github.com" && host_lc == *allowed)
}

pub fn verify_signed_manifest(
    manifest_bytes: &[u8],
    signature_bytes: &[u8],
    crypto: &dyn CryptoProvider,
    policy: &ManifestPolicy<'_>,
) -> Result<(ReleaseManifest, Option<VerifiedUpdateOffer>), ManifestVerifyError> {
    if manifest_bytes.len() > MAX_MANIFEST_BYTES || signature_bytes.len() > MAX_SIGNATURE_BYTES {
        return Err(ManifestVerifyError::Oversized);
    }

    let sig_env: ManifestSignature = serde_json::from_slice(signature_bytes)
        .map_err(|e| ManifestVerifyError::InvalidSignatureEnvelope(e.to_string()))?;
    if sig_env.algorithm != MANIFEST_ALGORITHM {
        return Err(ManifestVerifyError::UnsupportedAlgorithm(sig_env.algorithm));
    }

    let key = policy
        .trusted_keys
        .iter()
        .find(|k| k.key_id == sig_env.key_id)
        .ok_or_else(|| ManifestVerifyError::UntrustedKey(sig_env.key_id.clone()))?;

    if key.status == KeyStatus::Revoked {
        return Err(ManifestVerifyError::RevokedKey(sig_env.key_id));
    }
    if let Some(not_after) = key.not_after_unix
        && policy.now_unix > not_after
    {
        return Err(ManifestVerifyError::ExpiredKey(sig_env.key_id));
    }

    let raw_sig = decode_base64(&sig_env.signature_base64)
        .map_err(ManifestVerifyError::InvalidSignatureEnvelope)?;
    let sig_arr: [u8; 64] = raw_sig.try_into().map_err(|_| {
        ManifestVerifyError::InvalidSignatureEnvelope("sig must be 64 bytes".into())
    })?;

    // Verify signature strictly over the exact raw manifest bytes before deserializing JSON.
    let valid = crypto
        .verify_ecdsa_p256_p1363(&key.pubkey_p256_xy, manifest_bytes, &sig_arr)
        .map_err(|_| ManifestVerifyError::BadSignature)?;
    if !valid {
        return Err(ManifestVerifyError::BadSignature);
    }

    let manifest: ReleaseManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| ManifestVerifyError::InvalidManifest(e.to_string()))?;

    if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(ManifestVerifyError::UnsupportedSchema(
            manifest.schema_version,
        ));
    }
    if policy.now_unix <= 0 || policy.now_unix > manifest.expires_at_unix {
        return Err(ManifestVerifyError::ManifestExpired);
    }
    if manifest.published_at_unix > policy.now_unix.saturating_add(MAX_CLOCK_SKEW_SECS) {
        return Err(ManifestVerifyError::FutureTimestamp);
    }
    if manifest.expires_at_unix <= manifest.published_at_unix
        || manifest
            .expires_at_unix
            .saturating_sub(manifest.published_at_unix)
            > MAX_MANIFEST_LIFETIME_SECS
    {
        return Err(ManifestVerifyError::ManifestExpired);
    }
    if let Some(seen_seq) = policy.last_seen_seq
        && manifest.sequence < seen_seq
    {
        return Err(ManifestVerifyError::SequenceRollback {
            got: manifest.sequence,
            seen: seen_seq,
        });
    }
    if let Some(seen_ts) = policy.last_seen_timestamp
        && manifest.published_at_unix < seen_ts
    {
        return Err(ManifestVerifyError::TimestampRollback {
            got: manifest.published_at_unix,
            seen: seen_ts,
        });
    }

    if !is_allowed_update_url(&manifest.release_url, policy.allow_insecure_loopback) {
        return Err(ManifestVerifyError::DisallowedUrl(manifest.release_url));
    }

    let candidate =
        SemVer::parse(&manifest.version).map_err(ManifestVerifyError::InvalidManifest)?;

    if !policy.allow_prerelease
        && (candidate.is_prerelease() || manifest.channel == UpdateChannel::Prerelease)
    {
        return Err(ManifestVerifyError::PrereleaseRejected(manifest.version));
    }

    if let Some(min_raw) = &manifest.min_supported_version {
        let min_ver = SemVer::parse(min_raw).map_err(ManifestVerifyError::InvalidManifest)?;
        if policy.current_version < &min_ver {
            return Err(ManifestVerifyError::BelowMinimumSupported {
                current: policy.current_version.to_string(),
                min_supported: min_ver.to_string(),
            });
        }
    }

    if manifest.yanked {
        if candidate > *policy.current_version {
            return Err(ManifestVerifyError::ReleaseYanked(manifest.version));
        }
        return Ok((manifest, None));
    }

    match candidate.cmp(policy.current_version) {
        std::cmp::Ordering::Less => {
            return Err(ManifestVerifyError::NotNewer {
                candidate: candidate.to_string(),
                current: policy.current_version.to_string(),
            });
        }
        std::cmp::Ordering::Equal => {
            return Ok((manifest, None));
        }
        std::cmp::Ordering::Greater => {}
    }

    let mut seen_asset_keys = std::collections::HashSet::new();
    for a in &manifest.assets {
        let key = (a.os.as_str(), a.arch.as_str(), format!("{:?}", a.kind));
        if !seen_asset_keys.insert(key) {
            return Err(ManifestVerifyError::InvalidManifest(
                "duplicate asset entry for same (os, arch, kind)".into(),
            ));
        }
    }

    let asset = manifest
        .assets
        .iter()
        .find(|a| {
            a.os == policy.target_os
                && a.arch == policy.target_arch
                && a.kind == policy.desired_kind
        })
        .cloned()
        .ok_or_else(|| ManifestVerifyError::MissingMatchingAsset {
            os: policy.target_os.to_owned(),
            arch: policy.target_arch.to_owned(),
            kind: policy.desired_kind,
        })?;

    if asset.size_bytes == 0 || asset.size_bytes > MAX_ASSET_BYTES {
        return Err(ManifestVerifyError::InvalidAssetSize(asset.size_bytes));
    }
    if !is_allowed_update_url(&asset.url, policy.allow_insecure_loopback) {
        return Err(ManifestVerifyError::DisallowedUrl(asset.url));
    }
    if !is_safe_asset_filename(&asset.filename)
        || !filename_matches_kind(&asset.filename, asset.kind)
    {
        return Err(ManifestVerifyError::InvalidManifest(format!(
            "unsafe or mismatched asset filename '{}'",
            asset.filename
        )));
    }
    let hash_bytes =
        decode_hex(&asset.sha256_hex).map_err(|_| ManifestVerifyError::InvalidAssetHash)?;
    let expected_sha256: [u8; 32] = hash_bytes
        .try_into()
        .map_err(|_| ManifestVerifyError::InvalidAssetHash)?;

    let offer = VerifiedUpdateOffer {
        version: candidate,
        sequence: manifest.sequence,
        published_at_unix: manifest.published_at_unix,
        channel: manifest.channel,
        release_notes: sanitize_release_notes(&manifest.release_notes),
        release_url: manifest.release_url.clone(),
        asset,
        expected_sha256,
    };
    Ok((manifest, Some(offer)))
}

fn filename_matches_kind(name: &str, kind: AssetKind) -> bool {
    let lower = name.to_ascii_lowercase();
    match kind {
        AssetKind::NsisInstaller => lower.ends_with(".exe"),
        AssetKind::PortableZip | AssetKind::MacOsAppZip => lower.ends_with(".zip"),
        AssetKind::MacOsDmg => lower.ends_with(".dmg"),
    }
}

pub fn is_safe_asset_filename(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 128
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sanitize_release_notes(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars().take(8192) {
        let disallowed = ch.is_control()
            || matches!(
                ch,
                '\u{200B}'..='\u{200F}'
                    | '\u{2028}'..='\u{202E}'
                    | '\u{2060}'..='\u{2069}'
                    | '\u{FEFF}'
            );
        if ch == '\n' || ch == '\t' || !disallowed {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}
