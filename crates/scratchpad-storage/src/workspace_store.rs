use crate::error::{StorageError, StorageResult};
use crate::fs_ops::{FsOps, LockGuard};
use crate::store::{CommitStats, DurableDocStore, StoreConfig};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const WORKSPACE_SLOTS: usize = 5;
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_FONT_FAMILY: &str = "Segoe UI Variable Text";
pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const MIN_FONT_SIZE: f32 = 11.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_FONT_WEIGHT: u16 = 400;
pub const MIN_FONT_WEIGHT: u16 = 300;
pub const MAX_FONT_WEIGHT: u16 = 700;
pub const DEFAULT_CONTENT_MAX_WIDTH: f32 = 540.0;
pub const MIN_CONTENT_MAX_WIDTH: f32 = 320.0;
pub const MAX_CONTENT_MAX_WIDTH: f32 = 1200.0;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    Dark,
    Light,
    Paper,
    HighContrast,
    #[serde(other)]
    Unknown,
}

impl ThemeId {
    pub fn normalized(self) -> Self {
        match self {
            Self::Unknown => Self::Dark,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self.normalized() {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::Paper => "Paper",
            Self::HighContrast => "High Contrast",
            Self::Unknown => "Dark",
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
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_SCHEMA_VERSION,
            font_family: DEFAULT_FONT_FAMILY.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            font_weight: DEFAULT_FONT_WEIGHT,
            content_max_width: DEFAULT_CONTENT_MAX_WIDTH,
            theme_id: ThemeId::Dark,
            window_corner: WindowCorner::BottomLeft,
            launch_at_login: false,
        }
    }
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
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppMetadata {
    pub active_slot: usize,
    pub pinned: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub manual_window_pos: Option<SavedWindowPos>,
    pub settings: AppSettings,
}

impl Default for AppMetadata {
    fn default() -> Self {
        Self {
            active_slot: 0,
            pinned: false,
            window_width: 580.0,
            window_height: 440.0,
            manual_window_pos: None,
            settings: AppSettings::default(),
        }
    }
}

impl AppMetadata {
    pub fn sanitized(mut self) -> Self {
        self.active_slot = self.active_slot.min(WORKSPACE_SLOTS - 1);
        self.window_width = if self.window_width.is_finite() {
            self.window_width.clamp(360.0, 1600.0)
        } else {
            580.0
        };
        self.window_height = if self.window_height.is_finite() {
            self.window_height.clamp(240.0, 1200.0)
        } else {
            440.0
        };
        self.settings = self.settings.sanitized();
        self
    }
}

/// OS-agnostic persistence trait seam consumed by the application layer.
pub trait StorageBackend: Send {
    fn load_slot(&self, slot: usize) -> &str;
    fn commit_slot(&mut self, slot: usize, markdown: &str) -> StorageResult<CommitStats>;
    fn flush_all_urgent(&mut self, slots: &[String; WORKSPACE_SLOTS]) -> StorageResult<()>;
    fn checkpoint_all(&mut self) -> StorageResult<()>;
    fn load_metadata(&self) -> AppMetadata;
    fn save_metadata(&mut self, meta: &AppMetadata) -> StorageResult<()>;
}

/// Multi-slot workspace storage managing 5 crash-safe Markdown slots + app metadata
/// under a single exclusive `instance.lock`.
pub struct WorkspaceStorage {
    _lock: Box<dyn LockGuard>,
    slots: [DurableDocStore; WORKSPACE_SLOTS],
    meta_store: DurableDocStore,
    metadata: AppMetadata,
}

impl WorkspaceStorage {
    pub fn open(dir: impl AsRef<Path>) -> StorageResult<Self> {
        let dir = dir.as_ref().to_path_buf();
        #[cfg(windows)]
        let fs: Arc<dyn FsOps> = Arc::new(crate::win_fs::Win32Fs);
        #[cfg(not(windows))]
        let fs: Arc<dyn FsOps> = Arc::new(crate::fs_ops::posix_fs::PosixFs);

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
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64)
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

        let mut slots_vec = Vec::with_capacity(WORKSPACE_SLOTS);
        for i in 0..WORKSPACE_SLOTS {
            let store = DurableDocStore::open_with_fs(
                fs.clone(),
                dir.clone(),
                format!("slot-{}", i + 1),
                slot_cfg.clone(),
            )?;
            slots_vec.push(store);
        }
        let slots: [DurableDocStore; WORKSPACE_SLOTS] = slots_vec
            .try_into()
            .unwrap_or_else(|_| unreachable!("exact slot count"));

        let meta_store =
            DurableDocStore::open_with_fs(fs, dir, "meta".to_owned(), slot_cfg)?;
        let metadata = serde_json::from_str::<AppMetadata>(meta_store.content())
            .unwrap_or_default()
            .sanitized();

        Ok(Self {
            _lock: lock,
            slots,
            meta_store,
            metadata,
        })
    }
}

impl StorageBackend for WorkspaceStorage {
    fn load_slot(&self, slot: usize) -> &str {
        self.slots[slot.min(WORKSPACE_SLOTS - 1)].content()
    }

