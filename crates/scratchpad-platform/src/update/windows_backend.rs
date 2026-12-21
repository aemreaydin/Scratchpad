#![cfg(windows)]

use super::manifest::{CryptoProvider, extract_url_host, is_allowed_update_url};
use super::{
    CodeSignOutcome, CodeSignatureVerifier, HttpFetchResult, HttpTransport, InstallMode,
    LockedStagedFile, MAX_REDIRECTS, StagingGuard, UPDATE_USER_AGENT, UpdateError,
    is_dev_target_path,
};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_ETAG, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_ECCKEY_BLOB, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM,
    BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS, BCRYPT_HASH_HANDLE, BCRYPT_KEY_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey, BCryptFinishHash, BCryptHashData,
    BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
    CERT_SHA1_HASH_PROP_ID, CERT_SHA256_HASH_PROP_ID, CertGetCertificateContextProperty,
};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_LIFETIME_SIGNING_FLAG, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{PCWSTR, PWSTR, w};

const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100u32 as i32;

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn path_to_wide_z(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_http_url(url: &str) -> Result<ParsedUrl, UpdateError> {
    let trimmed = url.trim();
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(UpdateError::Network("unsupported URL scheme".into()));
    };
    let host_raw =
        extract_url_host(trimmed).ok_or_else(|| UpdateError::Network("invalid URL host".into()))?;
    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let port = if authority.starts_with('[') {
        authority
            .split_once("]:")
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(if https { 443 } else { 80 })
    } else {
        authority
            .split_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(if https { 443 } else { 80 })
    };
    let host = host_raw.trim_matches(['[', ']']).to_owned();
    let path = if path_and_query.starts_with('?') {
        format!("/{path_and_query}")
    } else {
        path_and_query.to_owned()
    };
    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query: path,
    })
}

fn query_status_code(req: *mut c_void) -> Result<u16, UpdateError> {
    let mut code: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut idx = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut code as *mut u32).cast()),
            &mut len,
            &mut idx,
        )
        .map_err(|e| UpdateError::Network(format!("query status failed: {e}")))?;
    }
    Ok(code as u16)
}

fn query_header_string(req: *mut c_void, header_id: u32) -> Option<String> {
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    let mut idx = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            req,
            header_id,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            &mut idx,
        )
        .ok()?;
    }
    let u16_len = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..u16_len]);
    let trimmed = s.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn query_custom_header(req: *mut c_void, name: &str) -> Option<String> {
    let name_w = to_wide_z(name);
    let mut buf = vec![0u16; 256];
    let mut len = (buf.len() * 2) as u32;
    let mut idx = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CUSTOM,
            PCWSTR(name_w.as_ptr()),
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            &mut idx,
        )
        .ok()?;
    }
    let u16_len = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..u16_len]);
    let trimmed = s.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn is_rate_limited_status(req: *mut c_void, status: u16) -> (bool, Option<u64>) {
    if status != 403 && status != 429 {
        return (false, None);
    }
    let retry_after =
        query_header_string(req, WINHTTP_QUERY_RETRY_AFTER).and_then(|s| s.parse::<u64>().ok());
    if status == 429 || retry_after.is_some() {
        return (true, retry_after);
    }
    let remaining_zero =
        query_custom_header(req, "X-RateLimit-Remaining").is_some_and(|v| v.trim() == "0");
    (remaining_zero, retry_after)
}

fn resolve_redirect(base_url: &str, location: &str) -> Result<String, UpdateError> {
    let loc = location.split('#').next().unwrap_or(location).trim();
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Ok(loc.to_owned());
    }
    let parsed = parse_http_url(base_url)?;
    let scheme = if parsed.https { "https" } else { "http" };
    if loc.starts_with("//") {
        return Ok(format!("{scheme}:{loc}"));
    }
    let default_port = if parsed.https { 443 } else { 80 };
    let host_disp = if parsed.host.contains(':') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host
    };
    let origin = if parsed.port == default_port {
        format!("{scheme}://{host_disp}")
    } else {
        format!("{scheme}://{host_disp}:{}", parsed.port)
    };
    if loc.starts_with('/') {
        Ok(format!("{origin}{loc}"))
    } else {
        Ok(format!("{origin}/{loc}"))
    }
}

