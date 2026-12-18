use crate::error::{StorageError, StorageResult};
use crate::fs_ops::{FsOps, LockGuard};
use crate::store::{CommitStats, DurableDocStore, StoreConfig};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const WORKSPACE_SLOTS: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppMetadata {
    pub active_slot: usize,
    pub pinned: bool,
    pub window_width: f32,
    pub window_height: f32,
}

impl Default for AppMetadata {
    fn default() -> Self {
        Self {
            active_slot: 0,
            pinned: false,
            window_width: 580.0,
            window_height: 440.0,
        }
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
        let metadata = serde_json::from_str(meta_store.content()).unwrap_or_default();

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
        let json = serde_json::to_string(meta).unwrap_or_default();
        self.meta_store.commit(&json)?;
        let _ = self.meta_store.checkpoint();
        self.metadata = meta.clone();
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
