pub mod crypto;
pub mod manifest;
pub mod semver;

#[cfg(windows)]
pub mod windows_backend;

#[cfg(target_os = "macos")]
pub mod macos_backend;

pub use manifest::{
    ALLOWED_ASSET_HOSTS, AssetKind, CryptoProvider, DEFAULT_MANIFEST_URL, DEFAULT_RELEASE_REPO,
    DEFAULT_RELEASES_PAGE_URL, KeyStatus, MANIFEST_ALGORITHM, MANIFEST_SCHEMA_VERSION,
    ManifestAsset, ManifestPolicy, ManifestSignature, ManifestVerifyError, ReleaseManifest,
    TRUSTED_MANIFEST_KEYS, TrustedManifestKey, UpdateChannel, VerifiedUpdateOffer,
    is_allowed_update_url, is_safe_asset_filename, verify_signed_manifest,
};
pub use semver::SemVer;

use crypto::ct_eq;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
pub const MAX_REDIRECTS: usize = 5;
pub const MAX_BACKOFF_SECS: u64 = 300;
pub const UPDATE_USER_AGENT: &str = "Scratchpad";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    WindowsNsis,
    WindowsPortable,
    MacOsBundle,
    DevBuild,
    Unsupported,
}

impl InstallMode {
    pub fn supports_in_app_install(self) -> bool {
        matches!(self, Self::WindowsNsis)
    }

    pub fn desired_asset_kind(self) -> AssetKind {
        match self {
            Self::WindowsNsis => AssetKind::NsisInstaller,
            Self::WindowsPortable | Self::DevBuild => {
                if cfg!(target_os = "macos") {
                    AssetKind::MacOsDmg
                } else {
                    AssetKind::PortableZip
                }
            }
            Self::MacOsBundle => AssetKind::MacOsDmg,
            Self::Unsupported => AssetKind::PortableZip,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsNsis => "Installed (Windows)",
            Self::WindowsPortable => "Portable ZIP (Windows)",
            Self::MacOsBundle => "App Bundle (macOS)",
            Self::DevBuild => "Development build",
            Self::Unsupported => "Unsupported build",
        }
    }
}

pub fn current_os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        std::env::consts::OS
    }
}

pub fn current_arch_name() -> &'static str {
    std::env::consts::ARCH
}

pub fn is_dev_target_path(exe_path: &Path) -> bool {
    let norm = exe_path.to_string_lossy().replace('\\', "/").to_lowercase();
    norm.contains("/target/debug/") || norm.contains("/target/release/")
}

pub fn detect_install_mode() -> InstallMode {
    let Ok(exe) = std::env::current_exe() else {
        return InstallMode::Unsupported;
    };
    #[cfg(windows)]
    {
        windows_backend::detect_windows_install_mode(&exe)
    }
    #[cfg(target_os = "macos")]
    {
        macos_backend::detect_macos_install_mode(&exe)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = exe;
        InstallMode::Unsupported
    }
}