pub struct WinHttpTransport {
    allow_insecure_loopback: bool,
}

impl WinHttpTransport {
    pub fn new(allow_insecure_loopback: bool) -> Self {
        Self {
            allow_insecure_loopback,
        }
    }

    fn open_request(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<(WinHttpHandle, WinHttpHandle, WinHttpHandle, u16), UpdateError> {
        let mut current_url = url.to_owned();
        let timeout_ms = timeout.as_millis().clamp(500, i32::MAX as u128) as i32;
        let agent = to_wide_z(UPDATE_USER_AGENT);

        let hsession = WinHttpHandle(unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        });
        if hsession.0.is_null() {
            return Err(UpdateError::Network("WinHttpOpen failed".into()));
        }
        unsafe {
            WinHttpSetTimeouts(hsession.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
                .map_err(|e| UpdateError::Network(format!("WinHttpSetTimeouts failed: {e}")))?;
            let protos = (WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2
                | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3)
                .to_ne_bytes();
            WinHttpSetOption(
                Some(hsession.0),
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                Some(&protos),
            )
            .map_err(|e| UpdateError::Network(format!("TLS policy setup failed: {e}")))?;
        }

        for hop in 0..=MAX_REDIRECTS {
            if cancel.load(Ordering::Acquire) {
                return Err(UpdateError::Cancelled);
            }
            if !is_allowed_update_url(&current_url, self.allow_insecure_loopback) {
                return Err(UpdateError::Network(format!(
                    "blocked redirect or request URL: {current_url}"
                )));
            }
            let parsed = parse_http_url(&current_url)?;
            let host_w = to_wide_z(&parsed.host);
            let path_w = to_wide_z(&parsed.path_and_query);
            let hconn = WinHttpHandle(unsafe {
                WinHttpConnect(hsession.0, PCWSTR(host_w.as_ptr()), parsed.port, 0)
            });
            if hconn.0.is_null() {
                return Err(UpdateError::Network("WinHttpConnect failed".into()));
            }
            let flags = if parsed.https {
                WINHTTP_FLAG_SECURE
            } else {
                Default::default()
            };
            let hreq = WinHttpHandle(unsafe {
                WinHttpOpenRequest(
                    hconn.0,
                    w!("GET"),
                    PCWSTR(path_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    flags,
                )
            });
            if hreq.0.is_null() {
                return Err(UpdateError::Network("WinHttpOpenRequest failed".into()));
            }
            unsafe {
                WinHttpSetTimeouts(hreq.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
                    .map_err(|e| UpdateError::Network(format!("WinHttpSetTimeouts(req): {e}")))?;
            }
            // Disable cookies (zero telemetry/tracking) and handle redirects manually for allowlist validation.
            let disable = (WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS).to_ne_bytes();
            unsafe {
                WinHttpSetOption(Some(hreq.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disable))
                    .map_err(|e| UpdateError::Network(format!("WinHttpSetOption failed: {e}")))?;
            }

            // Send If-None-Match only on the initial origin hop (never forward to CDN redirects).
            let headers_w = if hop == 0 {
                if_none_match
                    .filter(|tag| {
                        !tag.is_empty()
                            && tag.len() <= 256
                            && tag.bytes().all(|b| (0x20..=0x7E).contains(&b))
                    })
                    .map(|tag| to_wide_z(&format!("If-None-Match: {tag}\r\n")))
            } else {
                None
            };
            let headers_slice = headers_w.as_deref().map(|v| &v[..v.len() - 1]);
            let send_res = unsafe { WinHttpSendRequest(hreq.0, headers_slice, None, 0, 0, 0) };
            if let Err(err) = send_res {
                return Err(classify_winhttp_error("WinHttpSendRequest", err));
            }
            if cancel.load(Ordering::Acquire) {
                return Err(UpdateError::Cancelled);
            }
            let recv_res = unsafe { WinHttpReceiveResponse(hreq.0, std::ptr::null_mut()) };
            if let Err(err) = recv_res {
                return Err(classify_winhttp_error("WinHttpReceiveResponse", err));
            }
            let status = query_status_code(hreq.0)?;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if hop == MAX_REDIRECTS {
                    return Err(UpdateError::Network("too many redirects".into()));
                }
                let loc = query_header_string(hreq.0, WINHTTP_QUERY_LOCATION)
                    .ok_or_else(|| UpdateError::Network("redirect missing Location".into()))?;
                current_url = resolve_redirect(&current_url, &loc)?;
                continue;
            }
            return Ok((hsession, hconn, hreq, status));
        }
        Err(UpdateError::Network("too many redirects".into()))
    }

    fn get_bytes_blocking(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpFetchResult, UpdateError> {
        let (_hs, _hc, hreq, status) = self.open_request(url, if_none_match, timeout, cancel)?;
        let etag = query_header_string(hreq.0, WINHTTP_QUERY_ETAG);
        if status == 304 {
            return Ok(HttpFetchResult::NotModified { etag });
        }
        let (rate_limited, retry_after_secs) = is_rate_limited_status(hreq.0, status);
        if rate_limited {
            return Ok(HttpFetchResult::RateLimited {
                retry_after_secs,
                status,
            });
        }
        if !(200..300).contains(&status) {
            return Ok(HttpFetchResult::HttpError { status });
        }

        let mut body = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(UpdateError::Cancelled);
            }
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(hreq.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                    .map_err(|e| classify_winhttp_error("WinHttpReadData", e))?;
            }
            if read == 0 {
                break;
            }
            if body.len().saturating_add(read as usize) > max_bytes {
                return Err(UpdateError::Oversized);
            }
            body.extend_from_slice(&buf[..read as usize]);
        }
        Ok(HttpFetchResult::Ok { body, etag })
    }
}

fn classify_winhttp_error(op: &str, err: windows::core::Error) -> UpdateError {
    let code = err.code().0 as u32 & 0xFFFF;
    if code == 12002 {
        // ERROR_WINHTTP_TIMEOUT
        UpdateError::Timeout
    } else {
        UpdateError::Network(format!("{op}: {err}"))
    }
}

impl HttpTransport for WinHttpTransport {
    fn get_bytes(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpFetchResult, UpdateError> {
        // Bound synchronous WinHTTP receive/cancel latency since Windows ignores sub-second receive timeouts.
        let allow_loopback = self.allow_insecure_loopback;
        let url_owned = url.to_owned();
        let etag_owned = if_none_match.map(str::to_owned);
        let (tx, rx) = std::sync::mpsc::channel();
        let worker_cancel = std::sync::Arc::new(AtomicBool::new(false));
        let wc = worker_cancel.clone();
        std::thread::spawn(move || {
            let inner = WinHttpTransport::new(allow_loopback);
            let res = inner.get_bytes_blocking(
                &url_owned,
                etag_owned.as_deref(),
                timeout,
                max_bytes,
                &wc,
            );
            let _ = tx.send(res);
        });
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Acquire) {
                worker_cancel.store(true, Ordering::Release);
                return Err(UpdateError::Cancelled);
            }
            let rem = deadline.saturating_duration_since(std::time::Instant::now());
            if rem.is_zero() {
                worker_cancel.store(true, Ordering::Release);
                return Err(UpdateError::Timeout);
            }
            match rx.recv_timeout(rem.min(Duration::from_millis(25))) {
                Ok(res) => return res,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(UpdateError::Network("HTTP worker disconnected".into()));
                }
            }
        }
    }

    fn download_stream(
        &self,
        url: &str,
        timeout: Duration,
        max_bytes: u64,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError> {
        let (_hs, _hc, hreq, status) = self.open_request(url, None, timeout, cancel)?;
        let (rate_limited, retry_after_secs) = is_rate_limited_status(hreq.0, status);
        if rate_limited {
            return Err(UpdateError::RateLimited {
                status,
                retry_after_secs,
            });
        }
        if !(200..300).contains(&status) {
            return Err(UpdateError::HttpStatus(status));
        }
        let mut total = 0u64;
        let mut buf = [0u8; 32 * 1024];
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(UpdateError::Cancelled);
            }
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(hreq.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                    .map_err(|e| classify_winhttp_error("WinHttpReadData", e))?;
            }
            if read == 0 {
                break;
            }
            total = total
                .checked_add(read as u64)
                .ok_or(UpdateError::Oversized)?;
            if total > max_bytes {
                return Err(UpdateError::Oversized);
            }
            on_chunk(&buf[..read as usize])?;
        }
        Ok(())
    }
}

