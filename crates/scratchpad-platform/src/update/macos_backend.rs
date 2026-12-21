#![cfg(target_os = "macos")]

use super::crypto::p1363_to_der_ecdsa_sig;
use super::manifest::{CryptoProvider, is_allowed_update_url};
use super::{
    CodeSignOutcome, CodeSignatureVerifier, HttpFetchResult, HttpTransport, InstallMode,
    LockedStagedFile, StagingGuard, UPDATE_USER_AGENT, UpdateError, is_dev_target_path,
};
use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSData, NSError, NSHTTPCookieAcceptPolicy, NSHTTPURLResponse, NSMutableURLRequest, NSString,
    NSURL, NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURLSessionConfiguration,
    NSURLSessionDataTask, ns_string,
};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[link(name = "System")]
unsafe extern "C" {
    fn CC_SHA256(data: *const c_void, len: u32, md: *mut u8) -> *mut u8;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeyCreateWithData(
        key_data: *const c_void,
        attributes: *const c_void,
        error: *mut *mut c_void,
    ) -> *mut c_void;
    fn SecKeyVerifySignature(
        key: *const c_void,
        algorithm: *const c_void,
        signed_data: *const c_void,
        signature: *const c_void,
        error: *mut *mut c_void,
    ) -> bool;
    fn SecStaticCodeCreateWithPath(
        path: *const c_void,
        flags: u32,
        static_code: *mut *mut c_void,
    ) -> i32;
    fn SecRequirementCreateWithString(
        text: *const c_void,
        flags: u32,
        requirement: *mut *mut c_void,
    ) -> i32;
    fn SecStaticCodeCheckValidityWithErrors(
        static_code: *const c_void,
        flags: u32,
        requirement: *const c_void,
        errors: *mut *mut c_void,
    ) -> i32;
    static kSecAttrKeyType: *const c_void;
    static kSecAttrKeyTypeECSECPrimeRandom: *const c_void;
    static kSecAttrKeyClass: *const c_void;
    static kSecAttrKeyClassPublic: *const c_void;
    static kSecKeyAlgorithmECDSASignatureDigestX962SHA256: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

pub fn detect_macos_install_mode(exe_path: &Path) -> InstallMode {
    if is_dev_target_path(exe_path) {
        return InstallMode::DevBuild;
    }
    let s = exe_path.to_string_lossy();
    if s.contains(".app/Contents/MacOS/") {
        InstallMode::MacOsBundle
    } else {
        InstallMode::Unsupported
    }
}

pub struct NsUrlSessionTransport {
    allow_insecure_loopback: bool,
}

impl NsUrlSessionTransport {
    pub fn new(allow_insecure_loopback: bool) -> Self {
        Self {
            allow_insecure_loopback,
        }
    }
}

impl HttpTransport for NsUrlSessionTransport {
    fn get_bytes(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpFetchResult, UpdateError> {
        if cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        if !is_allowed_update_url(url, self.allow_insecure_loopback) {
            return Err(UpdateError::Network(format!("blocked update URL: {url}")));
        }

        let ns_url_str = NSString::from_str(url);
        let Some(ns_url) = NSURL::URLWithString(&ns_url_str) else {
            return Err(UpdateError::Network("invalid URL".into()));
        };
        let req = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
            &ns_url,
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
            timeout.as_secs_f64(),
        );
        req.setValue_forHTTPHeaderField(
            Some(&NSString::from_str(UPDATE_USER_AGENT)),
            ns_string!("User-Agent"),
        );
        if let Some(etag) = if_none_match.filter(|tag| {
            !tag.is_empty() && tag.len() <= 256 && tag.bytes().all(|b| (0x20..=0x7E).contains(&b))
        }) {
            req.setValue_forHTTPHeaderField(
                Some(&NSString::from_str(etag)),
                ns_string!("If-None-Match"),
            );
        }

        // Ephemeral configuration guarantees zero cookies, zero disk cache, zero credential storage.
        let cfg = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        cfg.setHTTPCookieAcceptPolicy(NSHTTPCookieAcceptPolicy::Never);
        let session = NSURLSession::sessionWithConfiguration(&cfg);

        let done = Arc::new((
            Mutex::new(None::<Result<HttpFetchResult, UpdateError>>),
            Condvar::new(),
        ));
        let done_cb = done.clone();
        let allow_loopback = self.allow_insecure_loopback;

        let block = RcBlock::new(
            move |data: *mut NSData, response: *mut NSURLResponse, err: *mut NSError| {
                let res = unsafe {
                    if !err.is_null() {
                        let e = &*err;
                        if e.code() == -999 {
                            Err(UpdateError::Cancelled)
                        } else if e.code() == -1001 {
                            Err(UpdateError::Timeout)
                        } else {
                            Err(UpdateError::Network(e.localizedDescription().to_string()))
                        }
                    } else if response.is_null() {
                        Err(UpdateError::Network("empty NSURLResponse".into()))
                    } else {
                        let resp_obj: &AnyObject = &*response.cast::<AnyObject>();
                        let final_url_opt: Option<Retained<NSURL>> = msg_send![resp_obj, URL];
                        if let Some(furl) = final_url_opt {
                            let s = furl
                                .absoluteString()
                                .map(|v| v.to_string())
                                .unwrap_or_default();
                            if !is_allowed_update_url(&s, allow_loopback) {
                                Err(UpdateError::Network(format!("blocked redirect URL: {s}")))
                            } else {
                                parse_http_completion(resp_obj, data, max_bytes)
                            }
                        } else {
                            parse_http_completion(resp_obj, data, max_bytes)
                        }
                    }
                };
                let (lock, cv) = &*done_cb;
                if let Ok(mut guard) = lock.lock() {
                    *guard = Some(res);
                }
                cv.notify_one();
            },
        );

        let task: Retained<NSURLSessionDataTask> =
            unsafe { session.dataTaskWithRequest_completionHandler(&req, &block) };
        task.resume();

        let (lock, cv) = &*done;
        let deadline = std::time::Instant::now() + timeout + Duration::from_secs(2);
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                task.cancel();
                break Err(UpdateError::Cancelled);
            }
            let guard = lock.lock().unwrap();
            if let Some(res) = guard.clone() {
                break res;
            }
            let rem = deadline.saturating_duration_since(std::time::Instant::now());
            if rem.is_zero() {
                task.cancel();
                break Err(UpdateError::Timeout);
            }
            let _ = cv.wait_timeout(guard, rem.min(Duration::from_millis(100)));
        };
        session.finishTasksAndInvalidate();
        result
    }

    fn download_stream(
        &self,
        _url: &str,
        _timeout: Duration,
        _max_bytes: u64,
        _cancel: &AtomicBool,
        _on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError> {
        Err(UpdateError::InstallModeMismatch(InstallMode::MacOsBundle))
    }
}

