use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub size_bytes: u64,
    pub mtime_unix_ms: i64,
}

/// Returns true only for Windows Cloud Filter / OneDrive placeholder reparse tags.
/// Symlinks (`0xA000_000C`), junctions (`0xA000_0003`), and unknown tags return false.
pub fn is_cloud_filter_reparse_tag(tag: u32) -> bool {
    const IO_REPARSE_TAG_CLOUD_BASE: u32 = 0x9000_001A;
    const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;
    const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;
    (tag & IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD_BASE || tag == IO_REPARSE_TAG_ONEDRIVE
}

/// Platform-abstracted filesystem primitives for crash-safe persistence and deterministic fault injection.
pub trait FsOps: Send + Sync {
    fn ensure_dir(&self, dir: &Path) -> io::Result<()>;

    /// Creates a user-facing vault directory without restricting OS indexing or custom umask.
    fn ensure_vault_dir(&self, dir: &Path) -> io::Result<()> {
        self.ensure_dir(dir)
    }

    fn is_reparse_point(&self, path: &Path) -> io::Result<bool>;

    /// Returns true if `path` is a symlink/junction (or any reparse point when `allow_cloud_placeholder` is false).
    fn is_rejected_reparse_point(
        &self,
        path: &Path,
        allow_cloud_placeholder: bool,
    ) -> io::Result<bool> {
        let _ = allow_cloud_placeholder;
        self.is_reparse_point(path)
    }

    fn exists(&self, path: &Path) -> bool;

    /// Returns `(size_bytes, mtime_unix_ms)` as a fast-path stat hint for sync scanning.
    fn file_stat(&self, path: &Path) -> io::Result<FileStat> {
        let meta = std::fs::metadata(path)?;
        let mtime_unix_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        Ok(FileStat {
            size_bytes: meta.len(),
            mtime_unix_ms,
        })
    }
    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;

    /// Acquires an exclusive, non-inheritable OS writer lock file; returns `Err(AlreadyExists)`
    /// or `SharingViolation`/`LockViolation` if held by another live process.
    fn acquire_exclusive_lock(&self, path: &Path, payload: &[u8])
    -> io::Result<Box<dyn LockGuard>>;

    /// Opens or creates the append-only WAL file with read-sharing enabled.
    fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>>;

    /// Atomically writes `data` into a brand-new staging file `tmp_path` (`CREATE_NEW`),
    /// flushes data to disk, atomically replaces `target_path` while holding the handle open
    /// (NTFS `FileRenameInfoEx` + `POSIX_SEMANTICS` + post-rename flush, with `MoveFileExW` fallback).
    fn write_and_atomic_replace(
        &self,
        tmp_path: &Path,
        target_path: &Path,
        data: &[u8],
    ) -> io::Result<()>;

    /// Atomically writes a user-facing vault file without applying local-only non-indexed attributes.
    fn write_vault_file_atomic(
        &self,
        tmp_path: &Path,
        target_path: &Path,
        data: &[u8],
    ) -> io::Result<()> {
        self.write_and_atomic_replace(tmp_path, target_path, data)
    }

    /// Creates a backup snapshot of `src` at `dst` via O(1) hardlink + atomic rename on NTFS,
    /// falling back to copy + flush + atomic replace on non-NTFS volumes.
    fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()>;

    /// Moves an existing file to `dst` (used for quarantining corrupt or external files).
    fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()>;
}

pub trait LockGuard: Send + Sync {}

pub trait WalHandle: Send {
    fn read_all(&mut self) -> io::Result<Vec<u8>>;
    fn append_and_sync(&mut self, frame: &[u8]) -> io::Result<()>;
    fn truncate_and_sync(&mut self, new_len: u64) -> io::Result<()>;
    fn file_len(&mut self) -> io::Result<u64>;
}

#[cfg(not(windows))]
pub mod posix_fs {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    #[cfg(unix)]
    use std::os::unix::io::AsRawFd;

    pub struct PosixFs;
    struct PosixLock(#[allow(dead_code)] File);
    impl LockGuard for PosixLock {}

    fn sync_file_durable(file: &File) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            // On macOS APFS/HFS+, F_FULLFSYNC flushes through drive write caches.
            let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) };
            if rc == 0 {
                return Ok(());
            }
        }
        file.sync_all()
    }

    fn sync_parent_dir(path: &Path) {
        if let Some(parent) = path.parent()
            && let Ok(dir) = File::open(parent)
        {
            let _ = dir.sync_all();
        }
    }

    struct PosixWal(File);
    impl WalHandle for PosixWal {
        fn read_all(&mut self) -> io::Result<Vec<u8>> {
            self.0.seek(SeekFrom::Start(0))?;
            let mut buf = Vec::new();
            self.0.read_to_end(&mut buf)?;
            Ok(buf)
        }
        fn append_and_sync(&mut self, frame: &[u8]) -> io::Result<()> {
            self.0.seek(SeekFrom::End(0))?;
            self.0.write_all(frame)?;
            sync_file_durable(&self.0)
        }
        fn truncate_and_sync(&mut self, new_len: u64) -> io::Result<()> {
            self.0.set_len(new_len)?;
            self.0.seek(SeekFrom::Start(new_len))?;
            sync_file_durable(&self.0)
        }
        fn file_len(&mut self) -> io::Result<u64> {
            Ok(self.0.metadata()?.len())
        }
    }

    impl FsOps for PosixFs {
        fn ensure_dir(&self, dir: &Path) -> io::Result<()> {
            #[cfg(unix)]
            {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                builder.create(dir)
            }
            #[cfg(not(unix))]
            {
                std::fs::create_dir_all(dir)
            }
        }
        fn ensure_vault_dir(&self, dir: &Path) -> io::Result<()> {
            std::fs::create_dir_all(dir)
        }
        fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
            match std::fs::symlink_metadata(path) {
                Ok(m) => Ok(m.file_type().is_symlink()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            }
        }
        fn exists(&self, path: &Path) -> bool {
            // Use symlink_metadata so dangling symlinks are detected instead of skipped.
            std::fs::symlink_metadata(path).is_ok()
        }
        fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
            let max_bytes = (crate::format::MAX_DOC_BYTES as u64).saturating_mul(2);
            let meta = std::fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "refusing to read symlink",
                ));
            }
            if meta.len() > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "file exceeds bounded read limit",
                ));
            }
            std::fs::read(path)
        }
        fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
            let mut out = Vec::new();
            for entry in std::fs::read_dir(dir)? {
                out.push(entry?.path());
            }
            Ok(out)
        }
        fn remove_file(&self, path: &Path) -> io::Result<()> {
            match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        }
        fn acquire_exclusive_lock(
            &self,
            path: &Path,
            payload: &[u8],
        ) -> io::Result<Box<dyn LockGuard>> {
            let mut opts = OpenOptions::new();
            opts.read(true).write(true).create(true);
            #[cfg(unix)]
            opts.mode(0o600);
            let mut f = opts.open(path)?;
            #[cfg(unix)]
            {
                let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            f.set_len(0)?;
            f.seek(SeekFrom::Start(0))?;
            f.write_all(payload)?;
            sync_file_durable(&f)?;
            Ok(Box::new(PosixLock(f)))
        }
        fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>> {
            let mut opts = OpenOptions::new();
            opts.read(true).write(true).create(true);
            #[cfg(unix)]
            opts.mode(0o600);
            let f = opts.open(path)?;
            Ok(Box::new(PosixWal(f)))
        }
        fn write_and_atomic_replace(
            &self,
            tmp: &Path,
            target: &Path,
            data: &[u8],
        ) -> io::Result<()> {
            write_posix_atomic_with_mode(tmp, target, data, 0o600)
        }
        fn write_vault_file_atomic(
            &self,
            tmp: &Path,
            target: &Path,
            data: &[u8],
        ) -> io::Result<()> {
            write_posix_atomic_with_mode(tmp, target, data, 0o644)
        }
        fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
            if std::fs::hard_link(src, tmp_link).is_ok() {
                std::fs::rename(tmp_link, dst)?;
                sync_parent_dir(dst);
                return Ok(());
            }
            let data = std::fs::read(src)?;
            self.write_and_atomic_replace(tmp_link, dst, &data)
        }
        fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
            std::fs::rename(src, dst)?;
            sync_parent_dir(dst);
            Ok(())
        }
    }

    fn write_posix_atomic_with_mode(
        tmp: &Path,
        target: &Path,
        data: &[u8],
        #[allow(unused_variables)] mode: u32,
    ) -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(mode);
        let mut f = opts.open(tmp)?;
        let write_res = f.write_all(data).and_then(|()| sync_file_durable(&f));
        drop(f);
        if let Err(err) = write_res {
            let _ = std::fs::remove_file(tmp);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(tmp, target) {
            let _ = std::fs::remove_file(tmp);
            return Err(err);
        }
        sync_parent_dir(target);
        Ok(())
    }
}

