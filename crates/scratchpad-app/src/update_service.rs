use async_channel::{Receiver, Sender};
use scratchpad_storage::AppSettings;
use std::path::PathBuf;

pub const DEFAULT_RELEASES_PAGE_URL: &str = "https://github.com/aemreaydin/Scratchpad/releases";

#[cfg(any(windows, target_os = "macos"))]
pub use scratchpad_platform::update::{
    InstallMode, PostUpdateHandoff, ReconcileOutcome, SemVer, UpdateErrorKind, UpdateEvent,
    UpdateState, VerifiedUpdateOffer, cleanup_staging_dir, default_staging_dir, now_unix_secs,
    reconcile_post_update, transition_state,
};

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum InstallMode {
    WindowsPortable,
    MacOsBundle,
    DevBuild,
    Unsupported,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl InstallMode {
    pub fn supports_in_app_install(self) -> bool {
        false
    }

    pub fn label(self) -> &'static str {
        "Unsupported build"
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorKind {
    InstallModeMismatch,
    Verification,
    HashMismatch,
    CodeSignature,
    ReparsePoint,
    RateLimited,
}

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdateOffer {
    pub version: String,
    pub release_url: String,
    pub release_notes: String,
    pub size_bytes: u64,
}

#[cfg(not(any(windows, target_os = "macos")))]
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

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEvent {
    Reset,
    AcknowledgeUpdated,
    PostUpdateConfirmed {
        from_version: Option<String>,
        version: String,
    },
    Fail {
        kind: UpdateErrorKind,
        message: String,
        retryable: bool,
        fallback_url: String,
    },
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn transition_state(current: &UpdateState, event: UpdateEvent) -> UpdateState {
    match event {
        UpdateEvent::Reset => UpdateState::Idle,
        UpdateEvent::AcknowledgeUpdated => match current {
            UpdateState::JustUpdated { .. } => UpdateState::Idle,
            other => other.clone(),
        },
        UpdateEvent::PostUpdateConfirmed {
            from_version,
            version,
        } => UpdateState::JustUpdated {
            from_version,
            version,
        },
        UpdateEvent::Fail {
            kind,
            message,
            retryable,
            fallback_url,
        } => UpdateState::Error {
            kind,
            message,
            retryable,
            fallback_url,
        },
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostUpdateHandoff {
    pub from_version: String,
    pub target_version: String,
    pub staged_filename: Option<String>,
}

#[cfg(not(any(windows, target_os = "macos")))]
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

#[cfg(not(any(windows, target_os = "macos")))]
pub fn reconcile_post_update(
    _current_version: &str,
    _last_run_version: Option<&str>,
    _handoff: Option<&PostUpdateHandoff>,
) -> ReconcileOutcome {
    ReconcileOutcome::NoChange
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug, Clone)]
pub struct UpdateCheckMetadata {
    pub checked_at_unix: i64,
    pub etag: Option<String>,
    pub manifest_seq: Option<u64>,
    pub manifest_timestamp: Option<i64>,
}

pub enum UpdateUiMessage {
    Event(UpdateEvent),
    PersistCheckMeta(UpdateCheckMetadata),
    PrepareAndInstall {
        staged_path: PathBuf,
        offer: Box<VerifiedUpdateOffer>,
    },
    RequestQuit,
}

pub trait UpdateController: Send + Sync {
    fn install_mode(&self) -> InstallMode;
    fn current_version(&self) -> &str;
    fn start_check(&self, settings: &AppSettings, manual: bool, tx: Sender<UpdateUiMessage>);
    fn start_download(&self, offer: VerifiedUpdateOffer, tx: Sender<UpdateUiMessage>);
    fn start_install(
        &self,
        staged_path: PathBuf,
        offer: VerifiedUpdateOffer,
        tx: Sender<UpdateUiMessage>,
    );
    fn cancel(&self);
    fn open_external_url(&self, url: &str) -> bool;
}

#[cfg(any(windows, target_os = "macos"))]
pub use platform_impl::LiveUpdateController;

#[cfg(any(windows, target_os = "macos"))]
mod platform_impl {
    use super::*;
    use scratchpad_platform::current::open_url_safe;
    use scratchpad_platform::update::{
        CheckParams, SemVer, UpdateEngine, UpdateError, default_engine, detect_install_mode,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    pub struct LiveUpdateController {
        install_mode: InstallMode,
        current_version_str: String,
        engine: Arc<UpdateEngine>,
        active_gen: Arc<AtomicU64>,
        active_cancel: parking_lot::Mutex<Option<Arc<AtomicBool>>>,
    }

    impl LiveUpdateController {
        pub fn from_env() -> Self {
            let install_mode = detect_install_mode();
            let raw_ver = env!("SCRATCHPAD_VERSION");
            let parsed = SemVer::parse(raw_ver).unwrap_or(SemVer {
                major: 0,
                minor: 0,
                patch: 0,
                pre: Vec::new(),
            });
            let engine = Arc::new(default_engine(parsed, install_mode));
            Self {
                install_mode,
                current_version_str: raw_ver.to_owned(),
                engine,
                active_gen: Arc::new(AtomicU64::new(0)),
                active_cancel: parking_lot::Mutex::new(None),
            }
        }

        pub fn should_auto_check(settings: &AppSettings, now_unix: i64) -> bool {
            if !settings.auto_check_updates {
                return false;
            }
            const DAY_SECS: i64 = 24 * 60 * 60;
            const SKEW_TOLERANCE_SECS: i64 = 3600;
            match settings.last_update_check_unix {
                None => true,
                // If the clock jumped backward by more than an hour, don't suppress checks indefinitely.
                Some(last) if last > now_unix.saturating_add(SKEW_TOLERANCE_SECS) => true,
                Some(last) => now_unix.saturating_sub(last) >= DAY_SECS,
            }
        }

        pub fn cleanup_staging(&self, protected_dirs: &[&std::path::Path]) -> usize {
            self.engine.cleanup_staging(protected_dirs)
        }

        fn begin_op(&self) -> (u64, Arc<AtomicBool>) {
            let mut slot = self.active_cancel.lock();
            if let Some(prev) = slot.take() {
                prev.store(true, Ordering::Release);
            }
            let next_gen = self.active_gen.fetch_add(1, Ordering::AcqRel) + 1;
            let flag = Arc::new(AtomicBool::new(false));
            *slot = Some(flag.clone());
            (next_gen, flag)
        }

        fn is_current(active_gen: &AtomicU64, op_gen: u64) -> bool {
            active_gen.load(Ordering::Acquire) == op_gen
        }
    }

    impl UpdateController for LiveUpdateController {
        fn install_mode(&self) -> InstallMode {
            self.install_mode
        }

        fn current_version(&self) -> &str {
            &self.current_version_str
        }

        fn start_check(&self, settings: &AppSettings, manual: bool, tx: Sender<UpdateUiMessage>) {
            let engine = self.engine.clone();
            let active_gen = self.active_gen.clone();
            let (op_gen, cancel) = self.begin_op();
            let allow_pre = settings.prerelease_updates;
            let last_etag = if manual {
                None
            } else {
                settings.last_update_etag.clone()
            };
            let last_seq = settings.last_seen_manifest_seq;
            let last_ts = settings.last_seen_manifest_timestamp;
            let skipped = (!manual)
                .then(|| settings.skipped_update_version.clone())
                .flatten();
            let fallback_url = engine.config.releases_page_url.clone();

            let _ = tx.try_send(UpdateUiMessage::Event(UpdateEvent::StartCheck));
            let _ = std::thread::Builder::new()
                .name("ScratchpadUpdateCheck".to_owned())
                .spawn(move || {
                    let now = now_unix_secs();
                    let params = CheckParams {
                        allow_prerelease: allow_pre,
                        last_etag: last_etag.as_deref(),
                        last_seen_seq: last_seq,
                        last_seen_timestamp: last_ts,
                        now_unix: now,
                    };
                    let res = engine.check_for_updates(&params, &cancel);
                    if !Self::is_current(&active_gen, op_gen) {
                        return;
                    }
                    match res {
                        Ok(outcome) => {
                            let offer_is_skipped = outcome.offer.as_ref().is_some_and(|o| {
                                skipped.as_deref() == Some(o.version.to_string().as_str())
                            });
                            let persist_etag = if outcome.offer.is_none() || offer_is_skipped {
                                outcome.etag.clone()
                            } else {
                                None
                            };
                            let _ = tx.send_blocking(UpdateUiMessage::PersistCheckMeta(
                                UpdateCheckMetadata {
                                    checked_at_unix: outcome.checked_at_unix,
                                    etag: persist_etag,
                                    manifest_seq: outcome.manifest_seq,
                                    manifest_timestamp: outcome.manifest_timestamp,
                                },
                            ));
                            match outcome.offer {
                                Some(offer) if !offer_is_skipped => {
                                    let _ = tx.send_blocking(UpdateUiMessage::Event(
                                        UpdateEvent::CheckUpdateAvailable {
                                            offer: Box::new(offer),
                                        },
                                    ));
                                }
                                _ => {
                                    let _ = tx.send_blocking(UpdateUiMessage::Event(
                                        UpdateEvent::CheckUpToDate {
                                            checked_at_unix: outcome.checked_at_unix,
                                            manifest_seq: outcome.manifest_seq,
                                        },
                                    ));
                                }
                            }
                        }
                        Err(UpdateError::Cancelled) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(UpdateEvent::Cancel));
                        }
                        Err(err) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(UpdateEvent::Fail {
                                kind: err.kind(),
                                message: friendly_error_message("check", &err),
                                retryable: err.is_retryable(),
                                fallback_url,
                            }));
                        }
                    }
                });
        }

        fn start_download(&self, offer: VerifiedUpdateOffer, tx: Sender<UpdateUiMessage>) {
            if !self.install_mode.supports_in_app_install() {
                let _ = tx.try_send(UpdateUiMessage::Event(UpdateEvent::Fail {
                    kind: UpdateErrorKind::InstallModeMismatch,
                    message: format!(
                        "{} updates manually from GitHub Releases.",
                        self.install_mode.label()
                    ),
                    retryable: false,
                    fallback_url: offer.release_url,
                }));
                return;
            }
            let engine = self.engine.clone();
            let active_gen = self.active_gen.clone();
            let (op_gen, cancel) = self.begin_op();
            let version = offer.version.to_string();
            let total = offer.asset.size_bytes;
            let fallback_url = offer.release_url.clone();
            let _ = tx.try_send(UpdateUiMessage::Event(UpdateEvent::StartDownload {
                version: version.clone(),
                total_bytes: total,
            }));

            let _ = std::thread::Builder::new()
                .name("ScratchpadUpdateDownload".to_owned())
                .spawn(move || {
                    let mut last_pct = 0u64;
                    let mut last_emit = Instant::now();
                    let mut on_progress = |got: u64, total_bytes: u64| {
                        if !Self::is_current(&active_gen, op_gen) {
                            return;
                        }
                        let pct = (got.saturating_mul(100)) / total_bytes.max(1);
                        if got == total_bytes
                            || (pct >= last_pct + 5
                                && last_emit.elapsed() >= Duration::from_millis(120))
                        {
                            last_pct = pct;
                            last_emit = Instant::now();
                            let _ = tx.try_send(UpdateUiMessage::Event(
                                UpdateEvent::DownloadProgress {
                                    bytes_received: got,
                                    total_bytes,
                                },
                            ));
                        }
                    };
                    let mut on_begin_verify = || {
                        if Self::is_current(&active_gen, op_gen) {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(
                                UpdateEvent::BeginVerify {
                                    version: version.clone(),
                                },
                            ));
                        }
                    };
                    let res = engine.download_and_verify(
                        &offer,
                        &cancel,
                        &mut on_progress,
                        &mut on_begin_verify,
                    );
                    if !Self::is_current(&active_gen, op_gen) {
                        return;
                    }
                    match res {
                        Ok((staged_path, auth_verified)) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(
                                UpdateEvent::VerifiedReady {
                                    version,
                                    staged_path,
                                    authenticode_verified: auth_verified,
                                    release_url: fallback_url,
                                },
                            ));
                        }
                        Err(UpdateError::Cancelled) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(UpdateEvent::Cancel));
                        }
                        Err(err) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(UpdateEvent::Fail {
                                kind: err.kind(),
                                message: friendly_error_message("download", &err),
                                retryable: err.is_retryable(),
                                fallback_url,
                            }));
                        }
                    }
                });
        }

        fn start_install(
            &self,
            staged_path: PathBuf,
            offer: VerifiedUpdateOffer,
            tx: Sender<UpdateUiMessage>,
        ) {
            let engine = self.engine.clone();
            let active_gen = self.active_gen.clone();
            let (op_gen, _cancel) = self.begin_op();
            let version = offer.version.to_string();
            let fallback_url = offer.release_url.clone();
            let _ = tx.try_send(UpdateUiMessage::Event(UpdateEvent::BeginInstall {
                version,
            }));
            let _ = std::thread::Builder::new()
                .name("ScratchpadUpdateInstall".to_owned())
                .spawn(move || {
                    let res = engine.verify_and_launch_installer(&staged_path, &offer);
                    if !Self::is_current(&active_gen, op_gen) {
                        return;
                    }
                    match res {
                        Ok(()) => {
                            let _ = tx.send_blocking(UpdateUiMessage::RequestQuit);
                        }
                        Err(err) => {
                            let _ = tx.send_blocking(UpdateUiMessage::Event(UpdateEvent::Fail {
                                kind: err.kind(),
                                message: friendly_error_message("install", &err),
                                retryable: false,
                                fallback_url,
                            }));
                        }
                    }
                });
        }

        fn cancel(&self) {
            self.active_gen.fetch_add(1, Ordering::AcqRel);
            if let Some(prev) = self.active_cancel.lock().take() {
                prev.store(true, Ordering::Release);
            }
        }

        fn open_external_url(&self, url: &str) -> bool {
            let candidate = if url.trim().is_empty() {
                DEFAULT_RELEASES_PAGE_URL
            } else {
                url
            };
            if !scratchpad_platform::update::is_allowed_update_url(candidate, false) {
                return open_url_safe(DEFAULT_RELEASES_PAGE_URL);
            }
            open_url_safe(candidate)
        }
    }

    fn friendly_error_message(phase: &str, err: &UpdateError) -> String {
        match err {
            UpdateError::RateLimited {
                retry_after_secs: Some(s),
                ..
            } => format!("Rate limited by GitHub. Try again in {s}s or open Releases."),
            UpdateError::RateLimited { .. } => {
                "Rate limited by GitHub. Try again later or open Releases.".to_owned()
            }
            UpdateError::Timeout => {
                format!("Update {phase} timed out. Check your connection and retry.")
            }
            UpdateError::Manifest(_) => {
                "Update manifest failed verification and was rejected.".to_owned()
            }
            UpdateError::HashMismatch => {
                "Downloaded installer failed SHA-256 verification and was discarded.".to_owned()
            }
            UpdateError::CodeSignature(_) => {
                "Installer signature verification failed and the file was discarded.".to_owned()
            }
            UpdateError::ReparsePointRejected { .. } => {
                "Update staging folder is a symlink or reparse point and was rejected.".to_owned()
            }
            UpdateError::HttpStatus(code) => {
                format!("Server returned HTTP {code}. Try again later or open Releases.")
            }
            UpdateError::Network(_) => {
                format!(
                    "Couldn't reach GitHub during update {phase}. Check your connection or download manually."
                )
            }
            UpdateError::Io(_) => {
                format!("Local file error during update {phase}. Retry or download manually.")
            }
            UpdateError::SizeMismatch { .. } | UpdateError::Oversized => {
                "Downloaded installer size did not match the signed manifest.".to_owned()
            }
            UpdateError::InstallModeMismatch(_) => {
                "In-app install is not supported for this build. Download from GitHub Releases."
                    .to_owned()
            }
            UpdateError::Cancelled => "Update cancelled.".to_owned(),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct LiveUpdateController {
    current_version_str: String,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl LiveUpdateController {
    pub fn from_env() -> Self {
        Self {
            current_version_str: env!("SCRATCHPAD_VERSION").to_owned(),
        }
    }

    pub fn should_auto_check(_settings: &AppSettings, _now_unix: i64) -> bool {
        false
    }

    pub fn cleanup_staging(&self, _protected_dirs: &[&std::path::Path]) -> usize {
        0
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl UpdateController for LiveUpdateController {
    fn install_mode(&self) -> InstallMode {
        InstallMode::Unsupported
    }

    fn current_version(&self) -> &str {
        &self.current_version_str
    }

    fn start_check(&self, _settings: &AppSettings, _manual: bool, tx: Sender<UpdateUiMessage>) {
        let _ = tx.try_send(UpdateUiMessage::Event(UpdateEvent::Fail {
            kind: UpdateErrorKind::InstallModeMismatch,
            message: "In-app update checking is currently available on Windows and macOS only."
                .to_owned(),
            retryable: false,
            fallback_url: DEFAULT_RELEASES_PAGE_URL.to_owned(),
        }));
    }

    fn start_download(&self, _offer: VerifiedUpdateOffer, _tx: Sender<UpdateUiMessage>) {}

    fn start_install(
        &self,
        _staged_path: PathBuf,
        _offer: VerifiedUpdateOffer,
        _tx: Sender<UpdateUiMessage>,
    ) {
    }

    fn cancel(&self) {}

    fn open_external_url(&self, url: &str) -> bool {
        let candidate = if url.trim().is_empty() {
            DEFAULT_RELEASES_PAGE_URL
        } else {
            url
        };
        scratchpad_platform::current::open_url_safe(candidate)
    }
}

pub fn new_update_channel() -> (Sender<UpdateUiMessage>, Receiver<UpdateUiMessage>) {
    async_channel::bounded(32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_disable_auto_check_zero_startup_network() {
        let defaults = AppSettings::default();
        assert!(!defaults.auto_check_updates);
        assert!(!LiveUpdateController::should_auto_check(
            &defaults,
            1_800_000_000
        ));
        assert!(!LiveUpdateController::should_auto_check(&defaults, 0));

        #[cfg(any(windows, target_os = "macos"))]
        {
            let mut opted_in = defaults;
            opted_in.auto_check_updates = true;
            assert!(LiveUpdateController::should_auto_check(
                &opted_in,
                1_800_000_000
            ));
            opted_in.last_update_check_unix = Some(1_800_000_000);
            assert!(!LiveUpdateController::should_auto_check(
                &opted_in,
                1_800_003_600
            ));
            assert!(LiveUpdateController::should_auto_check(
                &opted_in,
                1_800_086_400
            ));
        }
    }
}
