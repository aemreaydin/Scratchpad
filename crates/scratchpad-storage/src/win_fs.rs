use crate::error::win_codes;
use crate::fs_ops::{
    FsOps, LockGuard, PathCloudState, WalHandle, is_microsoft_cloud_placeholder_tag,
};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, CreateHardLinkW, DELETE, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_BEGIN, FILE_END, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_RENAME_INFO,
    FILE_RENAME_INFO_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo,
    FileRenameInfoEx, FlushFileBuffers, GetFileAttributesW, GetFileInformationByHandleEx,
    GetFileSizeEx, INVALID_FILE_ATTRIBUTES, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    LockFileEx, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_ALWAYS,
    OPEN_EXISTING, ReadFile, SetEndOfFile, SetFileAttributesW, SetFileInformationByHandle,
    SetFilePointerEx, WriteFile,
};
use windows::Win32::System::IO::OVERLAPPED;
use windows::core::PCWSTR;

// Win32 SDK winbase.h FILE_RENAME_INFO::Flags values for FileRenameInfoEx.
const FILE_RENAME_FLAG_REPLACE_IF_EXISTS: u32 = 0x0000_0001;
const FILE_RENAME_FLAG_POSIX_SEMANTICS: u32 = 0x0000_0002;
const FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG: u32 = 0x0040_0000;

/// Inspects a path's NTFS reparse tag and cloud recall flags without following symlinks
/// and without triggering Cloud Files hydration (`dwDesiredAccess = 0`).
pub fn inspect_cloud_path(path: &Path) -> io::Result<PathCloudState> {
    let wide = to_verbatim_wide(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
            || err.kind() == io::ErrorKind::NotFound
        {
            return Ok(PathCloudState::default());
        }
        return Err(err);
    }

    let is_dehydrated = (attrs
        & (FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG))
        != 0;
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
        return Ok(PathCloudState {
            is_unsafe_reparse: false,
            is_cloud_placeholder: false,
            is_dehydrated,
        });
    }

    let sa = non_inheritable_sa();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0, // metadata-only query: never hydrates dehydrated cloud placeholders
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            Some(&sa),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
        .map_err(win_to_io)?
    };
    let owned = OwnedHandle(handle);

    let mut tag_info = FILE_ATTRIBUTE_TAG_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            owned.0,
            FileAttributeTagInfo,
            (&mut tag_info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
        .map_err(win_to_io)?;
    }

    if is_microsoft_cloud_placeholder_tag(tag_info.ReparseTag) {
        Ok(PathCloudState {
            is_unsafe_reparse: false,
            is_cloud_placeholder: true,
            is_dehydrated,
        })
    } else {
        Ok(PathCloudState {
            is_unsafe_reparse: true,
            is_cloud_placeholder: false,
            is_dehydrated: false,
        })
    }
}

pub struct Win32Fs;

struct OwnedHandle(HANDLE);
// Win32 file HANDLEs are kernel object handles safe to transfer across threads.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct Win32LockGuard {
    _handle: OwnedHandle,
}

impl LockGuard for Win32LockGuard {}

struct Win32WalHandle {
    handle: OwnedHandle,
}

impl WalHandle for Win32WalHandle {
    fn read_all(&mut self) -> io::Result<Vec<u8>> {
        let len = self.file_len()? as usize;
        let mut new_pos = 0i64;
        unsafe {
            SetFilePointerEx(self.handle.0, 0, Some(&mut new_pos), FILE_BEGIN)
                .map_err(win_to_io)?;
        }
        let mut buf = vec![0u8; len];
        let mut total = 0usize;
        while total < len {
            let chunk = (len - total).min(u32::MAX as usize) as u32;
            let mut read = 0u32;
            unsafe {
                ReadFile(
                    self.handle.0,
                    Some(&mut buf[total..total + chunk as usize]),
                    Some(&mut read),
                    None,
                )
                .map_err(win_to_io)?;
            }
            if read == 0 {
                break;
            }
            total += read as usize;
        }
        buf.truncate(total);
        Ok(buf)
    }

    fn append_and_sync(&mut self, frame: &[u8]) -> io::Result<()> {
        let pre_len = self.file_len()?;
        let mut pos = 0i64;
        unsafe {
            SetFilePointerEx(self.handle.0, 0, Some(&mut pos), FILE_END).map_err(win_to_io)?;
        }
        if let Err(err) = write_all_handle(self.handle.0, frame) {
            // Roll back partial write on disk-full or I/O failure so WAL stays clean.
            let _ = self.truncate_and_sync(pre_len);
            return Err(err);
        }
        unsafe { FlushFileBuffers(self.handle.0).map_err(win_to_io) }
    }