unsafe fn parse_http_completion(
    resp_obj: &AnyObject,
    data: *mut NSData,
    max_bytes: usize,
) -> Result<HttpFetchResult, UpdateError> {
    let is_http: bool = msg_send![resp_obj, isKindOfClass: objc2::class!(NSHTTPURLResponse)];
    if !is_http {
        return Err(UpdateError::Network("non-HTTP response received".into()));
    }
    let http: &NSHTTPURLResponse =
        unsafe { &*(resp_obj as *const AnyObject).cast::<NSHTTPURLResponse>() };
    let status = http.statusCode() as u16;
    let etag = http
        .valueForHTTPHeaderField(ns_string!("ETag"))
        .map(|s| s.to_string());
    if status == 304 {
        return Ok(HttpFetchResult::NotModified { etag });
    }
    let retry_after_secs = http
        .valueForHTTPHeaderField(ns_string!("Retry-After"))
        .and_then(|s| s.to_string().parse::<u64>().ok());
    let remaining_zero = http
        .valueForHTTPHeaderField(ns_string!("X-RateLimit-Remaining"))
        .is_some_and(|s| s.to_string().trim() == "0");
    if status == 429 || (status == 403 && (retry_after_secs.is_some() || remaining_zero)) {
        return Ok(HttpFetchResult::RateLimited {
            retry_after_secs,
            status,
        });
    }
    if !(200..300).contains(&status) {
        return Ok(HttpFetchResult::HttpError { status });
    }
    let body = if data.is_null() {
        Vec::new()
    } else {
        let d = unsafe { &*data };
        if d.len() > max_bytes {
            return Err(UpdateError::Oversized);
        }
        d.to_vec()
    };
    Ok(HttpFetchResult::Ok { body, etag })
}

