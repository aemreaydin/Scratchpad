use crate::error::{StorageError, StorageResult};
use crate::fs_ops::{FsOps, LockGuard};
use crate::store::{CommitStats, DurableDocStore, StoreConfig, now_unix_ms, retry_io};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const LEGACY_SLOT_COUNT: usize = 5;
pub const SETTINGS_SCHEMA_VERSION: u32 = 2;
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
#[cfg(windows)]
pub const DEFAULT_FONT_FAMILY: &str = "Segoe UI Variable Text";
#[cfg(not(windows))]
pub const DEFAULT_FONT_FAMILY: &str = ".SystemUIFont";
pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const MIN_FONT_SIZE: f32 = 11.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_FONT_WEIGHT: u16 = 400;
pub const MIN_FONT_WEIGHT: u16 = 300;
pub const MAX_FONT_WEIGHT: u16 = 700;
pub const DEFAULT_CONTENT_MAX_WIDTH: f32 = 540.0;
pub const MIN_CONTENT_MAX_WIDTH: f32 = 320.0;
pub const MAX_CONTENT_MAX_WIDTH: f32 = 1200.0;
pub const DEFAULT_WINDOW_WIDTH: f32 = 580.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 440.0;
pub const MIN_WINDOW_WIDTH: f32 = 320.0;
pub const MIN_WINDOW_HEIGHT: f32 = 226.0;
/// Sanity ceiling rejecting corrupted/infinite floats while allowing full 4K/5K/8K monitors.
pub const MAX_WINDOW_DIMENSION: f32 = 16384.0;

const LEGACY_BACKUP_PREFIX: &str = "backup-legacy-v1-";
const BACKUP_DONE_MARKER: &str = "backup.done";
const MANIFEST_STEM: &str = "manifest";
const META_STEM: &str = "meta";

pub fn is_safe_tab_id(raw: &str) -> bool {
    is_safe_storage_id(raw, &["META", "MANIFEST"])
}

fn is_safe_storage_id(raw: &str, extra_reserved: &[&str]) -> bool {
    let len = raw.len();
    if len == 0 || len > 64 {
        return false;
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return false;
    }
    let upper = raw.to_ascii_uppercase();
    if extra_reserved.contains(&upper.as_str()) {
        return false;
    }
    !matches!(
        upper.as_str(),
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

fn parse_tab_seq_suffix(id: &str) -> Option<u64> {
    id.strip_prefix("tab-")
        .or_else(|| id.strip_prefix("slot-"))
        .and_then(|s| s.parse::<u64>().ok())
}

pub const THEME_ID_DARK: &str = "dark";
pub const THEME_ID_LIGHT: &str = "light";
pub const THEME_ID_PAPER: &str = "paper";
pub const THEME_ID_HIGH_CONTRAST: &str = "high_contrast";
pub const CUSTOM_THEME_PREFIX: &str = "custom:";

pub fn is_valid_theme_id(raw: &str) -> bool {
    let slug = raw.strip_prefix(CUSTOM_THEME_PREFIX).unwrap_or(raw);
    if !is_safe_storage_id(slug, &[]) {
        return false;
    }
    raw.bytes().all(|b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' || b == b':'
    })
}

/// Stable string-backed theme identifier.
/// Bundled themes use bare slugs (e.g. `"dark"`, `"catppuccin_mocha"`).
/// User-supplied disk themes use `"custom:<slug>"`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThemeId(String);

impl Default for ThemeId {
    fn default() -> Self {
        Self::dark()
    }
}

impl Serialize for ThemeId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThemeId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let val = serde_json::Value::deserialize(deserializer)?;
        Ok(match val {
            serde_json::Value::String(s) => Self::from_raw(&s),
            _ => Self::dark(),
        })
    }
}

impl std::fmt::Display for ThemeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ThemeId {
    pub fn dark() -> Self {
        Self(THEME_ID_DARK.to_owned())
    }

    pub fn light() -> Self {
        Self(THEME_ID_LIGHT.to_owned())
    }

    pub fn paper() -> Self {
        Self(THEME_ID_PAPER.to_owned())
    }

    pub fn high_contrast() -> Self {
        Self(THEME_ID_HIGH_CONTRAST.to_owned())
    }

    pub fn custom(slug: &str) -> Option<Self> {
        let candidate = format!("{CUSTOM_THEME_PREFIX}{}", slug.trim().to_ascii_lowercase());
        is_valid_theme_id(&candidate).then_some(Self(candidate))
    }

    pub fn from_raw(raw: &str) -> Self {
        let norm = raw.trim().to_ascii_lowercase();
        if is_valid_theme_id(&norm) {
            Self(norm)
        } else {
            Self::dark()
        }
    }

    pub fn as_str(&self) -> &str {
        if is_valid_theme_id(&self.0) {
            &self.0
        } else {
            THEME_ID_DARK
        }
    }

    pub fn is_high_contrast(&self) -> bool {
        self.as_str() == THEME_ID_HIGH_CONTRAST
    }

    pub fn is_custom(&self) -> bool {
        self.as_str().starts_with(CUSTOM_THEME_PREFIX)
    }

    pub fn custom_slug(&self) -> Option<&str> {
        self.as_str().strip_prefix(CUSTOM_THEME_PREFIX)
    }

    pub fn normalized(self) -> Self {
        Self::from_raw(&self.0)
    }