pub struct WinCryptoProvider;

impl CryptoProvider for WinCryptoProvider {
    fn sha256(&self, data: &[u8]) -> Result<[u8; 32], String> {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let st = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        if st.is_err() {
            return Err(format!("BCryptOpenAlgorithmProvider(SHA256): {st:?}"));
        }
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let res = (|| -> Result<[u8; 32], String> {
            let st = unsafe { BCryptCreateHash(alg, &mut hash, None, None, 0) };
            if st.is_err() {
                return Err(format!("BCryptCreateHash: {st:?}"));
            }
            let st = unsafe { BCryptHashData(hash, data, 0) };
            if st.is_err() {
                return Err(format!("BCryptHashData: {st:?}"));
            }
            let mut digest = [0u8; 32];
            let st = unsafe { BCryptFinishHash(hash, &mut digest, 0) };
            if st.is_err() {
                return Err(format!("BCryptFinishHash: {st:?}"));
            }
            Ok(digest)
        })();
        unsafe {
            if !hash.0.is_null() {
                let _ = BCryptDestroyHash(hash);
            }
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
        }
        res
    }

    fn verify_ecdsa_p256_p1363(
        &self,
        pubkey_xy: &[u8; 64],
        message: &[u8],
        sig_rs: &[u8; 64],
    ) -> Result<bool, String> {
        let digest = self.sha256(message)?;
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let st = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_ECDSA_P256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        if st.is_err() {
            return Err(format!("BCryptOpenAlgorithmProvider(ECDSA_P256): {st:?}"));
        }
        let mut key = BCRYPT_KEY_HANDLE::default();
        let res = (|| -> Result<bool, String> {
            let mut blob = Vec::with_capacity(std::mem::size_of::<BCRYPT_ECCKEY_BLOB>() + 64);
            let hdr = BCRYPT_ECCKEY_BLOB {
                dwMagic: BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
                cbKey: 32,
            };
            let hdr_bytes = unsafe {
                std::slice::from_raw_parts(
                    (&hdr as *const BCRYPT_ECCKEY_BLOB).cast::<u8>(),
                    std::mem::size_of::<BCRYPT_ECCKEY_BLOB>(),
                )
            };
            blob.extend_from_slice(hdr_bytes);
            blob.extend_from_slice(pubkey_xy);
            let st = unsafe {
                BCryptImportKeyPair(alg, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0)
            };
            if st.is_err() {
                return Err(format!("BCryptImportKeyPair: {st:?}"));
            }
            let st = unsafe { BCryptVerifySignature(key, None, &digest, sig_rs, BCRYPT_FLAGS(0)) };
            Ok(st.is_ok())
        })();
        unsafe {
            if !key.0.is_null() {
                let _ = BCryptDestroyKey(key);
            }
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
        }
        res
    }
}

