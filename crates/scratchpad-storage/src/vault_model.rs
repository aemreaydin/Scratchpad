use crate::format::canonicalize_lf;
use crate::workspace_store::{
    AppMetadata, AppSettings, DEFAULT_CONTENT_MAX_WIDTH, DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE,
    DEFAULT_FONT_WEIGHT, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MAX_CONTENT_MAX_WIDTH,
    MAX_FONT_SIZE, MAX_FONT_WEIGHT, MAX_WINDOW_DIMENSION, MIN_CONTENT_MAX_WIDTH, MIN_FONT_SIZE,
    MIN_FONT_WEIGHT, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SavedWindowPos, ThemeId,
    UpdateHandoffReceipt, WindowCorner, is_safe_tab_id, sanitize_semver_string,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::PathBuf;

pub const VAULT_MANIFEST_VERSION: u32 = 2;
pub const PORTABLE_SETTINGS_VERSION: u32 = 3;
pub const LOCAL_STATE_VERSION: u32 = 1;
pub const SYSTEM_FONT_SENTINEL: &str = "system";
pub const MAX_NOTE_FILENAME_BYTES: usize = 120;
pub const VAULT_META_DIR: &str = ".scratchpad";
pub const VAULT_TMP_DIR: &str = ".tmp";
pub const VAULT_THEMES_DIR: &str = "themes";

const MAX_TABS: usize = 256;
const MAX_TAB_TITLE_CHARS: usize = 128;

fn is_false(b: &bool) -> bool {
    !*b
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

fn is_windows_reserved_device_stem(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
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

fn normalize_tab_title(title: Option<String>) -> Option<String> {
    title.and_then(|t| {
        let filtered: String = t
            .chars()
            .filter(|c| !is_disallowed_format_char(*c))
            .collect();
        let norm = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
        if norm.is_empty() {
            None
        } else {
            Some(norm.chars().take(MAX_TAB_TITLE_CHARS).collect())
        }
    })
}

fn parse_tab_seq_suffix(id: &str) -> Option<u64> {
    id.strip_prefix("tab-")
        .or_else(|| id.strip_prefix("slot-"))
        .and_then(|s| s.parse::<u64>().ok())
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

fn sanitize_non_negative_ts(opt: Option<i64>) -> Option<i64> {
    opt.filter(|&v| v >= 0)
}

/// Computes lowercase 64-character SHA-256 hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes lowercase 64-character SHA-256 hex digest of canonical LF-normalized Markdown.
pub fn sha256_canonical_markdown(markdown: &str) -> String {
    let canonical = canonicalize_lf(markdown);
    sha256_hex(canonical.as_bytes())
}

/// Generates a random 8-character lowercase hex machine-local device ID.
pub fn generate_device_id() -> String {
    let v: u32 = rand::rng().random();
    format!("{v:08x}")
}

pub fn is_valid_device_id(raw: &str) -> bool {
    (8..=32).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Normalizes OS-specific default font names to `SYSTEM_FONT_SENTINEL` (`"system"`).
pub fn normalize_font_for_portable(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(is_disallowed_format_char)
        || trimmed.eq_ignore_ascii_case(SYSTEM_FONT_SENTINEL)
        || trimmed == "Segoe UI Variable Text"
        || trimmed == ".SystemUIFont"
    {
        SYSTEM_FONT_SENTINEL.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Resolves `SYSTEM_FONT_SENTINEL` (`"system"`) to the current host OS default UI font.
pub fn resolve_portable_font(portable: &str) -> String {
    let norm = normalize_font_for_portable(portable);
    if norm == SYSTEM_FONT_SENTINEL {
        DEFAULT_FONT_FAMILY.to_owned()
    } else {
        norm
    }
}

/// Returns true if `name` is a safe flat `.md` filename inside `<vault_dir>`.
pub fn is_safe_note_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NOTE_FILENAME_BYTES {
        return false;
    }
    if name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.starts_with('.')
        || name.starts_with("~$")
        || name.starts_with(' ')
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        return false;
    }
    if name.chars().any(|c| {
        is_disallowed_format_char(c) || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let Some(stem_lower) = lower.strip_suffix(".md") else {
        return false;
    };
    if stem_lower.is_empty()
        || stem_lower == VAULT_META_DIR
        || stem_lower.ends_with('.')
        || stem_lower.ends_with(' ')
    {
        return false;
    }
    let first_seg = stem_lower.split('.').next().unwrap_or("").trim_end();
    !(first_seg.is_empty() || is_windows_reserved_device_stem(first_seg))
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn clean_note_stem(raw: &str) -> String {
    let mut buf = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_disallowed_format_char(ch)
            || matches!(ch, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        {
            buf.push(' ');
        } else {
            buf.push(ch);
        }
    }
    let collapsed = buf.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut stem = collapsed
        .trim_matches(|c: char| c == '.' || c == ' ')
        .to_owned();
    while stem.contains("..") {
        stem = stem.replace("..", ".");
    }
    stem = stem.trim_matches(|c: char| c == '.' || c == ' ').to_owned();
    if stem.to_ascii_lowercase().ends_with(".md") {
        let trimmed = stem[..stem.len() - 3]
            .trim_matches(|c: char| c == '.' || c == ' ')
            .to_owned();
        if !trimmed.is_empty() {
            stem = trimmed;
        }
    }
    if stem.is_empty() || stem.eq_ignore_ascii_case(VAULT_META_DIR) {
        return String::new();
    }
    let first_seg = stem.split('.').next().unwrap_or("").trim_end();
    if first_seg.is_empty() || is_windows_reserved_device_stem(first_seg) {
        return String::new();
    }
    stem
}

/// Derives a cross-OS safe, case-insensitively unique `.md` filename inside `<vault_dir>`.
pub fn sanitize_note_filename<I, S>(
    preferred_title: Option<&str>,
    fallback_id: &str,
    existing_filenames: I,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let existing: HashSet<String> = existing_filenames
        .into_iter()
        .map(|s| s.as_ref().to_ascii_lowercase())
        .collect();

    let mut base_stem = preferred_title.map(clean_note_stem).unwrap_or_default();
    if base_stem.is_empty() {
        base_stem = clean_note_stem(fallback_id);
    }
    if base_stem.is_empty() {
        base_stem = "note".to_owned();
    }

    let make_candidate = |stem: &str, suffix: &str| -> String {
        let max_stem_bytes = MAX_NOTE_FILENAME_BYTES.saturating_sub(3 + suffix.len());
        let mut cut =
            truncate_utf8_bytes(stem, max_stem_bytes).trim_matches(|c: char| c == '.' || c == ' ');
        if cut.is_empty()
            || cut
                .split('.')
                .next()
                .is_some_and(is_windows_reserved_device_stem)
        {
            cut = "note";
        }
        format!("{cut}{suffix}.md")
    };

    let first = make_candidate(&base_stem, "");
    if is_safe_note_filename(&first) && !existing.contains(&first.to_ascii_lowercase()) {
        return first;
    }

    for n in 2u64.. {
        let suffix = format!(" ({n})");
        let cand = make_candidate(&base_stem, &suffix);
        if is_safe_note_filename(&cand) && !existing.contains(&cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    unreachable!("u64 suffix space cannot be exhausted")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultSwitchMode {
    /// Copies current vault files to the target folder, refusing to overwrite existing conflicting `.md` files.
    MoveExisting,
    /// Attaches to an existing populated vault folder without overwriting its files.
    OpenExisting,
    /// Merges current notes into an existing populated folder using unique non-colliding filenames,
    /// preserving all existing target `.md` files and `.scratchpad/settings.json`.
    MergeIntoExisting,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultTabEntry {
    pub id: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultManifest {
    pub version: u32,
    pub next_tab_seq: u64,
    pub tabs: Vec<VaultTabEntry>,
}

impl Default for VaultManifest {
    fn default() -> Self {
        Self {
            version: VAULT_MANIFEST_VERSION,
            next_tab_seq: 2,
            tabs: vec![VaultTabEntry {
                id: "tab-1".to_owned(),
                file: "tab-1.md".to_owned(),
                title: None,
                pinned: false,
            }],
        }
    }
}

impl VaultManifest {
    pub fn sanitized(mut self) -> Self {
        self.version = VAULT_MANIFEST_VERSION;
        let mut seen_ids = HashSet::new();
        let mut seen_files: HashSet<String> = HashSet::new();
        let mut clean = Vec::with_capacity(self.tabs.len());
        let mut max_seq = self.next_tab_seq.saturating_sub(1);

        for mut entry in self.tabs {
            if clean.len() >= MAX_TABS {
                break;
            }
            if !is_safe_tab_id(&entry.id) || !seen_ids.insert(entry.id.to_ascii_lowercase()) {
                continue;
            }
            entry.title = normalize_tab_title(entry.title);
            if !is_safe_note_filename(&entry.file)
                || seen_files.contains(&entry.file.to_ascii_lowercase())
            {
                entry.file = sanitize_note_filename(
                    entry.title.as_deref(),
                    &entry.id,
                    seen_files.iter().map(String::as_str),
                );
            }
            seen_files.insert(entry.file.to_ascii_lowercase());
            if let Some(seq) = parse_tab_seq_suffix(&entry.id) {
                max_seq = max_seq.max(seq);
            }
            clean.push(entry);
        }

        if clean.is_empty() {
            let seq = max_seq.saturating_add(1).max(1);
            let id = format!("tab-{seq}");
            max_seq = seq;
            clean.push(VaultTabEntry {
                file: format!("{id}.md"),
                id,
                title: None,
                pinned: false,
            });
        }

        self.tabs = clean;
        self.next_tab_seq = max_seq.saturating_add(1).max(1);
        self
    }

    pub fn allocate_id(&mut self) -> String {
        let mut seq = self.next_tab_seq.max(1);
        for _ in 0..=MAX_TABS.saturating_add(8) {
            let candidate = format!("tab-{seq}");
            let next = if seq == u64::MAX { 1 } else { seq + 1 };
            if !self
                .tabs
                .iter()
                .any(|t| t.id.eq_ignore_ascii_case(&candidate))
            {
                self.next_tab_seq = next;
                return candidate;
            }
            seq = next;
        }
        // Fallback: find the lowest unused numeric slot starting from 1.
        for n in 1u64.. {
            let candidate = format!("tab-{n}");
            if !self
                .tabs
                .iter()
                .any(|t| t.id.eq_ignore_ascii_case(&candidate))
            {
                self.next_tab_seq = n.saturating_add(1);
                return candidate;
            }
        }
        unreachable!("tab ID space cannot be exhausted")
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        Ok(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PortableSettings {
    pub version: u32,
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    pub content_max_width: f32,
    pub theme_id: ThemeId,
}

impl Default for PortableSettings {
    fn default() -> Self {
        Self {
            version: PORTABLE_SETTINGS_VERSION,
            font_family: SYSTEM_FONT_SENTINEL.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            font_weight: DEFAULT_FONT_WEIGHT,
            content_max_width: DEFAULT_CONTENT_MAX_WIDTH,
            theme_id: ThemeId::dark(),
        }
    }
}

impl PortableSettings {
    pub fn sanitized(mut self) -> Self {
        self.version = PORTABLE_SETTINGS_VERSION;
        self.font_family = normalize_font_for_portable(&self.font_family);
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
        self
    }

    pub fn from_app_settings(s: &AppSettings) -> Self {
        Self {
            version: PORTABLE_SETTINGS_VERSION,
            font_family: normalize_font_for_portable(&s.font_family),
            font_size: s.font_size,
            font_weight: s.font_weight,
            content_max_width: s.content_max_width,
            theme_id: s.theme_id.clone(),
        }
        .sanitized()
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        Ok(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LocalState {
    pub version: u32,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    pub pinned: bool,
    pub window_corner: WindowCorner,
    pub window_width: f32,
    pub window_height: f32,
    pub manual_window_pos: Option<SavedWindowPos>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_handoff: Option<UpdateHandoffReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_notice_version: Option<String>,
}

impl Default for LocalState {
    fn default() -> Self {
        Self {
            version: LOCAL_STATE_VERSION,
            device_id: generate_device_id(),
            vault_dir: None,
            active_tab_id: None,
            pinned: false,
            window_corner: WindowCorner::BottomLeft,
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            manual_window_pos: None,
            launch_at_login: false,
            auto_check_updates: false,
            prerelease_updates: false,
            skipped_update_version: None,
            last_update_check_unix: None,
            last_update_etag: None,
            last_seen_manifest_seq: None,
            last_seen_manifest_timestamp: None,
            last_run_version: None,
            pending_update_handoff: None,
            pending_update_notice_version: None,
        }
    }
}

impl LocalState {
    pub fn sanitized(mut self) -> Self {
        self.version = LOCAL_STATE_VERSION;
        if !is_valid_device_id(&self.device_id) {
            self.device_id = generate_device_id();
        }
        self.active_tab_id = self.active_tab_id.filter(|id| is_safe_tab_id(id));
        self.window_corner = self.window_corner.normalized();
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
        self.skipped_update_version = self
            .skipped_update_version
            .and_then(|v| sanitize_semver_string(&v));
        self.last_update_etag = sanitize_update_string(self.last_update_etag, 256);
        self.last_update_check_unix = sanitize_non_negative_ts(self.last_update_check_unix);
        self.last_seen_manifest_timestamp =
            sanitize_non_negative_ts(self.last_seen_manifest_timestamp);
        self.last_run_version = self
            .last_run_version
            .and_then(|v| sanitize_semver_string(&v));
        self.pending_update_handoff = self
            .pending_update_handoff
            .and_then(UpdateHandoffReceipt::sanitized);
        self.pending_update_notice_version = self
            .pending_update_notice_version
            .and_then(|v| sanitize_semver_string(&v));
        self
    }

    pub fn from_app_metadata(
        meta: &AppMetadata,
        device_id: String,
        vault_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            version: LOCAL_STATE_VERSION,
            device_id,
            vault_dir,
            active_tab_id: meta.active_tab_id.clone(),
            pinned: meta.pinned,
            window_corner: meta.settings.window_corner,
            window_width: meta.window_width,
            window_height: meta.window_height,
            manual_window_pos: meta.manual_window_pos,
            launch_at_login: meta.settings.launch_at_login,
            auto_check_updates: meta.settings.auto_check_updates,
            prerelease_updates: meta.settings.prerelease_updates,
            skipped_update_version: meta.settings.skipped_update_version.clone(),
            last_update_check_unix: meta.settings.last_update_check_unix,
            last_update_etag: meta.settings.last_update_etag.clone(),
            last_seen_manifest_seq: meta.settings.last_seen_manifest_seq,
            last_seen_manifest_timestamp: meta.settings.last_seen_manifest_timestamp,
            last_run_version: meta.last_run_version.clone(),
            pending_update_handoff: meta.pending_update_handoff.clone(),
            pending_update_notice_version: meta.pending_update_notice_version.clone(),
        }
        .sanitized()
    }

    /// Combines machine-local state and portable settings into the unified `AppMetadata` view.
    pub fn to_app_metadata(&self, portable: &PortableSettings) -> AppMetadata {
        AppMetadata {
            active_slot: None,
            active_tab_id: self.active_tab_id.clone(),
            pinned: self.pinned,
            window_width: self.window_width,
            window_height: self.window_height,
            manual_window_pos: self.manual_window_pos,
            last_run_version: self.last_run_version.clone(),
            pending_update_handoff: self.pending_update_handoff.clone(),
            pending_update_notice_version: self.pending_update_notice_version.clone(),
            settings: AppSettings {
                version: crate::workspace_store::SETTINGS_SCHEMA_VERSION,
                font_family: resolve_portable_font(&portable.font_family),
                font_size: portable.font_size,
                font_weight: portable.font_weight,
                content_max_width: portable.content_max_width,
                theme_id: portable.theme_id.clone(),
                window_corner: self.window_corner,
                launch_at_login: self.launch_at_login,
                auto_check_updates: self.auto_check_updates,
                prerelease_updates: self.prerelease_updates,
                skipped_update_version: self.skipped_update_version.clone(),
                last_update_check_unix: self.last_update_check_unix,
                last_update_etag: self.last_update_etag.clone(),
                last_seen_manifest_seq: self.last_seen_manifest_seq,
                last_seen_manifest_timestamp: self.last_seen_manifest_timestamp,
            },
        }
        .sanitized()
    }

    /// Splits an updated `AppMetadata` back into machine-local state and portable settings.
    pub fn split_from_app_metadata(&self, meta: &AppMetadata) -> (LocalState, PortableSettings) {
        let local = Self::from_app_metadata(meta, self.device_id.clone(), self.vault_dir.clone());
        let portable = PortableSettings::from_app_settings(&meta.settings);
        (local, portable)
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn sha256_canonical_lf_matches_rfc_vector_and_normalizes_crlf() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_canonical_markdown("hello\r\nworld\r"),
            sha256_canonical_markdown("hello\nworld\n")
        );
    }

    #[test]
    fn portable_font_sentinel_round_trips_per_os() {
        assert_eq!(
            normalize_font_for_portable("Segoe UI Variable Text"),
            SYSTEM_FONT_SENTINEL
        );
        assert_eq!(
            normalize_font_for_portable(".SystemUIFont"),
            SYSTEM_FONT_SENTINEL
        );
        assert_eq!(
            normalize_font_for_portable("JetBrains Mono"),
            "JetBrains Mono"
        );
        assert_eq!(
            resolve_portable_font(SYSTEM_FONT_SENTINEL),
            DEFAULT_FONT_FAMILY
        );
        assert_eq!(resolve_portable_font("JetBrains Mono"), "JetBrains Mono");
    }

    #[test]
    fn portable_and_local_split_preserves_every_field() {
        let meta = AppMetadata {
            active_tab_id: Some("tab-2".to_owned()),
            pinned: true,
            window_width: 720.0,
            window_height: 510.0,
            manual_window_pos: Some(SavedWindowPos { x: 40, y: 80 }),
            settings: AppSettings {
                font_family: "Cascadia Mono".to_owned(),
                font_size: 16.0,
                font_weight: 500,
                content_max_width: 680.0,
                theme_id: ThemeId::paper(),
                window_corner: WindowCorner::TopRight,
                launch_at_login: true,
                auto_check_updates: true,
                ..AppSettings::default()
            },
            ..AppMetadata::default()
        };

        let base_local = LocalState {
            device_id: "deadbeef".to_owned(),
            vault_dir: Some(PathBuf::from("/tmp/vault")),
            ..LocalState::default()
        };
        let (local, portable) = base_local.split_from_app_metadata(&meta);
        assert_eq!(local.device_id, "deadbeef");
        assert_eq!(local.vault_dir, Some(PathBuf::from("/tmp/vault")));
        assert_eq!(portable.font_family, "Cascadia Mono");
        assert_eq!(portable.theme_id, ThemeId::paper());

        let local_json = local.to_pretty_json().unwrap();
        let portable_json = portable.to_pretty_json().unwrap();
        assert!(local_json.ends_with('\n'));
        assert!(portable_json.ends_with('\n'));
        assert!(!portable_json.contains("window_width"));
        assert!(!local_json.contains("theme_id"));

        let parsed_local: LocalState = serde_json::from_str(&local_json).unwrap();
        let parsed_portable: PortableSettings = serde_json::from_str(&portable_json).unwrap();
        assert_eq!(
            parsed_local.to_app_metadata(&parsed_portable),
            meta.sanitized()
        );
    }

    #[test]
    fn filename_sanitizer_blocks_reserved_names_traversal_and_collisions() {
        assert!(!is_safe_note_filename("CON.md"));
        assert!(!is_safe_note_filename("nul.extra.md"));
        assert!(!is_safe_note_filename("../escape.md"));
        assert!(!is_safe_note_filename(".scratchpad.md"));
        assert!(!is_safe_note_filename("trailing .md"));
        assert!(!is_safe_note_filename("trailing..md"));
        assert!(is_safe_note_filename("Meeting Notes.md"));

        assert_eq!(
            sanitize_note_filename(Some("CON"), "tab-1", Vec::<&str>::new()),
            "tab-1.md"
        );
        assert_eq!(
            sanitize_note_filename(Some("foo/bar:baz?"), "tab-2", Vec::<&str>::new()),
            "foo bar baz.md"
        );
        assert_eq!(
            sanitize_note_filename(Some("Meeting Notes"), "tab-3", ["meeting notes.md"]),
            "Meeting Notes (2).md"
        );
        assert_eq!(
            sanitize_note_filename(
                Some("Meeting Notes"),
                "tab-4",
                ["meeting notes.md", "MEETING NOTES (2).md"]
            ),
            "Meeting Notes (3).md"
        );
    }

    proptest! {
        #[test]
        fn proptest_sanitize_note_filename_always_safe_and_unique(
            title in proptest::option::of(".{0,200}"),
            fallback in "[a-z0-9_-]{1,16}",
            existing in proptest::collection::vec("[a-zA-Z0-9 _()-]{1,32}", 0..8),
        ) {
            let existing_md: Vec<String> = existing.into_iter().map(|s| format!("{s}.md")).collect();
            let result = sanitize_note_filename(
                title.as_deref(),
                &fallback,
                existing_md.iter().map(String::as_str),
            );
            prop_assert!(is_safe_note_filename(&result), "unsafe filename: {result:?}");
            prop_assert!(result.len() <= MAX_NOTE_FILENAME_BYTES);
            prop_assert!(!existing_md.iter().any(|e| e.eq_ignore_ascii_case(&result)));
        }

        #[test]
        fn proptest_sha256_canonical_lf_idempotent(body in ".*") {
            let h1 = sha256_canonical_markdown(&body);
            let crlf = canonicalize_lf(&body).replace('\n', "\r\n");
            let h2 = sha256_canonical_markdown(&crlf);
            prop_assert_eq!(h1.len(), 64);
            prop_assert_eq!(h1, h2);
        }
    }
}