    /// Resolves against a live catalog predicate, falling back to `dark` for unknown/removed IDs.
    pub fn resolve_known(self, is_known: impl Fn(&str) -> bool) -> Self {
        let norm = self.normalized();
        if is_known(norm.as_str()) {
            norm
        } else {
            Self::dark()
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowCorner {
    #[default]
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
    Center,
    Free,
    #[serde(other)]
    Unknown,
}

impl WindowCorner {
    pub fn normalized(self) -> Self {
        match self {
            Self::Unknown => Self::BottomLeft,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self.normalized() {
            Self::BottomLeft => "Bottom-left",
            Self::BottomRight => "Bottom-right",
            Self::TopLeft => "Top-left",
            Self::TopRight => "Top-right",
            Self::Center => "Center",
            Self::Free => "Free",
            Self::Unknown => "Bottom-left",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedWindowPos {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub version: u32,
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    /// `0.0` means auto/full window width; otherwise clamped to `320.0..=1200.0`.
    pub content_max_width: f32,
    pub theme_id: ThemeId,
    pub window_corner: WindowCorner,
    pub launch_at_login: bool,
    pub auto_check_updates: bool,
    pub prerelease_updates: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_update_check_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_update_etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_manifest_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_manifest_timestamp: Option<i64>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_SCHEMA_VERSION,
            font_family: DEFAULT_FONT_FAMILY.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            font_weight: DEFAULT_FONT_WEIGHT,
            content_max_width: DEFAULT_CONTENT_MAX_WIDTH,
            theme_id: ThemeId::dark(),
            window_corner: WindowCorner::BottomLeft,
            launch_at_login: false,
            auto_check_updates: false,
            prerelease_updates: false,
            skipped_update_version: None,
            last_update_check_unix: None,
            last_update_etag: None,
            last_seen_manifest_seq: None,
            last_seen_manifest_timestamp: None,
        }
    }
}

fn is_disallowed_format_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

fn sanitize_update_string(opt: Option<String>, max_len: usize) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty()
            || trimmed.len() > max_len
            || trimmed.chars().any(is_disallowed_format_char)
        {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

/// Validates and normalizes a strict pure SemVer string (no `+build`, ASCII only, length-capped).
pub fn sanitize_semver_string(raw: &str) -> Option<String> {
    if raw.chars().any(is_disallowed_format_char) {
        return None;
    }
    let trimmed = raw.trim();
    let s = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if s.is_empty()
        || s.len() > 64
        || s.contains('+')
        || !s.bytes().all(|b| (0x21..=0x7E).contains(&b))
    {
        return None;
    }
    let (core, pre_raw) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let mut parts = core.split('.');
    for _ in 0..3 {
        let p = parts.next()?;
        if p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || (p.len() > 1 && p.starts_with('0'))
        {
            return None;
        }
        p.parse::<u64>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    if let Some(p) = pre_raw {
        if p.is_empty() {
            return None;
        }
        let mut count = 0usize;
        for ident in p.split('.') {
            count += 1;
            if count > 8
                || ident.is_empty()
                || ident.len() > 32
                || !ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            if ident.bytes().all(|b| b.is_ascii_digit()) {
                if ident.len() > 1 && ident.starts_with('0') {
                    return None;
                }
                ident.parse::<u64>().ok()?;
            }
        }
    }
    Some(s.to_owned())
}

fn is_safe_installer_filename(name: &str) -> bool {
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
    if matches!(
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
    ) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".exe") || lower.ends_with(".zip") || lower.ends_with(".dmg")
}

fn sanitize_section_slug(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty()
            || trimmed.len() > 32
            || !trimmed
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

fn sanitize_non_negative_ts(opt: Option<i64>) -> Option<i64> {
    opt.filter(|&v| v >= 0)
}

impl AppSettings {
    pub fn sanitized(mut self) -> Self {
        self.version = SETTINGS_SCHEMA_VERSION;
        let trimmed = self.font_family.trim();
        if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) || trimmed.len() > 128 {
            self.font_family = DEFAULT_FONT_FAMILY.to_owned();
        } else {
            self.font_family = trimmed.to_owned();
        }
        self.font_size = if self.font_size.is_finite() {
            self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        };
        let clamped_w = self.font_weight.clamp(MIN_FONT_WEIGHT, MAX_FONT_WEIGHT);
        self.font_weight = ((clamped_w + 50) / 100) * 100;
        self.content_max_width = if !self.content_max_width.is_finite() {
            DEFAULT_CONTENT_MAX_WIDTH
        } else if self.content_max_width <= 0.0 {
            0.0
        } else {
            self.content_max_width
                .clamp(MIN_CONTENT_MAX_WIDTH, MAX_CONTENT_MAX_WIDTH)
        };
        self.theme_id = self.theme_id.normalized();
        self.window_corner = self.window_corner.normalized();
        self.skipped_update_version = self
            .skipped_update_version
            .and_then(|v| sanitize_semver_string(&v));
        self.last_update_etag = sanitize_update_string(self.last_update_etag, 256);
        self.last_update_check_unix = sanitize_non_negative_ts(self.last_update_check_unix);
        self.last_seen_manifest_timestamp =
            sanitize_non_negative_ts(self.last_seen_manifest_timestamp);
        self
    }

    /// Sanitizes settings while also falling back unknown/removed theme IDs to `dark`.
    pub fn sanitized_with_known_themes(mut self, is_known: impl Fn(&str) -> bool) -> Self {
        self = self.sanitized();
        self.theme_id = self.theme_id.resolve_known(is_known);
        self
    }
}

/// Ephemeral local-only receipt written immediately before launching an in-app installer
/// and consumed once on next startup. Contains zero document content, paths, URLs, or IDs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UpdateHandoffReceipt {
    pub from_version: String,
    pub target_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_filename: Option<String>,
    pub popup_visible: bool,
    pub settings_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_anchor: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_y: Option<f32>,
}

impl UpdateHandoffReceipt {
    pub fn sanitized(mut self) -> Option<Self> {
        self.from_version = sanitize_semver_string(&self.from_version)?;
        self.target_version = sanitize_semver_string(&self.target_version)?;
        self.staged_filename = self
            .staged_filename
            .filter(|name| is_safe_installer_filename(name));
        self.settings_section = sanitize_section_slug(self.settings_section);
        self.active_tab_id = self.active_tab_id.filter(|id| is_safe_tab_id(id));
        self.cursor_offset = self.cursor_offset.filter(|&n| n <= crate::MAX_DOC_BYTES);
        self.selection_anchor = self.selection_anchor.filter(|&n| n <= crate::MAX_DOC_BYTES);
        self.scroll_y = self
            .scroll_y
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v.min(1_000_000.0));
        Some(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppMetadata {
    /// Legacy v1 index kept only for migrating pre-manifest metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_slot: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    pub pinned: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub manual_window_pos: Option<SavedWindowPos>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_handoff: Option<UpdateHandoffReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_notice_version: Option<String>,
    pub settings: AppSettings,
}

impl Default for AppMetadata {
    fn default() -> Self {
        Self {
            active_slot: None,
            active_tab_id: None,
            pinned: false,
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            manual_window_pos: None,
            last_run_version: None,
            pending_update_handoff: None,
            pending_update_notice_version: None,
            settings: AppSettings::default(),
        }
    }
}

impl AppMetadata {
    pub fn sanitized(mut self) -> Self {
        self.active_tab_id = self.active_tab_id.filter(|id| is_safe_tab_id(id));
        self.window_width = if self.window_width.is_finite() && self.window_width > 0.0 {
            self.window_width
                .clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_DIMENSION)
        } else {
            DEFAULT_WINDOW_WIDTH
        };
        self.window_height = if self.window_height.is_finite() && self.window_height > 0.0 {
            self.window_height
                .clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_DIMENSION)
        } else {
            DEFAULT_WINDOW_HEIGHT
        };
        self.last_run_version = self
            .last_run_version
            .and_then(|v| sanitize_semver_string(&v));
        self.pending_update_handoff = self
            .pending_update_handoff
            .and_then(UpdateHandoffReceipt::sanitized);
        self.pending_update_notice_version = self
            .pending_update_notice_version
            .and_then(|v| sanitize_semver_string(&v));
        self.settings = self.settings.sanitized();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabManifest {
    pub version: u32,
    pub active_tab_id: String,
    pub next_tab_seq: u64,
    pub tabs: Vec<TabRecord>,
    #[serde(default)]
    pub migrated_from_legacy_v1: bool,
}

impl Default for TabManifest {
    fn default() -> Self {
        Self {
            version: MANIFEST_SCHEMA_VERSION,
            active_tab_id: "tab-1".to_owned(),
            next_tab_seq: 2,
            tabs: vec![TabRecord {
                id: "tab-1".to_owned(),
                title: None,
            }],
            migrated_from_legacy_v1: false,
        }
    }
}

impl TabManifest {
    pub fn sanitized(mut self) -> Self {
        self.version = MANIFEST_SCHEMA_VERSION;
        let mut seen = HashSet::new();
        let mut clean_tabs = Vec::with_capacity(self.tabs.len());
        let mut max_seq = self.next_tab_seq.saturating_sub(1);
        for mut rec in self.tabs {
            if !is_safe_tab_id(&rec.id) || !seen.insert(rec.id.to_ascii_lowercase()) {
                continue;
            }
            rec.title = rec.title.and_then(|t| {
                let norm = t.split_whitespace().collect::<Vec<_>>().join(" ");
                (!norm.is_empty()).then_some(norm)
            });
            if let Some(seq) = parse_tab_seq_suffix(&rec.id) {
                max_seq = max_seq.max(seq);
            }
            clean_tabs.push(rec);
        }
        if clean_tabs.is_empty() {
            let fallback_seq = max_seq.saturating_add(1).max(1);
            let id = format!("tab-{fallback_seq}");
            max_seq = fallback_seq;
            clean_tabs.push(TabRecord { id, title: None });
        }
        self.tabs = clean_tabs;
        self.next_tab_seq = max_seq.saturating_add(1).max(1);
        if !self.tabs.iter().any(|t| t.id == self.active_tab_id) {
            self.active_tab_id = self.tabs[0].id.clone();
        }
        self
    }

    pub fn allocate_id(&mut self) -> String {
        loop {
            let candidate = format!("tab-{}", self.next_tab_seq.max(1));
            self.next_tab_seq = self.next_tab_seq.max(1).saturating_add(1);
            if !self.tabs.iter().any(|t| t.id == candidate) {
                return candidate;
            }
        }
    }
}

/// OS-agnostic persistence trait seam consumed by the application layer.
pub trait StorageBackend: Send {
    fn load_tabs(&self) -> Vec<(TabRecord, String)>;
    fn active_tab_id(&self) -> &str;
    fn commit_tab(&mut self, id: &str, markdown: &str) -> StorageResult<CommitStats>;
    fn flush_all_urgent(
        &mut self,
        tabs: &[(String, String)],
        active_tab_id: &str,
        metadata: Option<&AppMetadata>,
    ) -> StorageResult<Vec<String>>;
    fn checkpoint_all(&mut self) -> StorageResult<()>;
    fn create_tab(
        &mut self,
        title: Option<String>,
        markdown: &str,
        activate: bool,
    ) -> StorageResult<TabRecord>;
    fn close_tab(
        &mut self,
        id: &str,
        replacement_if_last: bool,
    ) -> StorageResult<(String, Option<TabRecord>)>;
    fn rename_tab(&mut self, id: &str, title: Option<String>) -> StorageResult<()>;
    fn reorder_tabs(&mut self, ordered_ids: &[String], active_tab_id: &str) -> StorageResult<()>;
    fn set_active_tab(&mut self, id: &str) -> StorageResult<()>;
    fn load_metadata(&self) -> AppMetadata;
    fn save_metadata(&mut self, meta: &AppMetadata) -> StorageResult<()>;
}

/// Dynamic multi-tab workspace storage managing a crash-safe manifest, per-tab WAL stores,
/// app metadata, and one-time atomic migration from legacy `slot-1..slot-5` stores.
pub struct WorkspaceStorage {
    fs: Arc<dyn FsOps>,
    dir: PathBuf,
    _lock: Box<dyn LockGuard>,
    slot_cfg: StoreConfig,
    tab_stores: BTreeMap<String, DurableDocStore>,
    manifest_store: DurableDocStore,
    manifest: TabManifest,
    meta_store: DurableDocStore,
    metadata: AppMetadata,
    last_migration_backup: Option<PathBuf>,
}

impl WorkspaceStorage {
    pub fn open(dir: impl AsRef<Path>) -> StorageResult<Self> {
        #[cfg(windows)]
        let fs: Arc<dyn FsOps> = Arc::new(crate::win_fs::Win32Fs);
        #[cfg(not(windows))]
        let fs: Arc<dyn FsOps> = Arc::new(crate::fs_ops::posix_fs::PosixFs);

        Self::open_with_fs(fs, dir.as_ref().to_path_buf())
    }

    pub fn open_with_fs(fs: Arc<dyn FsOps>, dir: PathBuf) -> StorageResult<Self> {
        fs.ensure_dir(&dir)
            .map_err(|e| StorageError::classify_io("ensure_dir", e, Some(dir.clone())))?;
        if fs
            .is_reparse_point(&dir)
            .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(dir.clone())))?
        {
            return Err(StorageError::ReparsePointRejected { path: dir });
        }

        let lock_path = dir.join("instance.lock");
        let payload = format!(
            "{{\"pid\":{},\"started_ms\":{}}}",
            std::process::id(),
            now_unix_ms()
        );
        let lock = match fs.acquire_exclusive_lock(&lock_path, payload.as_bytes()) {
            Ok(guard) => guard,
            Err(err) if StorageError::is_retryable_io(&err) => {
                return Err(StorageError::AlreadyLocked { pid: None });
            }
            Err(err) => {
                return Err(StorageError::classify_io(
                    "acquire_lock",
                    err,
                    Some(lock_path),
                ));
            }
        };

        let slot_cfg = StoreConfig {
            acquire_instance_lock: false,
            ..StoreConfig::default()
        };

        let mut meta_store = DurableDocStore::open_with_fs(
            fs.clone(),
            dir.clone(),
            META_STEM.to_owned(),
            slot_cfg.clone(),
        )?;
        let mut metadata = match serde_json::from_str::<AppMetadata>(meta_store.content()) {
            Ok(parsed) => parsed.sanitized(),
            Err(_) if meta_store.content().trim().is_empty() => AppMetadata::default(),
            Err(_) => {
                // Preserve corrupt metadata rather than dropping it silently.
                let raw_path = dir.join(format!("{META_STEM}.md"));
                if let Ok(bytes) = fs.read_all(&raw_path) {
                    let quarantine = dir.join(format!("{META_STEM}.md.corrupt.{}", now_unix_ms()));
                    let tmp = dir.join(format!("{META_STEM}.md.corrupt.{}.tmp", now_unix_ms()));
                    let _ = fs.write_and_atomic_replace(&tmp, &quarantine, &bytes);
                }
                recover_metadata_from_backups(&*fs, &dir).unwrap_or_default()
            }
        };

        let mut manifest_store = DurableDocStore::open_with_fs(
            fs.clone(),
            dir.clone(),
            MANIFEST_STEM.to_owned(),
            slot_cfg.clone(),
        )?;

        let legacy_files = list_legacy_slot_files(&*fs, &dir);
        let existing_manifest = parse_valid_manifest(manifest_store.content())
            .or_else(|| recover_manifest_from_backups(&*fs, &dir));
        let discovered_live_tabs = discover_tab_ids(&*fs, &dir);

        let mut last_migration_backup = find_completed_legacy_backup(&*fs, &dir);

        let (manifest, tab_stores) = if let Some(m) = existing_manifest {
            if !legacy_files.is_empty()
                && m.migrated_from_legacy_v1
                && last_migration_backup.is_some()
            {
                prune_files(&*fs, &legacy_files);
            }
            let stores = open_manifest_tab_stores(&fs, &dir, &slot_cfg, &m)?;
            (m, stores)
        } else if !discovered_live_tabs.is_empty() {
            // Never overwrite live tab-* data with stale legacy slot-* files if manifest was lost.
            let mut merged_ids = discovered_live_tabs;
            let mut stores = BTreeMap::new();
            for id in &merged_ids {
                if !is_safe_tab_id(id) {
                    continue;
                }
                let store = DurableDocStore::open_with_fs(
                    fs.clone(),
                    dir.clone(),
                    id.clone(),
                    slot_cfg.clone(),
                )?;
                stores.insert(id.clone(), store);
            }
            // If a backup marker exists alongside legacy slot-* files, finish any slot that had
            // not yet been materialized before an interrupted migration crash.
            if !legacy_files.is_empty() && last_migration_backup.is_some() {
                for slot_num in 1..=LEGACY_SLOT_COUNT {
                    let tab_id = format!("tab-{slot_num}");
                    if stores.contains_key(&tab_id) {
                        continue;
                    }
                    let stem = format!("slot-{slot_num}");
                    let has_any = legacy_files.iter().any(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with(&format!("{stem}.")))
                    });
                    if !has_any {
                        continue;
                    }
                    let legacy_store = DurableDocStore::open_with_fs(
                        fs.clone(),
                        dir.clone(),
                        stem,
                        slot_cfg.clone(),
                    )?;
                    let body = legacy_store.content().to_owned();
                    if !body.is_empty() {
                        let mut store = DurableDocStore::open_with_fs(
                            fs.clone(),
                            dir.clone(),
                            tab_id.clone(),
                            slot_cfg.clone(),
                        )?;
                        store.commit(&body)?;
                        store.checkpoint()?;
                        stores.insert(tab_id.clone(), store);
                        merged_ids.push(tab_id);
                    }
                }
                merged_ids
                    .sort_by_key(|id| (parse_tab_seq_suffix(id).unwrap_or(u64::MAX), id.clone()));
            }
            let tabs: Vec<TabRecord> = merged_ids
                .into_iter()
                .map(|id| TabRecord { id, title: None })
                .collect();
            let active_tab_id = metadata
                .active_tab_id
                .clone()
                .filter(|aid| tabs.iter().any(|t| &t.id == aid))
                .unwrap_or_else(|| tabs[0].id.clone());
            let recovered = TabManifest {
                version: MANIFEST_SCHEMA_VERSION,
                active_tab_id,
                next_tab_seq: (LEGACY_SLOT_COUNT as u64) + 1,
                tabs,
                migrated_from_legacy_v1: !legacy_files.is_empty(),
            }
            .sanitized();
            let manifest_json =
                serde_json::to_string(&recovered).map_err(|e| StorageError::InvalidData {
                    detail: format!("manifest serialize failed: {e}"),
                })?;
            manifest_store.commit(&manifest_json)?;
            if manifest_store.checkpoint().is_ok()
                && !legacy_files.is_empty()
                && last_migration_backup.is_some()
            {
                prune_files(&*fs, &list_legacy_slot_files(&*fs, &dir));
            }
            (recovered, stores)
        } else if !legacy_files.is_empty() {
            // One-time atomic, idempotent migration from legacy slot-1..slot-5 stores.
            let backup_dir = match last_migration_backup.clone() {
                Some(existing) => existing,
                None => backup_legacy_files(&*fs, &dir, &legacy_files, &slot_cfg)?,
            };
            last_migration_backup = Some(backup_dir.clone());

            let legacy_active_slot = metadata.active_slot.unwrap_or(0);
            let mut surviving_tabs = Vec::new();
            let mut surviving_contents: Vec<(String, String)> = Vec::new();
            let mut active_tab_id: Option<String> = None;

            for slot_num in 1..=LEGACY_SLOT_COUNT {
                let stem = format!("slot-{slot_num}");
                let has_any = legacy_files.iter().any(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&format!("{stem}.")))
                });
                if !has_any {
                    continue;
                }
                let legacy_store =
                    DurableDocStore::open_with_fs(fs.clone(), dir.clone(), stem, slot_cfg.clone())?;
                let body = legacy_store.content().to_owned();
                if !body.is_empty() {
                    let tab_id = format!("tab-{slot_num}");
                    if slot_num - 1 == legacy_active_slot {
                        active_tab_id = Some(tab_id.clone());
                    }
                    surviving_tabs.push(TabRecord {
                        id: tab_id.clone(),
                        title: None,
                    });
                    surviving_contents.push((tab_id, body));
                }
            }

            if surviving_tabs.is_empty() {
                surviving_tabs.push(TabRecord {
                    id: "tab-1".to_owned(),
                    title: None,
                });
                surviving_contents.push(("tab-1".to_owned(), String::new()));
            }

            let chosen_active = active_tab_id
                .filter(|id| surviving_tabs.iter().any(|t| &t.id == id))
                .unwrap_or_else(|| surviving_tabs[0].id.clone());

            // Materialize and checkpoint every new tab store BEFORE committing manifest.
            let mut tab_stores = BTreeMap::new();
            for (tab_id, body) in surviving_contents {
                let mut store = DurableDocStore::open_with_fs(
                    fs.clone(),
                    dir.clone(),
                    tab_id.clone(),
                    slot_cfg.clone(),
                )?;
                if store.content() != body || (store.seq() == 0 && !body.is_empty()) {
                    store.commit(&body)?;
                    store.checkpoint()?;
                }
                tab_stores.insert(tab_id, store);
            }

            // Linearization point: commit & checkpoint manifest atomically.
            let migrated_manifest = TabManifest {
                version: MANIFEST_SCHEMA_VERSION,
                active_tab_id: chosen_active.clone(),
                next_tab_seq: (LEGACY_SLOT_COUNT as u64) + 1,
                tabs: surviving_tabs,
                migrated_from_legacy_v1: true,
            }
            .sanitized();
            let manifest_json = serde_json::to_string(&migrated_manifest).map_err(|e| {
                StorageError::InvalidData {
                    detail: format!("manifest serialize failed: {e}"),
                }
            })?;
            manifest_store.commit(&manifest_json)?;
            manifest_store.checkpoint()?;

            metadata.active_tab_id = Some(chosen_active);
            metadata.active_slot = None;
            if let Ok(meta_json) = serde_json::to_string(&metadata) {
                let _ = meta_store.commit(&meta_json);
                let _ = meta_store.checkpoint();
            }

            // Prune legacy slot files (re-listed so WAL-materialized slot-*.md are included)
            // ONLY after backup.done AND committed manifest exist.
            if fs.exists(&backup_dir.join(BACKUP_DONE_MARKER)) {
                prune_files(&*fs, &list_legacy_slot_files(&*fs, &dir));
            }

            (migrated_manifest, tab_stores)
        } else {
            // Fresh workspace or manifest lost/corrupt beyond backup: recover any discovered tab-* stores.
            let recovered_ids = discover_tab_ids(&*fs, &dir);
            let manifest = if recovered_ids.is_empty() {
                TabManifest::default()
            } else {
                let tabs: Vec<TabRecord> = recovered_ids
                    .into_iter()
                    .map(|id| TabRecord { id, title: None })
                    .collect();
                let active_tab_id = metadata
                    .active_tab_id
                    .clone()
                    .filter(|aid| tabs.iter().any(|t| &t.id == aid))
                    .unwrap_or_else(|| tabs[0].id.clone());
                TabManifest {
                    version: MANIFEST_SCHEMA_VERSION,
                    active_tab_id,
                    next_tab_seq: 1,
                    tabs,
                    migrated_from_legacy_v1: false,
                }
                .sanitized()
            };
            let stores = open_manifest_tab_stores(&fs, &dir, &slot_cfg, &manifest)?;
            let manifest_json = serde_json::to_string(&manifest).unwrap_or_default();
            manifest_store.commit(&manifest_json)?;
            manifest_store.checkpoint()?;
            (manifest, stores)
        };

        if metadata.active_tab_id.as_deref() != Some(manifest.active_tab_id.as_str()) {
            metadata.active_tab_id = Some(manifest.active_tab_id.clone());
        }

        Ok(Self {
            fs,
            dir,
            _lock: lock,
            slot_cfg,
            tab_stores,
            manifest_store,
            manifest,
            meta_store,
            metadata,
            last_migration_backup,
        })
    }

