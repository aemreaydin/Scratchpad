use std::io;
use std::path::{Path, PathBuf};

/// Microsoft Cloud Files reparse tag base (`IO_REPARSE_TAG_CLOUD`..`IO_REPARSE_TAG_CLOUD_F`).
/// High bits `0x9` (`M=1, D=1, N=0`): Microsoft-owned directory/file placeholder, NOT a name surrogate.
pub const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
pub const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0x0000_F000;
pub const REPARSE_TAG_NAME_SURROGATE_BIT: u32 = 0x2000_0000;

/// Returns `true` strictly for Microsoft Cloud Files placeholder tags (`IO_REPARSE_TAG_CLOUD*`),
/// rejecting symlinks (`0xA000_000C`), mount points/junctions (`0xA000_0003`), all name-surrogate
/// tags, and unrecognized third-party tags (fail-closed).
pub fn is_microsoft_cloud_placeholder_tag(tag: u32) -> bool {
    (tag & !IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD
        && (tag & REPARSE_TAG_NAME_SURROGATE_BIT) == 0
}

/// Non-hydrating security & cloud-eviction metadata for a path inside a user-chosen sync folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PathCloudState {
    /// True for symlinks, junctions, mount points, or unknown/unsafe reparse tags.
    pub is_unsafe_reparse: bool,
    /// True when backed by a recognized OS cloud placeholder (Windows Cloud Files or macOS APFS dataless).
    pub is_cloud_placeholder: bool,
    /// True when reading data will trigger network hydration (`RECALL_ON_OPEN`, `RECALL_ON_DATA_ACCESS`, or `SF_DATALESS`).
    pub is_dehydrated: bool,
}

/// Inspects a path for unsafe reparse points / symlinks and cloud placeholder eviction
/// without triggering network hydration.
pub fn inspect_cloud_path(path: &Path) -> io::Result<PathCloudState> {
    #[cfg(windows)]
    {
        crate::win_fs::inspect_cloud_path(path)
    }
    #[cfg(not(windows))]
    {
        posix_fs::inspect_cloud_path(path)
    }
}

/// Opts the current thread out of transparent macOS APFS dataless file materialization
/// (Apple TN3150: reads of evicted cloud files fail fast with `EDEADLK` instead of blocking UI).
/// No-op on non-macOS platforms.
pub fn set_thread_no_dataless_materialization() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn setiopolicy_np(
                iotype: libc::c_int,
                scope: libc::c_int,
                policy: libc::c_int,
            ) -> libc::c_int;
        }
        // <sys/resource.h>: IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES = 3,
        // IOPOL_SCOPE_THREAD = 1, IOPOL_MATERIALIZE_DATALESS_FILES_OFF = 1.
        const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
        const IOPOL_SCOPE_THREAD: libc::c_int = 1;
        const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: libc::c_int = 1;
        unsafe {
            let _ = setiopolicy_np(
                IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
                IOPOL_SCOPE_THREAD,
                IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
            );
        }
    }
}

/// Platform-abstracted filesystem primitives for crash-safe persistence and deterministic fault injection.
pub trait FsOps: Send + Sync {
    fn ensure_dir(&self, dir: &Path) -> io::Result<()>;
    fn is_reparse_point(&self, path: &Path) -> io::Result<bool>;
    fn exists(&self, path: &Path) -> bool;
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

    pub fn inspect_cloud_path(path: &Path) -> io::Result<PathCloudState> {
        match std::fs::symlink_metadata(path) {
            Ok(m) => {
                if m.file_type().is_symlink() {
                    return Ok(PathCloudState {
                        is_unsafe_reparse: true,
                        is_cloud_placeholder: false,
                        is_dehydrated: false,
                    });
                }
                #[cfg(target_os = "macos")]
                {
                    use std::os::macos::fs::MetadataExt;
                    // <sys/stat.h>: SF_DATALESS = 0x40000000
                    const SF_DATALESS: u32 = 0x4000_0000;
                    let dataless = (m.st_flags() & SF_DATALESS) != 0;
                    Ok(PathCloudState {
                        is_unsafe_reparse: false,
                        is_cloud_placeholder: dataless,
                        is_dehydrated: dataless,
                    })
                }
                #[cfg(not(target_os = "macos"))]
                {
                    Ok(PathCloudState::default())
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(PathCloudState::default()),
            Err(e) => Err(e),
        }
    }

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
        fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
            match std::fs::symlink_metadata(path) {
                Ok(m) => Ok(m.file_type().is_symlink()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            }
        }
        fn exists(&self, path: &Path) -> bool {
            path.exists()
        }
        fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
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
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);
            let mut f = opts.open(tmp)?;
            f.write_all(data)?;
            sync_file_durable(&f)?;
            drop(f);
            std::fs::rename(tmp, target)?;
            sync_parent_dir(target);
            Ok(())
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
}