/// Returns a dedicated update staging directory strictly outside both the install dir and user data dir.
pub fn default_staging_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("Scratchpad-Updates")
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("Library")
            .join("Caches")
            .join("com.scratchpad.app")
            .join("Updates")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::temp_dir().join("scratchpad-updates")
    }
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn sanitize_etag(tag: &str) -> Option<&str> {
    (!tag.is_empty() && tag.len() <= 256 && tag.bytes().all(|b| (0x20..=0x7E).contains(&b)))
        .then_some(tag)
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn is_rate_limit_response(
    status: u16,
    retry_after_secs: Option<u64>,
    rate_limit_remaining: Option<&str>,
) -> bool {
    status == 429
        || (status == 403
            && (retry_after_secs.is_some()
                || rate_limit_remaining.is_some_and(|v| v.trim() == "0")))
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn ensure_safe_dir_with(
    dir: &Path,
    is_reparse: &dyn Fn(&Path) -> Result<bool, UpdateError>,
) -> Result<(), UpdateError> {
    for ancestor in dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        if is_reparse(ancestor)? {
            return Err(UpdateError::ReparsePointRejected {
                path: ancestor.to_path_buf(),
            });
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| UpdateError::Io(e.to_string()))?;
    if is_reparse(dir)? {
        return Err(UpdateError::ReparsePointRejected {
            path: dir.to_path_buf(),
        });
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn remove_file_best_effort_with(
    path: &Path,
    is_reparse: &dyn Fn(&Path) -> Result<bool, UpdateError>,
) {
    if matches!(is_reparse(path), Ok(false))
        && let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_file()
    {
        let _ = std::fs::remove_file(path);
    }
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpFetchResult {
    Ok {
        body: Vec<u8>,
        etag: Option<String>,
    },
    NotModified {
        etag: Option<String>,
    },
    RateLimited {
        retry_after_secs: Option<u64>,
        status: u16,
    },
    HttpError {
        status: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorKind {
    Network,
    Timeout,
    Cancelled,
    RateLimited,
    Verification,
    ReparsePoint,
    SizeMismatch,
    HashMismatch,
    CodeSignature,
    InstallModeMismatch,
    Io,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UpdateError {
    #[error("update request cancelled")]
    Cancelled,
    #[error("update request timed out")]
    Timeout,
    #[error("network error: {0}")]
    Network(String),
    #[error("rate limited (HTTP {status}), retry after {retry_after_secs:?}s")]
    RateLimited {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    #[error("server returned HTTP {0}")]
    HttpStatus(u16),
    #[error("manifest verification failed: {0}")]
    Manifest(#[from] ManifestVerifyError),
    #[error("reparse point / symlink rejected at {path}")]
    ReparsePointRejected { path: PathBuf },
    #[error("downloaded size {actual} does not match manifest {expected}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("downloaded SHA-256 does not match signed manifest")]
    HashMismatch,
    #[error("OS code signature verification failed: {0}")]
    CodeSignature(String),
    #[error("in-app install is not permitted for install mode {0:?}")]
    InstallModeMismatch(InstallMode),
    #[error("download exceeds maximum allowed size")]
    Oversized,
    #[error("I/O error: {0}")]
    Io(String),
}

impl UpdateError {
    pub fn kind(&self) -> UpdateErrorKind {
        match self {
            Self::Cancelled => UpdateErrorKind::Cancelled,
            Self::Timeout => UpdateErrorKind::Timeout,
            Self::Network(_) | Self::HttpStatus(_) => UpdateErrorKind::Network,
            Self::RateLimited { .. } => UpdateErrorKind::RateLimited,
            Self::Manifest(_) => UpdateErrorKind::Verification,
            Self::ReparsePointRejected { .. } => UpdateErrorKind::ReparsePoint,
            Self::SizeMismatch { .. } => UpdateErrorKind::SizeMismatch,
            Self::HashMismatch => UpdateErrorKind::HashMismatch,
            Self::CodeSignature(_) => UpdateErrorKind::CodeSignature,
            Self::InstallModeMismatch(_) => UpdateErrorKind::InstallModeMismatch,
            Self::Oversized => UpdateErrorKind::SizeMismatch,
            Self::Io(_) => UpdateErrorKind::Io,
        }
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Network(_)
                | Self::Timeout
                | Self::RateLimited { .. }
                | Self::HttpStatus(500..=599)
        )
    }
}

pub trait HttpTransport: Send + Sync {
    fn get_bytes(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpFetchResult, UpdateError>;

    fn download_stream(
        &self,
        url: &str,
        timeout: Duration,
        max_bytes: u64,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSignOutcome {
    Verified,
    Unsigned,
}

pub trait CodeSignatureVerifier: Send + Sync {
    fn verify_installer(
        &self,
        path: &Path,
        authenticode_required: bool,
        expected_thumbprint: Option<&str>,
        expected_team_id: Option<&str>,
    ) -> Result<CodeSignOutcome, UpdateError>;
}

pub trait LockedStagedFile: Send {
    fn path(&self) -> &Path;
    fn len(&self) -> Result<u64, UpdateError>;
    fn is_empty(&self) -> Result<bool, UpdateError> {
        self.len().map(|n| n == 0)
    }
    fn read_and_hash(&mut self, crypto: &dyn CryptoProvider) -> Result<[u8; 32], UpdateError>;
}

pub trait StagingGuard: Send + Sync {
    fn ensure_safe_dir(&self, dir: &Path) -> Result<(), UpdateError>;
    fn is_reparse_point(&self, path: &Path) -> Result<bool, UpdateError>;
    fn create_staging_writer(
        &self,
        path: &Path,
    ) -> Result<Box<dyn std::io::Write + Send>, UpdateError>;
    fn open_locked_for_verify(&self, path: &Path)
    -> Result<Box<dyn LockedStagedFile>, UpdateError>;
    fn remove_file_best_effort(&self, path: &Path);
    fn spawn_verified_installer(&self, locked: &dyn LockedStagedFile) -> Result<(), UpdateError>;
}

#[derive(Debug, Clone)]
pub struct UpdateConfig {
    pub manifest_url: String,
    pub releases_page_url: String,
    pub current_version: SemVer,
    pub install_mode: InstallMode,
    pub staging_dir: PathBuf,
    pub trusted_keys: Vec<TrustedManifestKey>,
    pub check_timeout: Duration,
    pub download_timeout: Duration,
    pub allow_insecure_loopback: bool,
    pub target_os: String,
    pub target_arch: String,
}

impl UpdateConfig {
    pub fn production(current_version: SemVer, install_mode: InstallMode) -> Self {
        Self {
            manifest_url: DEFAULT_MANIFEST_URL.to_owned(),
            releases_page_url: DEFAULT_RELEASES_PAGE_URL.to_owned(),
            current_version,
            install_mode,
            staging_dir: default_staging_dir(),
            trusted_keys: TRUSTED_MANIFEST_KEYS.to_vec(),
            check_timeout: DEFAULT_CHECK_TIMEOUT,
            download_timeout: DEFAULT_DOWNLOAD_TIMEOUT,
            allow_insecure_loopback: false,
            target_os: current_os_name().to_owned(),
            target_arch: current_arch_name().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        checked_at_unix: i64,
        manifest_seq: Option<u64>,
    },
    UpdateAvailable {
        offer: Box<VerifiedUpdateOffer>,
    },
    Downloading {
        version: String,
        bytes_received: u64,
        total_bytes: u64,
    },
    Verifying {
        version: String,
    },
    ReadyToInstall {
        version: String,
        staged_path: PathBuf,
        authenticode_verified: bool,
        release_url: String,
    },
    Installing {
        version: String,
    },
    JustUpdated {
        from_version: Option<String>,
        version: String,
    },
    Error {
        kind: UpdateErrorKind,
        message: String,
        retryable: bool,
        fallback_url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEvent {
    StartCheck,
    CheckUpToDate {
        checked_at_unix: i64,
        manifest_seq: Option<u64>,
    },
    CheckUpdateAvailable {
        offer: Box<VerifiedUpdateOffer>,
    },
    StartDownload {
        version: String,
        total_bytes: u64,
    },
    DownloadProgress {
        bytes_received: u64,
        total_bytes: u64,
    },
    BeginVerify {
        version: String,
    },
    VerifiedReady {
        version: String,
        staged_path: PathBuf,
        authenticode_verified: bool,
        release_url: String,
    },
    BeginInstall {
        version: String,
    },
    PostUpdateConfirmed {
        from_version: Option<String>,
        version: String,
    },
    AcknowledgeUpdated,
    Cancel,
    Fail {
        kind: UpdateErrorKind,
        message: String,
        retryable: bool,
        fallback_url: String,
    },
    Reset,
}

/// Pure deterministic state machine transition function for UI/proptest verification.
pub fn transition_state(current: &UpdateState, event: UpdateEvent) -> UpdateState {
    match (current, event) {
        (_, UpdateEvent::Reset) => UpdateState::Idle,
        (UpdateState::JustUpdated { .. }, UpdateEvent::AcknowledgeUpdated) => UpdateState::Idle,
        (
            UpdateState::Idle | UpdateState::UpToDate { .. } | UpdateState::Error { .. },
            UpdateEvent::PostUpdateConfirmed {
                from_version,
                version,
            },
        ) => UpdateState::JustUpdated {
            from_version,
            version,
        },
        (_, UpdateEvent::Cancel) => match current {
            UpdateState::Checking | UpdateState::Downloading { .. } => UpdateState::Idle,
            other => other.clone(),
        },
        (
            UpdateState::Idle
            | UpdateState::UpToDate { .. }
            | UpdateState::JustUpdated { .. }
            | UpdateState::Error { .. }
            | UpdateState::UpdateAvailable { .. },
            UpdateEvent::StartCheck,
        ) => UpdateState::Checking,
        (
            UpdateState::Checking,
            UpdateEvent::CheckUpToDate {
                checked_at_unix,
                manifest_seq,
            },
        ) => UpdateState::UpToDate {
            checked_at_unix,
            manifest_seq,
        },
        (UpdateState::Checking, UpdateEvent::CheckUpdateAvailable { offer }) => {
            UpdateState::UpdateAvailable { offer }
        }
        (
            UpdateState::UpdateAvailable { .. } | UpdateState::Error { .. },
            UpdateEvent::StartDownload {
                version,
                total_bytes,
            },
        ) => UpdateState::Downloading {
            version,
            bytes_received: 0,
            total_bytes,
        },
        (
            UpdateState::Downloading { version, .. },
            UpdateEvent::DownloadProgress {
                bytes_received,
                total_bytes,
            },
        ) => UpdateState::Downloading {
            version: version.clone(),
            bytes_received: bytes_received.min(total_bytes),
            total_bytes,
        },
        (UpdateState::Downloading { .. }, UpdateEvent::BeginVerify { version }) => {
            UpdateState::Verifying { version }
        }
        (
            UpdateState::Verifying { .. },
            UpdateEvent::VerifiedReady {
                version,
                staged_path,
                authenticode_verified,
                release_url,
            },
        ) => UpdateState::ReadyToInstall {
            version,
            staged_path,
            authenticode_verified,
            release_url,
        },
        (UpdateState::ReadyToInstall { .. }, UpdateEvent::BeginInstall { version }) => {
            UpdateState::Installing { version }
        }
        (
            _,
            UpdateEvent::Fail {
                kind,
                message,
                retryable,
                fallback_url,
            },
        ) => UpdateState::Error {
            kind,
            message,
            retryable,
            fallback_url,
        },
        // Ignore invalid transitions cleanly without corrupting state.
        (state, _) => state.clone(),
    }
}

/// Minimal local handoff descriptor passed to `reconcile_post_update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostUpdateHandoff {
    pub from_version: String,
    pub target_version: String,
    pub staged_filename: Option<String>,
}

/// Pure, wall-clock-independent outcome of reconciling the running version on startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    FirstRun,
    NoChange,
    Updated {
        from_version: String,
        to_version: String,
        clear_skipped: bool,
    },
    InstallFailed {
        from_version: String,
        target_version: String,
    },
    Downgraded {
        from_version: String,
        current_version: String,
    },
}

/// Determines whether a restart genuinely advanced the running version.
/// Never relies on wall-clock timestamps and never claims success on repair, failure, or downgrade.
pub fn reconcile_post_update(
    current_version: &SemVer,
    last_run_version: Option<&str>,
    handoff: Option<&PostUpdateHandoff>,
) -> ReconcileOutcome {
    if let Some(h) = handoff
        && let (Ok(from), Ok(target)) = (
            SemVer::parse(&h.from_version),
            SemVer::parse(&h.target_version),
        )
    {
        if *current_version > from {
            return ReconcileOutcome::Updated {
                from_version: from.to_string(),
                to_version: current_version.to_string(),
                clear_skipped: true,
            };
        }
        if *current_version < from {
            return ReconcileOutcome::Downgraded {
                from_version: from.to_string(),
                current_version: current_version.to_string(),
            };
        }
        return ReconcileOutcome::InstallFailed {
            from_version: from.to_string(),
            target_version: target.to_string(),
        };
    }

    match last_run_version.and_then(|v| SemVer::parse(v).ok()) {
        None => ReconcileOutcome::FirstRun,
        Some(prev) if *current_version > prev => ReconcileOutcome::Updated {
            from_version: prev.to_string(),
            to_version: current_version.to_string(),
            clear_skipped: true,
        },
        Some(prev) if *current_version < prev => ReconcileOutcome::Downgraded {
            from_version: prev.to_string(),
            current_version: current_version.to_string(),
        },
        Some(_) => ReconcileOutcome::NoChange,
    }
}

/// Allowlist for direct child files deleted during staging cleanup (never recurses).
pub fn is_safe_staging_cleanup_name(name: &str) -> bool {
    let base = name.strip_suffix(".partial").unwrap_or(name);
    if !is_safe_asset_filename(base) {
        return false;
    }
    let lower = base.to_ascii_lowercase();
    lower.ends_with(".exe") || lower.ends_with(".zip") || lower.ends_with(".dmg")
}

/// Deletes stale verified/partial installer artifacts strictly inside `staging_dir`.
/// Never calls `remove_dir_all`, skips symlinks/reparse points and directories, and ignores locked files.
pub fn cleanup_staging_dir(
    guard: &dyn StagingGuard,
    staging_dir: &Path,
    protected_dirs: &[&Path],
) -> usize {
    if staging_dir.as_os_str().is_empty() || staging_dir.parent().is_none() {
        return 0;
    }
    if protected_dirs.iter().any(|p| {
        !p.as_os_str().is_empty() && (staging_dir.starts_with(p) || p.starts_with(staging_dir))
    }) {
        return 0;
    }
    // Check staging_dir and every existing ancestor against symlinks/reparse points.
    for ancestor in staging_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match guard.is_reparse_point(ancestor) {
            Ok(true) | Err(_) => return 0,
            Ok(false) => {}
        }
    }
    let Ok(entries) = std::fs::read_dir(staging_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() || file_type.is_symlink() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_safe_staging_cleanup_name(&name) {
            continue;
        }
        let path = entry.path();
        if path.parent() != Some(staging_dir) {
            continue;
        }
        if matches!(guard.is_reparse_point(&path), Ok(false)) {
            guard.remove_file_best_effort(&path);
            if !path.exists() {
                removed += 1;
            }
        }
    }
    removed
}

#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub offer: Option<VerifiedUpdateOffer>,
    pub etag: Option<String>,
    pub manifest_seq: Option<u64>,
    pub manifest_timestamp: Option<i64>,
    pub not_modified: bool,
    pub checked_at_unix: i64,
}

#[derive(Debug, Clone)]
pub struct CheckParams<'a> {
    pub allow_prerelease: bool,
    pub last_etag: Option<&'a str>,
    pub last_seen_seq: Option<u64>,
    pub last_seen_timestamp: Option<i64>,
    pub now_unix: i64,
}

pub fn bounded_backoff_secs(attempt: u32, retry_after_secs: Option<u64>) -> u64 {
    if let Some(ra) = retry_after_secs {
        return ra.clamp(1, MAX_BACKOFF_SECS);
    }
    let exp = 1u64.checked_shl(attempt.min(8)).unwrap_or(MAX_BACKOFF_SECS);
    exp.clamp(1, MAX_BACKOFF_SECS)
}

pub struct UpdateEngine {
    pub config: UpdateConfig,
    transport: Box<dyn HttpTransport>,
    crypto: Box<dyn CryptoProvider>,
    codesign: Box<dyn CodeSignatureVerifier>,
    staging: Box<dyn StagingGuard>,
}

impl UpdateEngine {
    pub fn new(
        config: UpdateConfig,
        transport: Box<dyn HttpTransport>,
        crypto: Box<dyn CryptoProvider>,
        codesign: Box<dyn CodeSignatureVerifier>,
        staging: Box<dyn StagingGuard>,
    ) -> Self {
        Self {
            config,
            transport,
            crypto,
            codesign,
            staging,
        }
    }

    pub fn check_for_updates(
        &self,
        params: &CheckParams<'_>,
        cancel: &AtomicBool,
    ) -> Result<CheckOutcome, UpdateError> {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        if params.now_unix <= 0 {
            return Err(UpdateError::Manifest(ManifestVerifyError::ManifestExpired));
        }
        let manifest_url = self.config.manifest_url.trim();
        if !is_allowed_update_url(manifest_url, self.config.allow_insecure_loopback) {
            return Err(UpdateError::Manifest(ManifestVerifyError::DisallowedUrl(
                self.config.manifest_url.clone(),
            )));
        }

        let manifest_resp = self.transport.get_bytes(
            manifest_url,
            params.last_etag,
            self.config.check_timeout,
            manifest::MAX_MANIFEST_BYTES,
            cancel,
        )?;

        let (manifest_bytes, etag) = match manifest_resp {
            HttpFetchResult::NotModified { etag } => {
                return Ok(CheckOutcome {
                    offer: None,
                    etag: etag.or_else(|| params.last_etag.map(str::to_owned)),
                    manifest_seq: params.last_seen_seq,
                    manifest_timestamp: params.last_seen_timestamp,
                    not_modified: true,
                    checked_at_unix: params.now_unix,
                });
            }
            HttpFetchResult::RateLimited {
                retry_after_secs,
                status,
            } => {
                return Err(UpdateError::RateLimited {
                    status,
                    retry_after_secs,
                });
            }
            HttpFetchResult::HttpError { status } => {
                return Err(UpdateError::HttpStatus(status));
            }
            HttpFetchResult::Ok { body, etag } => (body, etag),
        };

        let sig_url = format!("{manifest_url}.sig");
        let sig_resp = self.transport.get_bytes(
            &sig_url,
            None,
            self.config.check_timeout,
            manifest::MAX_SIGNATURE_BYTES,
            cancel,
        )?;
        let sig_bytes = match sig_resp {
            HttpFetchResult::Ok { body, .. } => body,
            HttpFetchResult::RateLimited {
                retry_after_secs,
                status,
            } => {
                return Err(UpdateError::RateLimited {
                    status,
                    retry_after_secs,
                });
            }
            HttpFetchResult::HttpError { status } => {
                return Err(UpdateError::HttpStatus(status));
            }
            HttpFetchResult::NotModified { .. } => {
                return Err(UpdateError::Network("unexpected 304 for signature".into()));
            }
        };

        let policy = ManifestPolicy {
            current_version: &self.config.current_version,
            target_os: &self.config.target_os,
            target_arch: &self.config.target_arch,
            desired_kind: self.config.install_mode.desired_asset_kind(),
            allow_prerelease: params.allow_prerelease,
            now_unix: params.now_unix,
            last_seen_seq: params.last_seen_seq,
            last_seen_timestamp: params.last_seen_timestamp,
            trusted_keys: &self.config.trusted_keys,
            allow_insecure_loopback: self.config.allow_insecure_loopback,
        };

        let (manifest, offer) =
            verify_signed_manifest(&manifest_bytes, &sig_bytes, self.crypto.as_ref(), &policy)?;

        Ok(CheckOutcome {
            offer,
            etag,
            manifest_seq: Some(manifest.sequence),
            manifest_timestamp: Some(manifest.published_at_unix),
            not_modified: false,
            checked_at_unix: params.now_unix,
        })
    }

    /// Downloads, verifies (size + SHA-256 + OS signature) from a locked handle, and returns the
    /// staged artifact ready for TOCTOU-free handoff. Refuses mismatched install modes.
    pub fn download_and_verify(
        &self,
        offer: &VerifiedUpdateOffer,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(u64, u64),
        on_begin_verify: &mut dyn FnMut(),
    ) -> Result<(PathBuf, bool), UpdateError> {
        if !self.config.install_mode.supports_in_app_install() {
            return Err(UpdateError::InstallModeMismatch(self.config.install_mode));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        let asset_url = offer.asset.url.trim();
        if !is_allowed_update_url(asset_url, self.config.allow_insecure_loopback) {
            return Err(UpdateError::Manifest(ManifestVerifyError::DisallowedUrl(
                offer.asset.url.clone(),
            )));
        }

        self.staging.ensure_safe_dir(&self.config.staging_dir)?;
        if self.staging.is_reparse_point(&self.config.staging_dir)? {
            return Err(UpdateError::ReparsePointRejected {
                path: self.config.staging_dir.clone(),
            });
        }

        let staged_path = self.config.staging_dir.join(&offer.asset.filename);
        let tmp_path = self
            .config
            .staging_dir
            .join(format!("{}.partial", offer.asset.filename));

        for p in [&staged_path, &tmp_path] {
            if self.staging.is_reparse_point(p)? {
                return Err(UpdateError::ReparsePointRejected { path: p.clone() });
            }
        }
        self.staging.remove_file_best_effort(&tmp_path);
        self.staging.remove_file_best_effort(&staged_path);

        let mut writer = self.staging.create_staging_writer(&tmp_path)?;
        let expected_size = offer.asset.size_bytes;
        let mut received = 0u64;

        let dl_res = self.transport.download_stream(
            asset_url,
            self.config.download_timeout,
            expected_size,
            cancel,
            &mut |chunk| {
                if cancel.load(Ordering::Acquire) {
                    return Err(UpdateError::Cancelled);
                }
                let next = received
                    .checked_add(chunk.len() as u64)
                    .ok_or(UpdateError::Oversized)?;
                if next > expected_size {
                    return Err(UpdateError::SizeMismatch {
                        expected: expected_size,
                        actual: next,
                    });
                }
                writer
                    .write_all(chunk)
                    .map_err(|e| UpdateError::Io(e.to_string()))?;
                received = next;
                on_progress(received, expected_size);
                Ok(())
            },
        );
        if let Err(err) = dl_res {
            drop(writer);
            self.staging.remove_file_best_effort(&tmp_path);
            return Err(err);
        }
        if let Err(err) = writer.flush() {
            drop(writer);
            self.staging.remove_file_best_effort(&tmp_path);
            return Err(UpdateError::Io(err.to_string()));
        }
        drop(writer);

        if received != expected_size {
            self.staging.remove_file_best_effort(&tmp_path);
            return Err(UpdateError::SizeMismatch {
                expected: expected_size,
                actual: received,
            });
        }

        // Rename into final staged path only after full byte count arrived, then re-verify under lock.
        if let Err(err) = std::fs::rename(&tmp_path, &staged_path) {
            self.staging.remove_file_best_effort(&tmp_path);
            return Err(UpdateError::Io(err.to_string()));
        }

        on_begin_verify();
        let auth_verified = match self.verify_locked_artifact(&staged_path, offer) {
            Ok((_locked, verified)) => verified,
            Err(err) => {
                self.staging.remove_file_best_effort(&staged_path);
                return Err(err);
            }
        };

        Ok((staged_path, auth_verified))
    }

    /// Re-verifies staged file under an exclusive read-only handle and immediately spawns the installer
    /// while holding the lock open (closing verify-to-exec TOCTOU).
    pub fn verify_and_launch_installer(
        &self,
        staged_path: &Path,
        offer: &VerifiedUpdateOffer,
    ) -> Result<(), UpdateError> {
        if !self.config.install_mode.supports_in_app_install() {
            return Err(UpdateError::InstallModeMismatch(self.config.install_mode));
        }
        if self.staging.is_reparse_point(&self.config.staging_dir)? {
            return Err(UpdateError::ReparsePointRejected {
                path: self.config.staging_dir.clone(),
            });
        }
        let (locked, _auth) = self.verify_locked_artifact(staged_path, offer)?;
        self.staging.spawn_verified_installer(locked.as_ref())
    }

    fn verify_locked_artifact(
        &self,
        staged_path: &Path,
        offer: &VerifiedUpdateOffer,
    ) -> Result<(Box<dyn LockedStagedFile>, bool), UpdateError> {
        if self.staging.is_reparse_point(staged_path)? {
            return Err(UpdateError::ReparsePointRejected {
                path: staged_path.to_path_buf(),
            });
        }
        let mut locked = self.staging.open_locked_for_verify(staged_path)?;
        let actual_len = locked.len()?;
        if actual_len != offer.asset.size_bytes {
            return Err(UpdateError::SizeMismatch {
                expected: offer.asset.size_bytes,
                actual: actual_len,
            });
        }
        let actual_hash = locked.read_and_hash(self.crypto.as_ref())?;
        if !ct_eq(&actual_hash, &offer.expected_sha256) {
            return Err(UpdateError::HashMismatch);
        }
        let sign_outcome = self.codesign.verify_installer(
            locked.path(),
            offer.asset.authenticode_required,
            offer.asset.authenticode_thumbprint.as_deref(),
            offer.asset.macos_team_id.as_deref(),
        )?;
        Ok((locked, sign_outcome == CodeSignOutcome::Verified))
    }

    pub fn cleanup_staging(&self, protected_dirs: &[&Path]) -> usize {
        cleanup_staging_dir(
            self.staging.as_ref(),
            &self.config.staging_dir,
            protected_dirs,
        )
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub fn default_engine(current_version: SemVer, install_mode: InstallMode) -> UpdateEngine {
    let config = UpdateConfig::production(current_version, install_mode);
    #[cfg(windows)]
    {
        UpdateEngine::new(
            config,
            Box::new(windows_backend::WinHttpTransport::new(false)),
            Box::new(windows_backend::WinCryptoProvider),
            Box::new(windows_backend::WinAuthenticodeVerifier),
            Box::new(windows_backend::WinStagingGuard),
        )
    }
    #[cfg(target_os = "macos")]
    {
        UpdateEngine::new(
            config,
            Box::new(macos_backend::NsUrlSessionTransport::new(false)),
            Box::new(macos_backend::MacCryptoProvider),
            Box::new(macos_backend::MacCodeSignVerifier),
            Box::new(macos_backend::PosixStagingGuard),
        )
    }
}
