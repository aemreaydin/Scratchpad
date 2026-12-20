use crate::{PlatformError, SecretStore, SecretStoreBackend};
use block2::RcBlock;
use objc2_app_kit::{
    NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSWorkspace,
};
use objc2_core_foundation::{CFBoolean, CFData, CFMutableDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSData, NSError, NSFileCoordinator, NSFileCoordinatorReadingOptions,
    NSFileCoordinatorWritingOptions, NSString, NSURL,
};
use std::cell::RefCell;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, Ordering};

const KEYCHAIN_SERVICE: &str = "com.scratchpad.app.sync";
const ERR_SEC_SUCCESS: i32 = 0;
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: *const c_void;
    static kSecClassGenericPassword: *const c_void;
    static kSecAttrService: *const c_void;
    static kSecAttrAccount: *const c_void;
    static kSecValueData: *const c_void;
    static kSecReturnData: *const c_void;
    static kSecMatchLimit: *const c_void;
    static kSecMatchLimitOne: *const c_void;
    static kSecAttrSynchronizable: *const c_void;
    static kSecAttrAccessible: *const c_void;
    static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: *const c_void;
    static kSecUseDataProtectionKeychain: *const c_void;

    fn SecItemAdd(attributes: *const c_void, result: *mut *const c_void) -> i32;
    fn SecItemCopyMatching(query: *const c_void, result: *mut *const c_void) -> i32;
    fn SecItemUpdate(query: *const c_void, attributes_to_update: *const c_void) -> i32;
    fn SecItemDelete(query: *const c_void) -> i32;
}

type KeychainDict = CFMutableDictionary<CFString, CFType>;

/// macOS secret store preferring the Data Protection Keychain (`kSecUseDataProtectionKeychain`)
/// with `kSecAttrSynchronizable = false`, falling back cleanly to a `0o600` local file inside
/// `fallback_dir` when running unentitled/ad-hoc dev or CI builds (`-34018` / `-25308`).
pub struct MacSecretStore {
    fallback_dir: PathBuf,
    /// 0 = DataProtectionKeychain, 1 = LocalFileFallback
    active_backend: AtomicU8,
}

impl MacSecretStore {
    pub fn new(fallback_dir: PathBuf) -> Self {
        Self {
            fallback_dir,
            active_backend: AtomicU8::new(0),
        }
    }

    fn fallback_file(&self, account: &str) -> Result<PathBuf, PlatformError> {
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
        Ok(self.fallback_dir.join(format!("secret-{account}.bin")))
    }

    fn build_base_query(account: &str) -> CFRetained<KeychainDict> {
        let dict = KeychainDict::empty();
        let service = CFString::from_str(KEYCHAIN_SERVICE);
        let acct = CFString::from_str(account);
        let cf_true = CFBoolean::new(true);
        let cf_false = CFBoolean::new(false);
        unsafe {
            let opaque = Some(dict.as_opaque());
            CFMutableDictionary::set_value(opaque, kSecClass, kSecClassGenericPassword);
            CFMutableDictionary::set_value(
                opaque,
                kSecAttrService,
                (service.as_ref() as *const CFString).cast(),
            );
            CFMutableDictionary::set_value(
                opaque,
                kSecAttrAccount,
                (acct.as_ref() as *const CFString).cast(),
            );
            CFMutableDictionary::set_value(
                opaque,
                kSecAttrSynchronizable,
                (cf_false as *const CFBoolean).cast(),
            );
            CFMutableDictionary::set_value(
                opaque,
                kSecUseDataProtectionKeychain,
                (cf_true as *const CFBoolean).cast(),
            );
        }
        dict
    }

    fn should_fallback(status: i32) -> bool {
        matches!(
            status,
            ERR_SEC_MISSING_ENTITLEMENT | ERR_SEC_INTERACTION_NOT_ALLOWED
        )
    }

    fn get_fallback(&self, account: &str) -> Result<Option<Vec<u8>>, PlatformError> {
        let path = self.fallback_file(account)?;
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(PlatformError::Os {
                op: "secret_fallback_read",
                detail: e.to_string(),
            }),
        }
    }

    fn set_fallback(&self, account: &str, secret: &[u8]) -> Result<(), PlatformError> {
        let path = self.fallback_file(account)?;
        if let Some(parent) = path.parent() {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(parent).map_err(|e| PlatformError::Os {
                op: "secret_fallback_mkdir",
                detail: e.to_string(),
            })?;
        }
        let tmp = self
            .fallback_dir
            .join(format!(".secret-{account}.{}.tmp", std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| PlatformError::Os {
                op: "secret_fallback_create",
                detail: e.to_string(),
            })?;
        if let Err(e) = f.write_all(secret).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(PlatformError::Os {
                op: "secret_fallback_write",
                detail: e.to_string(),
            });
        }
        drop(f);
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            PlatformError::Os {
                op: "secret_fallback_rename",
                detail: e.to_string(),
            }
        })
    }

    fn delete_fallback(&self, account: &str) -> Result<(), PlatformError> {
        let path = self.fallback_file(account)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(PlatformError::Os {
                op: "secret_fallback_delete",
                detail: e.to_string(),
            }),
        }
    }
}