    fn truncate_and_sync(&mut self, new_len: u64) -> io::Result<()> {
        let mut pos = 0i64;
        unsafe {
            SetFilePointerEx(self.handle.0, new_len as i64, Some(&mut pos), FILE_BEGIN)
                .map_err(win_to_io)?;
            SetEndOfFile(self.handle.0).map_err(win_to_io)?;
            FlushFileBuffers(self.handle.0).map_err(win_to_io)
        }
    }

    fn file_len(&mut self) -> io::Result<u64> {
        let mut size = 0i64;
        unsafe { GetFileSizeEx(self.handle.0, &mut size).map_err(win_to_io)? };
        Ok(size.max(0) as u64)
    }
}

fn win_to_io(err: windows::core::Error) -> io::Error {
    let raw = err.code().0;
    // Extract Win32 error code from HRESULT_FROM_WIN32 (0x8007XXXX) if applicable.
    let code = if (raw as u32) & 0xFFFF_0000 == 0x8007_0000 {
        raw & 0xFFFF
    } else {
        raw
    };
    io::Error::from_raw_os_error(code)
}

/// Converts a path into a verbatim extended-length `\\?\` UTF-16 null-terminated string
/// so Win32 APIs handle paths exceeding `MAX_PATH` (260 chars).
pub fn to_verbatim_wide(path: &Path) -> Vec<u16> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let s = abs.to_string_lossy();
    let prefixed = if s.starts_with(r"\\?\") {
        s.into_owned()
    } else if let Some(unc) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{s}")
    };
    prefixed.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_plain_wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn non_inheritable_sa() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: false.into(),
    }
}

fn write_all_handle(handle: HANDLE, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let mut written = 0u32;
        unsafe {
            WriteFile(handle, Some(data), Some(&mut written), None).map_err(win_to_io)?;
        }
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "WriteFile wrote 0 bytes",
            ));
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn mark_not_content_indexed(path: &Path) {
    let wide = to_verbatim_wide(path);
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0) == 0 {
            let _ = SetFileAttributesW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(attrs | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0),
            );
        }
    }
}

fn rename_open_handle_posix(handle: HANDLE, target_path: &Path) -> io::Result<()> {
    // With RootDirectory = NULL, FileRenameInfoEx resolves FileName as a full path (not relative to handle's dir).
    let wide_with_nul = to_verbatim_wide(target_path);
    let name_u16 = &wide_with_nul[..wide_with_nul.len() - 1];
    let name_bytes_len = std::mem::size_of_val(name_u16);
    let header_size = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let total_size = header_size + name_bytes_len + 2; // null terminator

    let mut buffer = vec![0u8; total_size];
    unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).Anonymous = FILE_RENAME_INFO_0 {
            Flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
        };
        (*info).RootDirectory = HANDLE::default();
        (*info).FileNameLength = name_bytes_len as u32;
        let dst_name = buffer.as_mut_ptr().add(header_size).cast::<u16>();
        std::ptr::copy_nonoverlapping(name_u16.as_ptr(), dst_name, name_u16.len());
        *dst_name.add(name_u16.len()) = 0;

        SetFileInformationByHandle(
            handle,
            FileRenameInfoEx,
            buffer.as_ptr().cast(),
            total_size as u32,
        )
        .map_err(win_to_io)
    }
}

impl FsOps for Win32Fs {
    fn ensure_dir(&self, dir: &Path) -> io::Result<()> {
        let wide_str = to_verbatim_wide(dir);
        // Strip NUL for std::fs::create_dir_all with verbatim prefix so >260 char dirs work.
        let verbatim_path =
            PathBuf::from(String::from_utf16_lossy(&wide_str[..wide_str.len() - 1]));
        std::fs::create_dir_all(&verbatim_path)?;
        mark_not_content_indexed(dir);
        Ok(())
    }

    fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
        let wide = to_verbatim_wide(path);
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
                || err.kind() == io::ErrorKind::NotFound
            {
                return Ok(false);
            }
            return Err(err);
        }
        Ok((attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0)
    }

    fn exists(&self, path: &Path) -> bool {
        let wide = to_verbatim_wide(path);
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        attrs != INVALID_FILE_ATTRIBUTES
    }

    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
        let wide = to_verbatim_wide(path);
        let sa = non_inheritable_sa();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                Some(&sa),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(win_to_io)?
        };
        let mut owned = Win32WalHandle {
            handle: OwnedHandle(handle),
        };
        owned.read_all()
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        let wide = to_verbatim_wide(dir);
        let verbatim_dir = PathBuf::from(String::from_utf16_lossy(&wide[..wide.len() - 1]));
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&verbatim_dir)? {
            let entry = entry?;
            out.push(dir.join(entry.file_name()));
        }
        Ok(out)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let wide = to_verbatim_wide(path);
        let verbatim = PathBuf::from(String::from_utf16_lossy(&wide[..wide.len() - 1]));
        match std::fs::remove_file(verbatim) {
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
        let wide = to_verbatim_wide(path);
        let sa = non_inheritable_sa();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_READ,
                Some(&sa),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
                None,
            )
            .map_err(win_to_io)?
        };
        let owned = OwnedHandle(handle);

        let mut overlapped = OVERLAPPED::default();
        unsafe {
            LockFileEx(
                owned.0,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                Some(0),
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
            .map_err(win_to_io)?;
        }

        let mut pos = 0i64;
        unsafe {
            SetFilePointerEx(owned.0, 0, Some(&mut pos), FILE_BEGIN).map_err(win_to_io)?;
            SetEndOfFile(owned.0).map_err(win_to_io)?;
        }
        write_all_handle(owned.0, payload)?;
        unsafe {
            FlushFileBuffers(owned.0).map_err(win_to_io)?;
        }

        Ok(Box::new(Win32LockGuard { _handle: owned }))
    }

    fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>> {
        let wide = to_verbatim_wide(path);
        let sa = non_inheritable_sa();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_READ,
                Some(&sa),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
                None,
            )
            .map_err(win_to_io)?
        };
        Ok(Box::new(Win32WalHandle {
            handle: OwnedHandle(handle),
        }))
    }

    fn write_and_atomic_replace(
        &self,
        tmp_path: &Path,
        target_path: &Path,
        data: &[u8],
    ) -> io::Result<()> {
        let tmp_wide = to_verbatim_wide(tmp_path);
        let sa = non_inheritable_sa();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(tmp_wide.as_ptr()),
                (FILE_GENERIC_WRITE | DELETE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                Some(&sa),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
                None,
            )
            .map_err(win_to_io)?
        };
        let owned = OwnedHandle(handle);

        if let Err(err) = write_all_handle(owned.0, data)
            .and_then(|()| unsafe { FlushFileBuffers(owned.0).map_err(win_to_io) })
        {
            drop(owned);
            let _ = self.remove_file(tmp_path);
            return Err(err);
        }

        // Primary NTFS path: rename while handle stays open so AV on-close scans cannot race the swap.
        match rename_open_handle_posix(owned.0, target_path) {
            Ok(()) => {
                // Post-rename FlushFileBuffers triggers NTFS LfsFlushToLsn for rename metadata durability.
                unsafe { FlushFileBuffers(owned.0).map_err(win_to_io)? };
                drop(owned);
                Ok(())
            }
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    Some(
                        win_codes::ERROR_NOT_SUPPORTED
                            | win_codes::ERROR_INVALID_PARAMETER
                            | win_codes::ERROR_INVALID_FUNCTION
                    )
                ) =>
            {
                // FAT32 / exFAT fallback
                drop(owned);
                let dst_wide = to_verbatim_wide(target_path);
                let res = unsafe {
                    MoveFileExW(
                        PCWSTR(tmp_wide.as_ptr()),
                        PCWSTR(dst_wide.as_ptr()),
                        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                    )
                    .map_err(win_to_io)
                };
                if res.is_err() {
                    let _ = self.remove_file(tmp_path);
                }
                res
            }
            Err(err) => {
                drop(owned);
                let _ = self.remove_file(tmp_path);
                Err(err)
            }
        }
    }

    fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
        let src_wide = to_verbatim_wide(src);
        let link_wide = to_verbatim_wide(tmp_link);
        let link_res = unsafe {
            CreateHardLinkW(PCWSTR(link_wide.as_ptr()), PCWSTR(src_wide.as_ptr()), None)
                .map_err(win_to_io)
        };
        if link_res.is_ok() {
            let dst_wide = to_verbatim_wide(dst);
            let mv = unsafe {
                MoveFileExW(
                    PCWSTR(link_wide.as_ptr()),
                    PCWSTR(dst_wide.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
                .map_err(win_to_io)
            };
            if mv.is_err() {
                let _ = self.remove_file(tmp_link);
            }
            return mv;
        }
        // Fallback for FAT32/exFAT where hardlinks return ERROR_INVALID_FUNCTION / NOT_SUPPORTED.
        let _ = to_plain_wide;
        let data = self.read_all(src)?;
        self.write_and_atomic_replace(tmp_link, dst, &data)
    }

    fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
        let src_wide = to_verbatim_wide(src);
        let dst_wide = to_verbatim_wide(dst);
        unsafe {
            MoveFileExW(
                PCWSTR(src_wide.as_ptr()),
                PCWSTR(dst_wide.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
            .map_err(win_to_io)
        }
    }
}