pub struct WinAuthenticodeVerifier;

impl CodeSignatureVerifier for WinAuthenticodeVerifier {
    fn verify_installer(
        &self,
        path: &Path,
        authenticode_required: bool,
        expected_thumbprint: Option<&str>,
        _expected_team_id: Option<&str>,
    ) -> Result<CodeSignOutcome, UpdateError> {
        let wide = path_to_wide_z(path);
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            ..Default::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_LIFETIME_SIGNING_FLAG,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = unsafe {
            WinVerifyTrust(
                HWND::default(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast(),
            )
        };
        let thumbprint_res = if status == 0 {
            if let Some(expected) = expected_thumbprint {
                verify_signer_thumbprint(data.hWVTStateData, expected)
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = unsafe {
            WinVerifyTrust(
                HWND::default(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast(),
            )
        };

        if status == 0 {
            thumbprint_res?;
            return Ok(CodeSignOutcome::Verified);
        }
        if status == TRUST_E_NOSIGNATURE && !authenticode_required {
            return Ok(CodeSignOutcome::Unsigned);
        }
        Err(UpdateError::CodeSignature(format!(
            "WinVerifyTrust failed with HRESULT 0x{:08X}",
            status as u32
        )))
    }
}

fn verify_signer_thumbprint(
    state_data: windows::Win32::Foundation::HANDLE,
    expected_hex: &str,
) -> Result<(), UpdateError> {
    let expected = super::crypto::decode_hex(expected_hex)
        .map_err(|_| UpdateError::CodeSignature("invalid expected thumbprint hex".into()))?;
    let prop_id = match expected.len() {
        32 => CERT_SHA256_HASH_PROP_ID,
        20 => CERT_SHA1_HASH_PROP_ID,
        _ => {
            return Err(UpdateError::CodeSignature(
                "expected thumbprint must be SHA-256 (64 hex) or SHA-1 (40 hex)".into(),
            ));
        }
    };
    unsafe {
        let prov = WTHelperProvDataFromStateData(state_data);
        if prov.is_null() {
            return Err(UpdateError::CodeSignature("missing provider data".into()));
        }
        let signer = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
        if signer.is_null() {
            return Err(UpdateError::CodeSignature("missing signer chain".into()));
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return Err(UpdateError::CodeSignature("missing leaf cert".into()));
        }
        let mut actual = vec![0u8; expected.len()];
        let mut len = actual.len() as u32;
        CertGetCertificateContextProperty(
            (*cert).pCert,
            prop_id,
            Some(actual.as_mut_ptr().cast()),
            &mut len,
        )
        .map_err(|e| UpdateError::CodeSignature(format!("read cert thumbprint: {e}")))?;
        if len as usize != expected.len() || !super::crypto::ct_eq(&actual, &expected) {
            return Err(UpdateError::CodeSignature(
                "signer certificate thumbprint mismatch".into(),
            ));
        }
    }
    Ok(())
}

pub struct WinLockedFile {
    path: PathBuf,
    file: File,
}

impl LockedStagedFile for WinLockedFile {
    fn path(&self) -> &Path {
        &self.path
    }

    fn len(&self) -> Result<u64, UpdateError> {
        self.file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| UpdateError::Io(e.to_string()))
    }

    fn read_and_hash(&mut self, _crypto: &dyn CryptoProvider) -> Result<[u8; 32], UpdateError> {
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let st = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        if st.is_err() {
            return Err(UpdateError::CodeSignature(format!(
                "BCryptOpenAlgorithmProvider(SHA256): {st:?}"
            )));
        }
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let res = (|| -> Result<[u8; 32], UpdateError> {
            let st = unsafe { BCryptCreateHash(alg, &mut hash, None, None, 0) };
            if st.is_err() {
                return Err(UpdateError::CodeSignature(format!(
                    "BCryptCreateHash: {st:?}"
                )));
            }
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = self
                    .file
                    .read(&mut buf)
                    .map_err(|e| UpdateError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                let st = unsafe { BCryptHashData(hash, &buf[..n], 0) };
                if st.is_err() {
                    return Err(UpdateError::CodeSignature(format!(
                        "BCryptHashData: {st:?}"
                    )));
                }
            }
            let mut digest = [0u8; 32];
            let st = unsafe { BCryptFinishHash(hash, &mut digest, 0) };
            if st.is_err() {
                return Err(UpdateError::CodeSignature(format!(
                    "BCryptFinishHash: {st:?}"
                )));
            }
            Ok(digest)
        })();
        unsafe {
            if !hash.0.is_null() {
                let _ = BCryptDestroyHash(hash);
            }
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
        }
        res
    }
}

pub struct WinStagingGuard;

impl StagingGuard for WinStagingGuard {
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
        let wide = path_to_wide_z(path);
        let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
                || err.kind() == std::io::ErrorKind::NotFound
            {
                return Ok(false);
            }
            return Err(UpdateError::Io(err.to_string()));
        }
        Ok((attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0)
    }

    fn create_staging_writer(&self, path: &Path) -> Result<Box<dyn Write + Send>, UpdateError> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0) // Exclusive write handle prevents concurrent tampering while streaming.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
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
            .share_mode(FILE_SHARE_READ.0) // No write/delete sharing across verify -> spawn.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        if self.is_reparse_point(path)? {
            return Err(UpdateError::ReparsePointRejected {
                path: path.to_path_buf(),
            });
        }
        let _ = file.as_raw_handle();
        Ok(Box::new(WinLockedFile {
            path: path.to_path_buf(),
            file,
        }))
    }

    fn remove_file_best_effort(&self, path: &Path) {
        if matches!(self.is_reparse_point(path), Ok(false))
            && let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_file()
        {
            let _ = std::fs::remove_file(path);
        }
    }

    fn spawn_verified_installer(&self, locked: &dyn LockedStagedFile) -> Result<(), UpdateError> {
        let mut sys_buf = [0u16; 260];
        let sys_len = unsafe { GetSystemDirectoryW(Some(&mut sys_buf)) } as usize;
        let safe_cwd = if sys_len > 0 && sys_len < sys_buf.len() {
            PathBuf::from(String::from_utf16_lossy(&sys_buf[..sys_len]))
        } else {
            return Err(UpdateError::Io("GetSystemDirectoryW failed".into()));
        };
        Command::new(locked.path())
            .args(["/S", "/RELAUNCH=1"])
            .current_dir(&safe_cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| UpdateError::Io(format!("failed to launch verified installer: {e}")))?;
        Ok(())
    }
}

fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    let sub_w = to_wide_z(subkey);
    let val_w = to_wide_z(value_name);
    let mut hkey = HKEY::default();
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_res.is_err() {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let mut byte_len = (buf.len() * 2) as u32;
    let mut reg_type = REG_SZ;
    let qres = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if qres.is_err() {
        return None;
    }
    let len = (byte_len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    let trimmed = s.trim_matches(|c: char| c == '\0' || c == '"' || c.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn normalize_win_path(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .to_ascii_lowercase()
}

pub fn detect_windows_install_mode(exe_path: &Path) -> InstallMode {
    if is_dev_target_path(exe_path) {
        return InstallMode::DevBuild;
    }
    let exe_norm = normalize_win_path(exe_path);
    let Some(exe_dir) = exe_path.parent() else {
        return InstallMode::WindowsPortable;
    };
    let has_uninstaller = exe_dir.join("uninstall.exe").is_file();
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let default_exe = PathBuf::from(local_app_data)
            .join("Programs")
            .join("Scratchpad")
            .join("scratchpad.exe");
        if exe_norm == normalize_win_path(&default_exe) && has_uninstaller {
            return InstallMode::WindowsNsis;
        }
    }
    if let Some(loc) = read_hkcu_string(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Scratchpad",
        "InstallLocation",
    ) {
        let reg_exe = PathBuf::from(loc).join("scratchpad.exe");
        if exe_norm == normalize_win_path(&reg_exe) && has_uninstaller {
            return InstallMode::WindowsNsis;
        }
    }
    InstallMode::WindowsPortable
}

// Keep PWSTR imported cleanly without unused warning if helper expands later.
#[allow(dead_code)]
fn _use_pwstr(_: PWSTR) {}