impl SecretStore for MacSecretStore {
    fn backend(&self) -> SecretStoreBackend {
        if self.active_backend.load(Ordering::Acquire) == 0 {
            SecretStoreBackend::MacOsDataProtectionKeychain
        } else {
            SecretStoreBackend::MacOsLocalFileFallback
        }
    }

    fn get_secret(&self, account: &str) -> Result<Option<Vec<u8>>, PlatformError> {
        if self.active_backend.load(Ordering::Acquire) == 1 {
            return self.get_fallback(account);
        }
        let query = Self::build_base_query(account);
        let cf_true = CFBoolean::new(true);
        unsafe {
            let opaque = Some(query.as_opaque());
            CFMutableDictionary::set_value(
                opaque,
                kSecReturnData,
                (cf_true as *const CFBoolean).cast(),
            );
            CFMutableDictionary::set_value(opaque, kSecMatchLimit, kSecMatchLimitOne);
        }

        let mut out_ptr: *const c_void = std::ptr::null();
        let status = unsafe {
            SecItemCopyMatching(
                (query.as_opaque() as *const CFMutableDictionary).cast(),
                &mut out_ptr,
            )
        };
        if status == ERR_SEC_SUCCESS {
            let Some(non_null) = NonNull::new(out_ptr as *mut CFType) else {
                return Ok(None);
            };
            // `SecItemCopyMatching` follows CoreFoundation Create Rule when returning data.
            let retained = unsafe { CFRetained::from_raw(non_null) };
            let data = retained
                .downcast::<CFData>()
                .map_err(|_| PlatformError::Os {
                    op: "keychain_get_downcast",
                    detail: "unexpected keychain result type".to_owned(),
                })?;
            return Ok(Some(data.to_vec()));
        }
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(None);
        }
        if Self::should_fallback(status) {
            self.active_backend.store(1, Ordering::Release);
            return self.get_fallback(account);
        }
        Err(PlatformError::Os {
            op: "keychain_get",
            detail: format!("OSStatus {status}"),
        })
    }

    fn set_secret(&self, account: &str, secret: &[u8]) -> Result<(), PlatformError> {
        if self.active_backend.load(Ordering::Acquire) == 1 {
            return self.set_fallback(account, secret);
        }
        let attrs = Self::build_base_query(account);
        let data = CFData::from_bytes(secret);
        unsafe {
            let opaque = Some(attrs.as_opaque());
            CFMutableDictionary::set_value(
                opaque,
                kSecValueData,
                (data.as_ref() as *const CFData).cast(),
            );
            CFMutableDictionary::set_value(
                opaque,
                kSecAttrAccessible,
                kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            );
        }

        let status = unsafe {
            SecItemAdd(
                (attrs.as_opaque() as *const CFMutableDictionary).cast(),
                std::ptr::null_mut(),
            )
        };
        if status == ERR_SEC_SUCCESS {
            return Ok(());
        }
        if status == ERR_SEC_DUPLICATE_ITEM {
            let query = Self::build_base_query(account);
            let update = KeychainDict::empty();
            unsafe {
                CFMutableDictionary::set_value(
                    Some(update.as_opaque()),
                    kSecValueData,
                    (data.as_ref() as *const CFData).cast(),
                );
            }
            let upd_status = unsafe {
                SecItemUpdate(
                    (query.as_opaque() as *const CFMutableDictionary).cast(),
                    (update.as_opaque() as *const CFMutableDictionary).cast(),
                )
            };
            if upd_status == ERR_SEC_SUCCESS {
                return Ok(());
            }
            if Self::should_fallback(upd_status) {
                self.active_backend.store(1, Ordering::Release);
                return self.set_fallback(account, secret);
            }
            return Err(PlatformError::Os {
                op: "keychain_update",
                detail: format!("OSStatus {upd_status}"),
            });
        }
        if Self::should_fallback(status) {
            self.active_backend.store(1, Ordering::Release);
            return self.set_fallback(account, secret);
        }
        Err(PlatformError::Os {
            op: "keychain_add",
            detail: format!("OSStatus {status}"),
        })
    }

    fn delete_secret(&self, account: &str) -> Result<(), PlatformError> {
        if self.active_backend.load(Ordering::Acquire) == 1 {
            return self.delete_fallback(account);
        }
        let query = Self::build_base_query(account);
        let status =
            unsafe { SecItemDelete((query.as_opaque() as *const CFMutableDictionary).cast()) };
        if status == ERR_SEC_SUCCESS || status == ERR_SEC_ITEM_NOT_FOUND {
            let _ = self.delete_fallback(account);
            return Ok(());
        }
        if Self::should_fallback(status) {
            self.active_backend.store(1, Ordering::Release);
            return self.delete_fallback(account);
        }
        Err(PlatformError::Os {
            op: "keychain_delete",
            detail: format!("OSStatus {status}"),
        })
    }
}