pub struct MacCryptoProvider;

impl CryptoProvider for MacCryptoProvider {
    fn sha256(&self, data: &[u8]) -> Result<[u8; 32], String> {
        let len = u32::try_from(data.len()).map_err(|_| "data exceeds u32 length".to_owned())?;
        let mut digest = [0u8; 32];
        unsafe {
            CC_SHA256(data.as_ptr().cast(), len, digest.as_mut_ptr());
        }
        Ok(digest)
    }

    fn verify_ecdsa_p256_p1363(
        &self,
        pubkey_xy: &[u8; 64],
        message: &[u8],
        sig_rs: &[u8; 64],
    ) -> Result<bool, String> {
        let digest = self.sha256(message)?;
        let der_sig = p1363_to_der_ecdsa_sig(sig_rs)?;

        // X9.63 uncompressed point format: 0x04 || X || Y
        let mut x963 = [0u8; 65];
        x963[0] = 0x04;
        x963[1..].copy_from_slice(pubkey_xy);

        let key_data = NSData::with_bytes(&x963);
        let msg_data = NSData::with_bytes(&digest);
        let sig_data = NSData::with_bytes(&der_sig);

        unsafe {
            let keys = [kSecAttrKeyType, kSecAttrKeyClass];
            let vals = [kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeyClassPublic];
            let attrs = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                2,
                (&kCFTypeDictionaryKeyCallBacks as *const u8).cast(),
                (&kCFTypeDictionaryValueCallBacks as *const u8).cast(),
            );
            if attrs.is_null() {
                return Err("CFDictionaryCreate failed".into());
            }
            let mut err: *mut c_void = std::ptr::null_mut();
            let key = SecKeyCreateWithData((&*key_data as *const NSData).cast(), attrs, &mut err);
            CFRelease(attrs);
            if key.is_null() {
                if !err.is_null() {
                    CFRelease(err);
                }
                return Err("SecKeyCreateWithData failed".into());
            }
            let ok = SecKeyVerifySignature(
                key,
                kSecKeyAlgorithmECDSASignatureDigestX962SHA256,
                (&*msg_data as *const NSData).cast(),
                (&*sig_data as *const NSData).cast(),
                &mut err,
            );
            if !err.is_null() {
                CFRelease(err);
            }
            CFRelease(key);
            Ok(ok)
        }
    }
}

pub struct MacCodeSignVerifier;