    pub fn last_migration_backup(&self) -> Option<&Path> {
        self.last_migration_backup.as_deref()
    }

    pub fn manifest(&self) -> &TabManifest {
        &self.manifest
    }

    fn persist_manifest(
        &mut self,
        manifest: &TabManifest,
        urgent_deadline: Option<std::time::Instant>,
    ) -> StorageResult<()> {
        let clean = manifest.clone().sanitized();
        let json = serde_json::to_string(&clean).map_err(|e| StorageError::InvalidData {
            detail: format!("manifest serialize failed: {e}"),
        })?;
        if self.manifest_store.content() != json {
            if let Some(deadline) = urgent_deadline {
                self.manifest_store.flush_urgent_until(&json, deadline)?;
            } else {
                self.manifest_store.commit(&json)?;
                // WAL is already durable; absorb transient LockTimeout so memory matches disk.
                match self.manifest_store.checkpoint() {
                    Ok(()) | Err(StorageError::LockTimeout { .. }) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        self.manifest = clean;
        Ok(())
    }

    fn allocate_fresh_tab_id(&self, manifest: &mut TabManifest) -> String {
        loop {
            let candidate = manifest.allocate_id();
            let in_mem = self
                .tab_stores
                .keys()
                .any(|k| k.eq_ignore_ascii_case(&candidate));
            let on_disk = self.fs.exists(&self.dir.join(format!("{candidate}.md")))
                || self.fs.exists(&self.dir.join(format!("{candidate}.wal")))
                || self
                    .fs
                    .exists(&self.dir.join(format!("{candidate}.md.bak.1")));
            if !in_mem && !on_disk {
                return candidate;
            }
        }
    }

    fn remove_tab_files_best_effort(&self, id: &str) {
        if !is_safe_tab_id(id) {
            return;
        }
        let prefix = format!("{id}.");
        if let Ok(entries) = self.fs.list_dir(&self.dir) {
            for p in entries {
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && name.starts_with(&prefix)
                    && (name.ends_with(".md")
                        || name.ends_with(".wal")
                        || name.contains(".md.bak."))
                {
                    let _ = self.fs.remove_file(&p);
                }
            }
        }
    }
}

fn open_manifest_tab_stores(
    fs: &Arc<dyn FsOps>,
    dir: &Path,
    slot_cfg: &StoreConfig,
    manifest: &TabManifest,
) -> StorageResult<BTreeMap<String, DurableDocStore>> {
    let mut stores = BTreeMap::new();
    for rec in &manifest.tabs {
        if !is_safe_tab_id(&rec.id) {
            continue;
        }
        let store = DurableDocStore::open_with_fs(
            fs.clone(),
            dir.to_path_buf(),
            rec.id.clone(),
            slot_cfg.clone(),
        )?;
        stores.insert(rec.id.clone(), store);
    }
    Ok(stores)
}

fn list_legacy_slot_files(fs: &dyn FsOps, dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs.list_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_legacy_slot_filename(name) {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn is_legacy_slot_filename(name: &str) -> bool {
    for i in 1..=LEGACY_SLOT_COUNT {
        let md = format!("slot-{i}.md");
        let wal = format!("slot-{i}.wal");
        let bak_prefix = format!("slot-{i}.md.bak.");
        if name == md || name == wal || name.starts_with(&bak_prefix) {
            return true;
        }
    }
    false
}

fn find_completed_legacy_backup(fs: &dyn FsOps, dir: &Path) -> Option<PathBuf> {
    let entries = fs.list_dir(dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(LEGACY_BACKUP_PREFIX))
                && fs.exists(&p.join(BACKUP_DONE_MARKER))
        })
        .collect();
    matches.sort();
    matches.pop()
}

fn parse_valid_manifest(raw: &str) -> Option<TabManifest> {
    let parsed = serde_json::from_str::<TabManifest>(raw).ok()?;
    let has_safe_tab = parsed.tabs.iter().any(|t| is_safe_tab_id(&t.id));
    if !has_safe_tab {
        return None;
    }
    Some(parsed.sanitized())
}

fn recover_metadata_from_backups(fs: &dyn FsOps, dir: &Path) -> Option<AppMetadata> {
    let mut best: Option<(u64, AppMetadata)> = None;
    for generation in 1..=3 {
        let p = dir.join(format!("{META_STEM}.md.bak.{generation}"));
        if !fs.exists(&p) {
            continue;
        }
        if let Ok(bytes) = fs.read_all(&p)
            && let crate::format::ParsedSnapshot::Valid { seq, body, .. } =
                crate::format::parse_snapshot(&bytes)
            && let Ok(meta) = serde_json::from_str::<AppMetadata>(&body)
            && best.as_ref().is_none_or(|(b_seq, _)| seq > *b_seq)
        {
            best = Some((seq, meta.sanitized()));
        }
    }
    best.map(|(_, m)| m)
}

fn recover_manifest_from_backups(fs: &dyn FsOps, dir: &Path) -> Option<TabManifest> {
    let mut best: Option<(u64, TabManifest)> = None;
    for generation in 1..=3 {
        let p = dir.join(format!("{MANIFEST_STEM}.md.bak.{generation}"));
        if !fs.exists(&p) {
            continue;
        }
        if let Ok(bytes) = fs.read_all(&p)
            && let crate::format::ParsedSnapshot::Valid { seq, body, .. } =
                crate::format::parse_snapshot(&bytes)
            && let Some(m) = parse_valid_manifest(&body)
            && best.as_ref().is_none_or(|(b_seq, _)| seq > *b_seq)
        {
            best = Some((seq, m));
        }
    }
    best.map(|(_, m)| m)
}

fn backup_legacy_files(
    fs: &dyn FsOps,
    dir: &Path,
    legacy_files: &[PathBuf],
    cfg: &StoreConfig,
) -> StorageResult<PathBuf> {
    let backup_dir = dir.join(format!(
        "{LEGACY_BACKUP_PREFIX}{}-{}",
        now_unix_ms(),
        std::process::id()
    ));
    fs.ensure_dir(&backup_dir)
        .map_err(|e| StorageError::classify_io("ensure_backup_dir", e, Some(backup_dir.clone())))?;

    let mut to_copy: Vec<PathBuf> = legacy_files.to_vec();
    if let Ok(entries) = fs.list_dir(dir) {
        for p in entries {
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && (name == "meta.md" || name == "meta.wal" || name.starts_with("meta.md.bak."))
            {
                to_copy.push(p);
            }
        }
    }
    to_copy.sort();
    to_copy.dedup();

    for src in &to_copy {
        let Some(name) = src.file_name() else {
            continue;
        };
        let dst = backup_dir.join(name);
        let bytes = retry_io("read_legacy_backup", cfg, false, || fs.read_all(src))?;
        let mut attempt = 0u64;
        retry_io("write_legacy_backup", cfg, false, || {
            attempt += 1;
            let tmp = backup_dir.join(format!(
                "{}.{}.{attempt}.tmp",
                name.to_string_lossy(),
                now_unix_ms()
            ));
            fs.write_and_atomic_replace(&tmp, &dst, &bytes)
        })?;
    }

    let marker = backup_dir.join(BACKUP_DONE_MARKER);
    let payload = format!("{{\"files\":{},\"ts\":{}}}", to_copy.len(), now_unix_ms());
    let mut marker_attempt = 0u64;
    retry_io("write_backup_marker", cfg, false, || {
        marker_attempt += 1;
        let marker_tmp = backup_dir.join(format!(
            "{BACKUP_DONE_MARKER}.{}.{marker_attempt}.tmp",
            now_unix_ms()
        ));
        fs.write_and_atomic_replace(&marker_tmp, &marker, payload.as_bytes())
    })?;

    Ok(backup_dir)
}

fn prune_files(fs: &dyn FsOps, paths: &[PathBuf]) {
    for p in paths {
        let _ = fs.remove_file(p);
    }
}

fn discover_tab_ids(fs: &dyn FsOps, dir: &Path) -> Vec<String> {
    let Ok(entries) = fs.list_dir(dir) else {
        return Vec::new();
    };
    let mut ids: HashSet<String> = HashSet::new();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("tab-") {
            continue;
        }
        if name.contains(".corrupt.") || name.contains(".external.") || name.ends_with(".tmp") {
            continue;
        }
        let stem = name
            .strip_suffix(".md")
            .or_else(|| name.strip_suffix(".wal"))
            .or_else(|| name.split_once(".md.bak.").map(|(s, _)| s));
        if let Some(stem) = stem
            && is_safe_tab_id(stem)
        {
            ids.insert(stem.to_owned());
        }
    }
    let mut out: Vec<String> = ids.into_iter().collect();
    out.sort_by_key(|id| (parse_tab_seq_suffix(id).unwrap_or(u64::MAX), id.clone()));
    out
}

impl StorageBackend for WorkspaceStorage {
    fn load_tabs(&self) -> Vec<(TabRecord, String)> {
        self.manifest
            .tabs
            .iter()
            .map(|rec| {
                let body = self
                    .tab_stores
                    .get(&rec.id)
                    .map_or("", DurableDocStore::content)
                    .to_owned();
                (rec.clone(), body)
            })
            .collect()
    }

    fn active_tab_id(&self) -> &str {
        &self.manifest.active_tab_id
    }

    fn commit_tab(&mut self, id: &str, markdown: &str) -> StorageResult<CommitStats> {
        if !is_safe_tab_id(id) {
            return Err(StorageError::InvalidData {
                detail: format!("unsafe tab id {id:?}"),
            });
        }
        // Reject stale background commits for closed tabs to prevent zombie resurrection.
        if !self.manifest.tabs.iter().any(|t| t.id == id) {
            return Ok(CommitStats {
                seq: 0,
                checkpointed: false,
                checkpoint_pending: false,
            });
        }
        if !self.tab_stores.contains_key(id) {
            let store = DurableDocStore::open_with_fs(
                self.fs.clone(),
                self.dir.clone(),
                id.to_owned(),
                self.slot_cfg.clone(),
            )?;
            self.tab_stores.insert(id.to_owned(), store);
        }
        self.tab_stores
            .get_mut(id)
            .expect("tab store inserted")
            .commit(markdown)
    }

    fn flush_all_urgent(
        &mut self,
        tabs: &[(String, String)],
        active_tab_id: &str,
        metadata: Option<&AppMetadata>,
    ) -> StorageResult<Vec<String>> {
        let deadline = std::time::Instant::now() + self.slot_cfg.urgent_retry_budget;
        let mut flushed = Vec::new();
        let mut first_err: Option<StorageError> = None;

        for (id, body) in tabs {
            if !is_safe_tab_id(id) || !self.manifest.tabs.iter().any(|t| t.id == *id) {
                continue;
            }
            if let Some(store) = self.tab_stores.get_mut(id) {
                if store.content() == body.as_str() {
                    flushed.push(id.clone());
                } else {
                    match store.flush_urgent_until(body, deadline) {
                        Ok(_) => flushed.push(id.clone()),
                        Err(e) => {
                            if first_err.is_none() {
                                first_err = Some(e);
                            }
                        }
                    }
                }
            }
        }
        if self.manifest.active_tab_id != active_tab_id
            && self.manifest.tabs.iter().any(|t| t.id == active_tab_id)
        {
            let mut updated = self.manifest.clone();
            updated.active_tab_id = active_tab_id.to_owned();
            if let Err(e) = self.persist_manifest(&updated, Some(deadline))
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }
        if let Some(meta) = metadata {
            let mut clean = meta.clone().sanitized();
            clean.active_tab_id = Some(self.manifest.active_tab_id.clone());
            clean.active_slot = None;
            if let Ok(json) = serde_json::to_string(&clean)
                && self.meta_store.content() != json
            {
                match self.meta_store.flush_urgent_until(&json, deadline) {
                    Ok(_) => self.metadata = clean,
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(flushed)
    }

    fn checkpoint_all(&mut self) -> StorageResult<()> {
        for store in self.tab_stores.values_mut() {
            store.checkpoint()?;
        }
        self.manifest_store.checkpoint()?;
        Ok(())
    }

    fn create_tab(
        &mut self,
        title: Option<String>,
        markdown: &str,
        activate: bool,
    ) -> StorageResult<TabRecord> {
        let mut next_manifest = self.manifest.clone();
        let id = self.allocate_fresh_tab_id(&mut next_manifest);
        let mut store = DurableDocStore::open_with_fs(
            self.fs.clone(),
            self.dir.clone(),
            id.clone(),
            self.slot_cfg.clone(),
        )?;
        if !markdown.is_empty() {
            store.commit(markdown)?;
            store.checkpoint()?;
        }
        let rec = TabRecord {
            id: id.clone(),
            title: title.and_then(|t| {
                let norm = t.split_whitespace().collect::<Vec<_>>().join(" ");
                (!norm.is_empty()).then_some(norm)
            }),
        };
        next_manifest.tabs.push(rec.clone());
        if activate {
            next_manifest.active_tab_id = id.clone();
        }
        self.persist_manifest(&next_manifest, None)?;
        self.tab_stores.insert(id, store);
        Ok(rec)
    }

    fn close_tab(
        &mut self,
        id: &str,
        replacement_if_last: bool,
    ) -> StorageResult<(String, Option<TabRecord>)> {
        let Some(pos) = self.manifest.tabs.iter().position(|t| t.id == id) else {
            return Ok((self.manifest.active_tab_id.clone(), None));
        };
        let mut next_manifest = self.manifest.clone();
        let mut replacement = None;
        let mut new_store: Option<(String, DurableDocStore)> = None;
        if next_manifest.tabs.len() == 1 {
            if !replacement_if_last {
                return Ok((self.manifest.active_tab_id.clone(), None));
            }
            let new_id = self.allocate_fresh_tab_id(&mut next_manifest);
            let store = DurableDocStore::open_with_fs(
                self.fs.clone(),
                self.dir.clone(),
                new_id.clone(),
                self.slot_cfg.clone(),
            )?;
            let new_rec = TabRecord {
                id: new_id.clone(),
                title: None,
            };
            next_manifest.tabs[0] = new_rec.clone();
            next_manifest.active_tab_id = new_id.clone();
            new_store = Some((new_id, store));
            replacement = Some(new_rec);
        } else {
            next_manifest.tabs.remove(pos);
            if next_manifest.active_tab_id == id {
                let next_idx = pos.min(next_manifest.tabs.len() - 1);
                next_manifest.active_tab_id = next_manifest.tabs[next_idx].id.clone();
            }
        }

        // Update manifest atomically FIRST before removing closed tab files.
        self.persist_manifest(&next_manifest, None)?;
        if let Some((new_id, store)) = new_store {
            self.tab_stores.insert(new_id, store);
        }
        self.tab_stores.remove(id);
        self.remove_tab_files_best_effort(id);
        Ok((self.manifest.active_tab_id.clone(), replacement))
    }

    fn rename_tab(&mut self, id: &str, title: Option<String>) -> StorageResult<()> {
        let mut next_manifest = self.manifest.clone();
        let Some(rec) = next_manifest.tabs.iter_mut().find(|t| t.id == id) else {
            return Ok(());
        };
        rec.title = title.and_then(|t| {
            let norm = t.split_whitespace().collect::<Vec<_>>().join(" ");
            (!norm.is_empty()).then_some(norm)
        });
        self.persist_manifest(&next_manifest, None)
    }

    fn reorder_tabs(&mut self, ordered_ids: &[String], active_tab_id: &str) -> StorageResult<()> {
        let mut by_id: BTreeMap<String, TabRecord> = self
            .manifest
            .tabs
            .iter()
            .cloned()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut reordered = Vec::with_capacity(self.manifest.tabs.len());
        for id in ordered_ids {
            if let Some(rec) = by_id.remove(id) {
                reordered.push(rec);
            }
        }
        for (_, rec) in by_id {
            reordered.push(rec);
        }
        let mut next_manifest = self.manifest.clone();
        next_manifest.tabs = reordered;
        if next_manifest.tabs.iter().any(|t| t.id == active_tab_id) {
            next_manifest.active_tab_id = active_tab_id.to_owned();
        }
        self.persist_manifest(&next_manifest, None)
    }

    fn set_active_tab(&mut self, id: &str) -> StorageResult<()> {
        if self.manifest.active_tab_id == id || !self.manifest.tabs.iter().any(|t| t.id == id) {
            return Ok(());
        }
        let mut next_manifest = self.manifest.clone();
        next_manifest.active_tab_id = id.to_owned();
        self.persist_manifest(&next_manifest, None)?;
        self.metadata.active_tab_id = Some(id.to_owned());
        Ok(())
    }

    fn load_metadata(&self) -> AppMetadata {
        self.metadata.clone()
    }

    fn save_metadata(&mut self, meta: &AppMetadata) -> StorageResult<()> {
        let mut clean = meta.clone().sanitized();
        if clean.active_tab_id.is_none() {
            clean.active_tab_id = Some(self.manifest.active_tab_id.clone());
        }
        clean.active_slot = None;
        let json = serde_json::to_string(&clean).map_err(|e| StorageError::InvalidData {
            detail: format!("metadata serialize failed: {e}"),
        })?;
        if self.meta_store.content() != json {
            self.meta_store.commit(&json)?;
            let _ = self.meta_store.checkpoint();
        }
        self.metadata = clean;
        Ok(())
    }
}

/// Resolves the platform-native application data directory for Scratchpad:
/// - Windows: `%LOCALAPPDATA%\Scratchpad` via `SHGetKnownFolderPath(FOLDERID_LocalAppData)`
/// - macOS: `~/Library/Application Support/Scratchpad`
/// - Linux/other Unix: `$XDG_DATA_HOME/scratchpad` or `~/.local/share/scratchpad`
pub fn default_storage_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_LocalAppData, KF_FLAG_CREATE, SHGetKnownFolderPath,
        };
        unsafe {
            if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_CREATE, None) {
                let s = pwstr.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pwstr.0.cast()));
                if !s.is_empty() {
                    return PathBuf::from(s).join("Scratchpad");
                }
            }
        }
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Scratchpad")
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Scratchpad");
        }
        // Fallback via POSIX passwd entry if HOME is unset (e.g. LaunchAgent edge case).
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if !pw.is_null() && !(*pw).pw_dir.is_null() {
                let cstr = std::ffi::CStr::from_ptr((*pw).pw_dir);
                if let Ok(home_str) = cstr.to_str()
                    && !home_str.is_empty()
                {
                    return PathBuf::from(home_str)
                        .join("Library")
                        .join("Application Support")
                        .join("Scratchpad");
                }
            }
        }
        std::env::temp_dir().join("Scratchpad")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("scratchpad");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("scratchpad");
        }
        std::env::temp_dir().join("scratchpad")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_metadata_migrates_with_defaults() {
        let legacy =
            r#"{"active_slot":2,"pinned":true,"window_width":620.0,"window_height":460.0}"#;
        let meta = serde_json::from_str::<AppMetadata>(legacy)
            .unwrap()
            .sanitized();
        assert_eq!(meta.active_slot, Some(2));
        assert!(meta.pinned);
        assert_eq!(meta.settings, AppSettings::default());
    }

    #[test]
    fn settings_clamp_out_of_range_and_allow_large_monitor_sizes() {
        let bad = r#"{
            "window_width": 10.0,
            "window_height": 3840.0,
            "settings": {
                "version": 99,
                "font_family": "   ",
                "font_size": 120.0,
                "font_weight": 549,
                "content_max_width": 50.0,
                "theme_id": "neon_vaporwave",
                "launch_at_login": true
            }
        }"#;
        let meta = serde_json::from_str::<AppMetadata>(bad)
            .unwrap()
            .sanitized();
        assert_eq!(meta.window_width, MIN_WINDOW_WIDTH);
        assert_eq!(meta.window_height, 3840.0);
        assert_eq!(meta.settings.version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(meta.settings.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(meta.settings.font_size, MAX_FONT_SIZE);
        assert_eq!(meta.settings.font_weight, 500);
        assert_eq!(meta.settings.content_max_width, MIN_CONTENT_MAX_WIDTH);
        assert_eq!(
            meta.settings.theme_id,
            ThemeId::from_raw("neon_vaporwave"),
            "syntactic sanitize preserves valid-format unknown/temporarily-missing IDs"
        );
        assert_eq!(
            meta.settings
                .clone()
                .sanitized_with_known_themes(|id| matches!(
                    id,
                    THEME_ID_DARK | THEME_ID_LIGHT | THEME_ID_PAPER | THEME_ID_HIGH_CONTRAST
                ))
                .theme_id,
            ThemeId::dark()
        );
        assert_eq!(meta.settings.window_corner, WindowCorner::BottomLeft);
        assert!(meta.manual_window_pos.is_none());
        assert!(meta.settings.launch_at_login);
        assert!(!meta.settings.auto_check_updates);
        assert!(!meta.settings.prerelease_updates);
        assert!(meta.settings.skipped_update_version.is_none());
        assert!(meta.settings.last_update_check_unix.is_none());
        assert!(meta.settings.last_seen_manifest_seq.is_none());

        let huge = AppMetadata {
            window_width: f32::INFINITY,
            window_height: 99999.0,
            ..AppMetadata::default()
        }
        .sanitized();
        assert_eq!(huge.window_width, DEFAULT_WINDOW_WIDTH);
        assert_eq!(huge.window_height, MAX_WINDOW_DIMENSION);
    }

    #[test]
    fn manifest_sanitizes_duplicates_unsafe_ids_and_active_fallback() {
        let bad = TabManifest {
            version: 99,
            active_tab_id: "missing".to_owned(),
            next_tab_seq: 1,
            tabs: vec![
                TabRecord {
                    id: "tab-2".to_owned(),
                    title: Some("  Work   Notes ".to_owned()),
                },
                TabRecord {
                    id: "tab-2".to_owned(),
                    title: Some("Duplicate".to_owned()),
                },
                TabRecord {
                    id: "../escape".to_owned(),
                    title: None,
                },
                TabRecord {
                    id: "CON".to_owned(),
                    title: None,
                },
                TabRecord {
                    id: "tab-7".to_owned(),
                    title: Some("   ".to_owned()),
                },
            ],
            migrated_from_legacy_v1: true,
        }
        .sanitized();
        assert_eq!(bad.version, MANIFEST_SCHEMA_VERSION);
        assert_eq!(bad.tabs.len(), 2);
        assert_eq!(bad.tabs[0].id, "tab-2");
        assert_eq!(bad.tabs[0].title.as_deref(), Some("Work Notes"));
        assert_eq!(bad.tabs[1].id, "tab-7");
        assert_eq!(bad.tabs[1].title, None);
        assert_eq!(bad.active_tab_id, "tab-2");
        assert_eq!(bad.next_tab_seq, 8);
    }

    #[test]
    fn corrupted_metadata_falls_back_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("meta.md"), "{broken json").unwrap();
        let mut ws = WorkspaceStorage::open(dir.path()).unwrap();
        let loaded = ws.load_metadata();
        assert_eq!(loaded.settings, AppSettings::default());
        let mut updated = loaded;
        updated.settings.theme_id = ThemeId::paper();
        updated.settings.font_size = 16.0;
        ws.save_metadata(&updated).unwrap();
        drop(ws);

        let reopened = WorkspaceStorage::open(dir.path()).unwrap();
        assert_eq!(reopened.load_metadata().settings.theme_id, ThemeId::paper());
        assert_eq!(reopened.load_metadata().settings.font_size, 16.0);
    }

    #[test]
    fn theme_id_round_trips_catalog_and_rejects_unsafe_values() {
        let round_trip = [
            ThemeId::dark(),
            ThemeId::light(),
            ThemeId::paper(),
            ThemeId::high_contrast(),
            ThemeId::from_raw("catppuccin_mocha"),
            ThemeId::custom("my-theme").unwrap(),
        ];
        for tid in round_trip {
            let json = serde_json::to_string(&tid).unwrap();
            let decoded: ThemeId = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, tid);
        }

        let too_long = "a".repeat(65);
        for raw in [
            "",
            "   ",
            "../escape",
            "custom:../escape",
            "custom:CON",
            "custom:a/b",
            "foo\nbar",
            "custom:a:b",
            too_long.as_str(),
        ] {
            assert_eq!(ThemeId::from_raw(raw), ThemeId::dark(), "raw={raw:?}");
        }
        assert_eq!(
            ThemeId::from_raw("  DrAcUlA "),
            ThemeId::from_raw("dracula")
        );
        let null_id: ThemeId = serde_json::from_str("null").unwrap();
        assert_eq!(null_id, ThemeId::dark());
        let bad_type_meta: AppMetadata =
            serde_json::from_str(r#"{"pinned":true,"settings":{"font_size":18.0,"theme_id":123}}"#)
                .unwrap();
        assert!(bad_type_meta.pinned);
        assert_eq!(bad_type_meta.settings.font_size, 18.0);
        assert_eq!(bad_type_meta.settings.theme_id, ThemeId::dark());
        assert_eq!(
            ThemeId::from_raw("custom:my-theme").custom_slug(),
            Some("my-theme")
        );
    }
}