/// Checks whether `path` is a rejected symlink/junction using the active OS filesystem adapter.
pub fn is_symlink_or_junction(path: &Path, allow_cloud_placeholder: bool) -> io::Result<bool> {
    crate::store::default_fs_ops().is_rejected_reparse_point(path, allow_cloud_placeholder)
}

#[cfg(test)]
mod tests {
    use super::is_cloud_filter_reparse_tag;

    #[test]
    fn cloud_filter_tag_classification_rejects_symlinks_and_junctions() {
        assert!(!is_cloud_filter_reparse_tag(0xA000_000C)); // IO_REPARSE_TAG_SYMLINK
        assert!(!is_cloud_filter_reparse_tag(0xA000_0003)); // IO_REPARSE_TAG_MOUNT_POINT
        assert!(!is_cloud_filter_reparse_tag(0x0000_0000));
        assert!(!is_cloud_filter_reparse_tag(0x8000_001B)); // unrelated appexec link

        assert!(is_cloud_filter_reparse_tag(0x9000_001A)); // IO_REPARSE_TAG_CLOUD
        assert!(is_cloud_filter_reparse_tag(0x9000_101A)); // IO_REPARSE_TAG_CLOUD_1
        assert!(is_cloud_filter_reparse_tag(0x9000_601A)); // IO_REPARSE_TAG_CLOUD_6
        assert!(is_cloud_filter_reparse_tag(0x9000_F01A)); // IO_REPARSE_TAG_CLOUD_F
        assert!(is_cloud_filter_reparse_tag(0x8000_0021)); // IO_REPARSE_TAG_ONEDRIVE
    }
}