/// Opens a native macOS folder picker (`NSOpenPanel`). Must be invoked on the main thread.
pub fn pick_sync_folder(prompt: &str) -> Option<PathBuf> {
    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(true);
    let title = NSString::from_str(prompt);
    panel.setMessage(Some(&title));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let url = panel.URL()?;
    let path = url.path()?;
    Some(PathBuf::from(path.to_string()))
}

/// Reveals a folder or file in Finder.
pub fn reveal_path_in_file_manager(path: &Path) -> bool {
    let Some(path_str) = path.to_str() else {
        return false;
    };
    let ns_path = NSString::from_str(path_str);
    let url = NSURL::fileURLWithPath(&ns_path);
    let urls = NSArray::from_retained_slice(&[url]);
    let workspace = NSWorkspace::sharedWorkspace();
    workspace.activateFileViewerSelectingURLs(&urls);
    true
}

/// Writes a sensitive secret (such as a Recovery Key) to the macOS pasteboard tagged with
/// `org.nspasteboard.TransientType` and `org.nspasteboard.ConcealedType` so clipboard managers
/// exclude it from history.
pub fn write_clipboard_secret_text(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns_text = NSString::from_str(text);
    let ok = unsafe { pasteboard.setString_forType(&ns_text, NSPasteboardTypeString) };
    if ok {
        let empty = NSData::new();
        let transient = NSString::from_str("org.nspasteboard.TransientType");
        let concealed = NSString::from_str("org.nspasteboard.ConcealedType");
        pasteboard.setData_forType(Some(&empty), &transient);
        pasteboard.setData_forType(Some(&empty), &concealed);
    }
    ok
}

/// Reads a file inside an iCloud Drive / FileProvider directory via `NSFileCoordinator`.
/// Intended strictly for background sync worker threads (never the UI thread).
pub fn coordinated_read_file(path: &Path) -> io::Result<Vec<u8>> {
    let Some(path_str) = path.to_str() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "non-UTF-8 path",
        ));
    };
    let ns_path = NSString::from_str(path_str);
    let url = NSURL::fileURLWithPath(&ns_path);
    let coordinator = NSFileCoordinator::new();
    let result: RefCell<Option<io::Result<Vec<u8>>>> = RefCell::new(None);
    let mut coord_err: Option<objc2::rc::Retained<NSError>> = None;

    {
        let block = RcBlock::new(|new_url: NonNull<NSURL>| {
            let target = unsafe { new_url.as_ref() }
                .path()
                .map(|p| PathBuf::from(p.to_string()))
                .unwrap_or_else(|| path.to_path_buf());
            *result.borrow_mut() = Some(fs::read(&target));
        });

        coordinator.coordinateReadingItemAtURL_options_error_byAccessor(
            &url,
            NSFileCoordinatorReadingOptions::empty(),
            Some(&mut coord_err),
            &block,
        );
    }

    if let Some(err) = coord_err {
        return Err(io::Error::other(err.localizedDescription().to_string()));
    }
    result
        .into_inner()
        .unwrap_or_else(|| Err(io::Error::other("NSFileCoordinator reader did not run")))
}

/// Atomically writes a file inside an iCloud Drive / FileProvider directory via `NSFileCoordinator`.
/// Intended strictly for background sync worker threads.
pub fn coordinated_write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let Some(path_str) = path.to_str() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "non-UTF-8 path",
        ));
    };
    let ns_path = NSString::from_str(path_str);
    let url = NSURL::fileURLWithPath(&ns_path);
    let coordinator = NSFileCoordinator::new();
    let result: RefCell<Option<io::Result<()>>> = RefCell::new(None);
    let mut coord_err: Option<objc2::rc::Retained<NSError>> = None;

    {
        let block = RcBlock::new(|new_url: NonNull<NSURL>| {
            let target = unsafe { new_url.as_ref() }
                .path()
                .map(|p| PathBuf::from(p.to_string()))
                .unwrap_or_else(|| path.to_path_buf());
            let write_res = (|| -> io::Result<()> {
                let parent = target
                    .parent()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent dir"))?;
                fs::create_dir_all(parent)?;
                let tmp = parent.join(format!(
                    ".staging-{}-{}.tmp",
                    std::process::id(),
                    target.file_name().and_then(|n| n.to_str()).unwrap_or("env")
                ));
                let mut f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                if let Err(e) = f.write_all(data).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                drop(f);
                fs::rename(&tmp, &target).inspect_err(|_| {
                    let _ = fs::remove_file(&tmp);
                })
            })();
            *result.borrow_mut() = Some(write_res);
        });

        coordinator.coordinateWritingItemAtURL_options_error_byAccessor(
            &url,
            NSFileCoordinatorWritingOptions::ForReplacing,
            Some(&mut coord_err),
            &block,
        );
    }

    if let Some(err) = coord_err {
        return Err(io::Error::other(err.localizedDescription().to_string()));
    }
    result
        .into_inner()
        .unwrap_or_else(|| Err(io::Error::other("NSFileCoordinator writer did not run")))
}
