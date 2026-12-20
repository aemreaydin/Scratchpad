use crate::{PlatformError, SecretStore, SecretStoreBackend};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HLOCAL, HWND, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

const DPAPI_ENTROPY: &[u8] = b"com.scratchpad.app.sync.keybundle.v1";

/// Windows secret store backed by user-scope DPAPI (`CryptProtectData` + `CRYPTPROTECT_UI_FORBIDDEN`
/// + domain-separated `pOptionalEntropy`) stored in a local Scratchpad-owned file.
pub struct WindowsSecretStore {
    storage_dir: PathBuf,
}

impl WindowsSecretStore {
    pub fn new(storage_dir: PathBuf) -> Self {
        Self { storage_dir }
    }

    fn secret_file(&self, account: &str) -> Result<PathBuf, PlatformError> {
        if account.is_empty()
            || account.len() > 64
            || !account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
            || account.contains("..")
        {
            return Err(PlatformError::Os {
                op: "secret_account_validate",
                detail: "invalid secret account identifier".to_owned(),
            });
        }
        Ok(self.storage_dir.join(format!("secret-{account}.dpapi")))
    }

    fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, PlatformError> {
        let mut in_buf = plain.to_vec();
        let mut entropy_buf = DPAPI_ENTROPY.to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: in_buf.len() as u32,
            pbData: in_buf.as_mut_ptr(),
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_buf.len() as u32,
            pbData: entropy_buf.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        let res = unsafe {
            CryptProtectData(
                &in_blob,
                PCWSTR::null(),
                Some(std::ptr::from_ref(&entropy_blob)),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        for b in &mut in_buf {
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        res.map_err(|e| PlatformError::Os {
            op: "dpapi_protect",
            detail: e.to_string(),
        })?;
        let protected = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let v = slice.to_vec();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
            v
        };
        Ok(protected)
    }

    fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, PlatformError> {
        let mut in_buf = cipher.to_vec();
        let mut entropy_buf = DPAPI_ENTROPY.to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: in_buf.len() as u32,
            pbData: in_buf.as_mut_ptr(),
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: entropy_buf.len() as u32,
            pbData: entropy_buf.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                Some(std::ptr::from_ref(&entropy_blob)),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
        .map_err(|e| PlatformError::Os {
            op: "dpapi_unprotect",
            detail: e.to_string(),
        })?;
        let plain = unsafe {
            let slice = std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize);
            let v = slice.to_vec();
            for b in slice {
                std::ptr::write_volatile(b, 0);
            }
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
            v
        };
        Ok(plain)
    }
}

impl SecretStore for WindowsSecretStore {
    fn backend(&self) -> SecretStoreBackend {
        SecretStoreBackend::WindowsDpapi
    }

    fn get_secret(&self, account: &str) -> Result<Option<Vec<u8>>, PlatformError> {
        let path = self.secret_file(account)?;
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(PlatformError::Os {
                    op: "dpapi_read",
                    detail: e.to_string(),
                });
            }
        };
        Self::dpapi_unprotect(&bytes).map(Some)
    }

    fn set_secret(&self, account: &str, secret: &[u8]) -> Result<(), PlatformError> {
        let path = self.secret_file(account)?;
        fs::create_dir_all(&self.storage_dir).map_err(|e| PlatformError::Os {
            op: "dpapi_mkdir",
            detail: e.to_string(),
        })?;
        let protected = Self::dpapi_protect(secret)?;
        let tmp = self
            .storage_dir
            .join(format!(".secret-{account}.{}.tmp", std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| PlatformError::Os {
                op: "dpapi_create_tmp",
                detail: e.to_string(),
            })?;
        if let Err(e) = f.write_all(&protected).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(PlatformError::Os {
                op: "dpapi_write_tmp",
                detail: e.to_string(),
            });
        }
        drop(f);
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            PlatformError::Os {
                op: "dpapi_rename",
                detail: e.to_string(),
            }
        })
    }

    fn delete_secret(&self, account: &str) -> Result<(), PlatformError> {
        let path = self.secret_file(account)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(PlatformError::Os {
                op: "dpapi_delete",
                detail: e.to_string(),
            }),
        }
    }
}

/// Opens the native Windows folder picker (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
pub fn pick_sync_folder(prompt: &str) -> Option<PathBuf> {
    let co_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let need_uninit = co_init.is_ok();
    let result = (|| -> Option<PathBuf> {
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()? };
        let opts = unsafe { dialog.GetOptions().ok()? };
        unsafe {
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .ok()?;
        }
        let title_wide: Vec<u16> = prompt.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
            dialog.Show(Some(HWND::default())).ok()?;
        }
        let item = unsafe { dialog.GetResult().ok()? };
        let raw_pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH).ok()? };
        let path_str = unsafe { raw_pwstr.to_string().ok() };
        unsafe { CoTaskMemFree(Some(raw_pwstr.0.cast())) };
        path_str.map(PathBuf::from)
    })();
    if need_uninit {
        unsafe { CoUninitialize() };
    }
    result
}

/// Reveals a folder in Windows Explorer.
pub fn reveal_path_in_file_manager(path: &Path) -> bool {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let hinst = unsafe {
        ShellExecuteW(
            None,
            w!("explore"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    (hinst.0 as isize) > 32
}

/// Writes sensitive secret text to the Windows clipboard while excluding it from Windows
/// Clipboard History (`CanIncludeInClipboardHistory = 0`) and cloud clipboard monitors
/// (`ExcludeClipboardContentFromMonitorProcessing`).
pub fn write_clipboard_secret_text(text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let mut utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * std::mem::size_of::<u16>();

    let ok = unsafe {
        if OpenClipboard(None).is_err() {
            false
        } else {
            let mut wrote = false;
            if EmptyClipboard().is_ok()
                && let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr.cast::<u16>(), utf16.len());
                    let _ = GlobalUnlock(hmem);
                    wrote = SetClipboardData(
                        CF_UNICODETEXT,
                        Some(windows::Win32::Foundation::HANDLE(hmem.0)),
                    )
                    .is_ok();
                }
            }
            if wrote {
                let fmt_monitor =
                    RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
                let fmt_history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
                for fmt in [fmt_monitor, fmt_history] {
                    if fmt != 0
                        && let Ok(hflag) = GlobalAlloc(GMEM_MOVEABLE, 4)
                    {
                        let p = GlobalLock(hflag);
                        if !p.is_null() {
                            *(p.cast::<u32>()) = 0u32;
                            let _ = GlobalUnlock(hflag);
                            let _ = SetClipboardData(
                                fmt,
                                Some(windows::Win32::Foundation::HANDLE(hflag.0)),
                            );
                        }
                    }
                }
            }
            let _ = CloseClipboard();
            wrote
        }
    };

    for u in &mut utf16 {
        unsafe { std::ptr::write_volatile(u, 0) };
    }
    ok
}

pub fn coordinated_read_file(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

pub fn coordinated_write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent dir"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".staging-{}-{}.tmp",
        std::process::id(),
        path.file_name().and_then(|n| n.to_str()).unwrap_or("env")
    ));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(e) = f.write_all(data).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