    fn commit_slot(&mut self, slot: usize, markdown: &str) -> StorageResult<CommitStats> {
        self.slots[slot.min(WORKSPACE_SLOTS - 1)].commit(markdown)
    }

    fn flush_all_urgent(&mut self, slots: &[String; WORKSPACE_SLOTS]) -> StorageResult<()> {
        for (idx, body) in slots.iter().enumerate() {
            if self.slots[idx].content() != body.as_str() {
                self.slots[idx].flush_urgent(body)?;
            }
        }
        Ok(())
    }

    fn checkpoint_all(&mut self) -> StorageResult<()> {
        for slot in &mut self.slots {
            slot.checkpoint()?;
        }
        Ok(())
    }

    fn load_metadata(&self) -> AppMetadata {
        self.metadata.clone()
    }

    fn save_metadata(&mut self, meta: &AppMetadata) -> StorageResult<()> {
        let clean = meta.clone().sanitized();
        let json = serde_json::to_string(&clean).unwrap_or_default();
        self.meta_store.commit(&json)?;
        let _ = self.meta_store.checkpoint();
        self.metadata = clean;
        Ok(())
    }
}

/// Resolves `%LOCALAPPDATA%\Scratchpad` via `SHGetKnownFolderPath(FOLDERID_LocalAppData)` on Windows
/// instead of trusting mutable environment variables.
pub fn default_storage_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_CREATE, SHGetKnownFolderPath};
        unsafe {
            if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_CREATE, None) {
                let s = pwstr.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pwstr.0.cast()));
                if !s.is_empty() {
                    return PathBuf::from(s).join("Scratchpad");
                }
            }
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Scratchpad")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_metadata_migrates_with_defaults() {
        let legacy = r#"{"active_slot":2,"pinned":true,"window_width":620.0,"window_height":460.0}"#;
        let meta = serde_json::from_str::<AppMetadata>(legacy)
            .unwrap()
            .sanitized();
        assert_eq!(meta.active_slot, 2);
        assert!(meta.pinned);
        assert_eq!(meta.settings, AppSettings::default());
    }

    #[test]
    fn settings_clamp_out_of_range_and_unknown_theme() {
        let bad = r#"{
            "active_slot": 99,
            "window_width": 10.0,
            "window_height": 99999.0,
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
        assert_eq!(meta.active_slot, WORKSPACE_SLOTS - 1);
        assert_eq!(meta.window_width, 360.0);
        assert_eq!(meta.window_height, 1200.0);
        assert_eq!(meta.settings.version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(meta.settings.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(meta.settings.font_size, MAX_FONT_SIZE);
        assert_eq!(meta.settings.font_weight, 500);
        assert_eq!(meta.settings.content_max_width, MIN_CONTENT_MAX_WIDTH);
        assert_eq!(meta.settings.theme_id, ThemeId::Dark);
        assert_eq!(meta.settings.window_corner, WindowCorner::BottomLeft);
        assert!(meta.manual_window_pos.is_none());
        assert!(meta.settings.launch_at_login);
    }

    #[test]
    fn legacy_and_unknown_window_corner_normalize_to_bottom_left() {
        let legacy = r#"{"active_slot":0,"pinned":true,"settings":{"theme_id":"light"}}"#;
        let meta = serde_json::from_str::<AppMetadata>(legacy)
            .unwrap()
            .sanitized();
        assert!(meta.pinned);
        assert_eq!(meta.settings.window_corner, WindowCorner::BottomLeft);
        assert!(meta.manual_window_pos.is_none());

        let unknown = r#"{"pinned":false,"settings":{"window_corner":"floating_mars"}}"#;
        let meta2 = serde_json::from_str::<AppMetadata>(unknown)
            .unwrap()
            .sanitized();
        assert!(!meta2.pinned);
        assert_eq!(meta2.settings.window_corner, WindowCorner::BottomLeft);

        let free = r#"{"pinned":true,"manual_window_pos":{"x":-420,"y":120},"settings":{"window_corner":"free"}}"#;
        let meta3 = serde_json::from_str::<AppMetadata>(free)
            .unwrap()
            .sanitized();
        assert!(meta3.pinned);
        assert_eq!(meta3.settings.window_corner, WindowCorner::Free);
        assert_eq!(
            meta3.manual_window_pos,
            Some(SavedWindowPos { x: -420, y: 120 })
        );
    }

    #[test]
    fn corrupted_metadata_falls_back_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("meta.md"), "{broken json").unwrap();
        let mut ws = WorkspaceStorage::open(dir.path()).unwrap();
        let loaded = ws.load_metadata();
        assert_eq!(loaded, AppMetadata::default());
        let mut updated = loaded;
        updated.settings.theme_id = ThemeId::Paper;
        updated.settings.font_size = 16.0;
        ws.save_metadata(&updated).unwrap();
        drop(ws);

        let reopened = WorkspaceStorage::open(dir.path()).unwrap();
        assert_eq!(reopened.load_metadata().settings.theme_id, ThemeId::Paper);
        assert_eq!(reopened.load_metadata().settings.font_size, 16.0);
    }
}
