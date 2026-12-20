use std::io;
use std::path::PathBuf;
use thiserror::Error;

pub type StorageResult<T> = Result<T, StorageError>;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("storage directory is already locked by another instance (pid={pid:?})")]
    AlreadyLocked { pid: Option<u32> },

    #[error("disk full or quota exceeded during {op}")]
    DiskFull { op: &'static str },

    #[error("storage device unavailable during {op} (os_error={code})")]
    DeviceUnavailable { op: &'static str, code: i32 },

    #[error("cloud file provider unavailable for {path:?}")]
    CloudFileUnavailable { path: PathBuf },

    #[error("refusing to follow reparse point / symlink at {path:?}")]
    ReparsePointRejected { path: PathBuf },

    #[error("document exceeds maximum size of {max} bytes (got {actual})")]
    DocumentTooLarge { max: usize, actual: usize },

    #[error("transient file lock persisted past retry budget during {op}: {source}")]
    LockTimeout {
        op: &'static str,
        #[source]
        source: io::Error,
    },

    #[error("invalid storage data: {detail}")]
    InvalidData { detail: String },

    #[error("i/o error during {op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: io::Error,
    },
}

#[cfg(windows)]
pub mod win_codes {
    pub const ERROR_INVALID_FUNCTION: i32 = 1;
    pub const ERROR_ACCESS_DENIED: i32 = 5;
    pub const ERROR_NOT_SAME_DEVICE: i32 = 17;
    pub const ERROR_WRITE_PROTECT: i32 = 19;
    pub const ERROR_DEVICE_NOT_READY: i32 = 21;
    pub const ERROR_SHARING_VIOLATION: i32 = 32;
    pub const ERROR_LOCK_VIOLATION: i32 = 33;
    pub const ERROR_HANDLE_DISK_FULL: i32 = 39;
    pub const ERROR_NOT_SUPPORTED: i32 = 50;
    pub const ERROR_INVALID_PARAMETER: i32 = 87;
    pub const ERROR_DISK_FULL: i32 = 112;
    pub const ERROR_DELETE_PENDING: i32 = 303;
    pub const ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING: i32 = 362;
    pub const ERROR_IO_DEVICE: i32 = 1117;
}

impl StorageError {
    pub fn classify_io(op: &'static str, err: io::Error, path: Option<PathBuf>) -> Self {
        #[cfg(windows)]
        if let Some(code) = err.raw_os_error() {
            use win_codes::*;
            return match code {
                ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => Self::DiskFull { op },
                ERROR_WRITE_PROTECT | ERROR_DEVICE_NOT_READY | ERROR_IO_DEVICE => {
                    Self::DeviceUnavailable { op, code }
                }
                ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING => Self::CloudFileUnavailable {
                    path: path.unwrap_or_default(),
                },
                _ => Self::Io { op, source: err },
            };
        }
        #[cfg(unix)]
        if let Some(code) = err.raw_os_error() {
            return match code {
                libc::ENOSPC | libc::EDQUOT => Self::DiskFull { op },
                libc::EROFS | libc::EIO | libc::ENXIO | libc::ENODEV => {
                    Self::DeviceUnavailable { op, code }
                }
                _ => Self::Io { op, source: err },
            };
        }
        let _ = path;
        Self::Io { op, source: err }
    }

    pub fn is_retryable_io(err: &io::Error) -> bool {
        #[cfg(windows)]
        if let Some(code) = err.raw_os_error() {
            use win_codes::*;
            return matches!(
                code,
                ERROR_SHARING_VIOLATION
                    | ERROR_ACCESS_DENIED
                    | ERROR_LOCK_VIOLATION
                    | ERROR_DELETE_PENDING
            );
        }
        #[cfg(unix)]
        if let Some(code) = err.raw_os_error() {
            return matches!(code, libc::EAGAIN | libc::EBUSY | libc::EINTR);
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = err;
        }
        false
    }

    pub fn is_non_retryable_io(err: &io::Error) -> bool {
        #[cfg(windows)]
        if let Some(code) = err.raw_os_error() {
            use win_codes::*;
            return matches!(
                code,
                ERROR_DISK_FULL
                    | ERROR_HANDLE_DISK_FULL
                    | ERROR_WRITE_PROTECT
                    | ERROR_DEVICE_NOT_READY
                    | ERROR_IO_DEVICE
                    | ERROR_NOT_SAME_DEVICE
                    | ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING
            );
        }
        #[cfg(unix)]
        if let Some(code) = err.raw_os_error() {
            return matches!(
                code,
                libc::ENOSPC
                    | libc::EDQUOT
                    | libc::EROFS
                    | libc::EIO
                    | libc::ENXIO
                    | libc::ENODEV
                    | libc::EXDEV
            );
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = err;
        }
        false
    }
}