impl CodeSignatureVerifier for MacCodeSignVerifier {
    fn verify_installer(
        &self,
        path: &Path,
        authenticode_required: bool,
        _expected_thumbprint: Option<&str>,
        expected_team_id: Option<&str>,
    ) -> Result<CodeSignOutcome, UpdateError> {
        let Some(team_id) = expected_team_id else {
            return if authenticode_required {
                Err(UpdateError::CodeSignature(
                    "macOS Team ID missing for required signature verification".into(),
                ))
            } else {
                Ok(CodeSignOutcome::Unsigned)
            };
        };
        if team_id.len() != 10
            || !team_id
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(UpdateError::CodeSignature(
                "invalid macOS Team ID format".into(),
            ));
        }
        let path_str = path.to_string_lossy();
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path_str));
        let req_str = NSString::from_str(&format!(
            "anchor apple generic and identifier \"com.scratchpad.app\" and certificate leaf[subject.OU] = \"{team_id}\""
        ));
        unsafe {
            let mut static_code: *mut c_void = std::ptr::null_mut();
            let st1 =
                SecStaticCodeCreateWithPath((&*url as *const NSURL).cast(), 0, &mut static_code);
            if st1 != 0 || static_code.is_null() {
                return Err(UpdateError::CodeSignature(format!(
                    "SecStaticCodeCreateWithPath failed: {st1}"
                )));
            }
            let mut req: *mut c_void = std::ptr::null_mut();
            let st2 =
                SecRequirementCreateWithString((&*req_str as *const NSString).cast(), 0, &mut req);
            if st2 != 0 || req.is_null() {
                CFRelease(static_code);
                return Err(UpdateError::CodeSignature(format!(
                    "SecRequirementCreateWithString failed: {st2}"
                )));
            }
            let mut errs: *mut c_void = std::ptr::null_mut();
            let st3 = SecStaticCodeCheckValidityWithErrors(static_code, 0, req, &mut errs);
            if !errs.is_null() {
                CFRelease(errs);
            }
            CFRelease(req);
            CFRelease(static_code);
            if st3 == 0 {
                Ok(CodeSignOutcome::Verified)
            } else {
                Err(UpdateError::CodeSignature(format!(
                    "SecStaticCodeCheckValidityWithErrors failed: {st3}"
                )))
            }
        }
    }
}

pub struct PosixLockedFile {
    path: PathBuf,
    file: File,
}

impl LockedStagedFile for PosixLockedFile {
    fn path(&self) -> &Path {
        &self.path
    }

    fn len(&self) -> Result<u64, UpdateError> {
        self.file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| UpdateError::Io(e.to_string()))
    }

    fn read_and_hash(&mut self, crypto: &dyn CryptoProvider) -> Result<[u8; 32], UpdateError> {
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        let mut data = Vec::new();
        self.file
            .read_to_end(&mut data)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        crypto.sha256(&data).map_err(UpdateError::CodeSignature)
    }
}

pub struct PosixStagingGuard;

impl StagingGuard for PosixStagingGuard {
    fn ensure_safe_dir(&self, dir: &Path) -> Result<(), UpdateError> {
        for ancestor in dir.ancestors() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            if self.is_reparse_point(ancestor)? {
                return Err(UpdateError::ReparsePointRejected {
                    path: ancestor.to_path_buf(),
                });
            }
        }
        std::fs::create_dir_all(dir).map_err(|e| UpdateError::Io(e.to_string()))?;
        if self.is_reparse_point(dir)? {
            return Err(UpdateError::ReparsePointRejected {
                path: dir.to_path_buf(),
            });
        }
        Ok(())
    }

    fn is_reparse_point(&self, path: &Path) -> Result<bool, UpdateError> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => Ok(meta.file_type().is_symlink()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(UpdateError::Io(e.to_string())),
        }
    }

    fn create_staging_writer(&self, path: &Path) -> Result<Box<dyn Write + Send>, UpdateError> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        Ok(Box::new(file))
    }

    fn open_locked_for_verify(
        &self,
        path: &Path,
    ) -> Result<Box<dyn LockedStagedFile>, UpdateError> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        let meta = file
            .metadata()
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        if !meta.file_type().is_file() {
            return Err(UpdateError::ReparsePointRejected {
                path: path.to_path_buf(),
            });
        }
        Ok(Box::new(PosixLockedFile {
            path: path.to_path_buf(),
            file,
        }))
    }

    fn remove_file_best_effort(&self, path: &Path) {
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_file()
        {
            let _ = std::fs::remove_file(path);
        }
    }

    fn spawn_verified_installer(&self, _locked: &dyn LockedStagedFile) -> Result<(), UpdateError> {
        Err(UpdateError::InstallModeMismatch(InstallMode::MacOsBundle))
    }
}
