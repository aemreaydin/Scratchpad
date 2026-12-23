#![cfg(any(windows, target_os = "macos"))]

use proptest::prelude::*;
use scratchpad_platform::update::crypto::{decode_hex, encode_hex_lower};
use scratchpad_platform::update::{
    AssetKind, CheckParams, CodeSignOutcome, CodeSignatureVerifier, CryptoProvider,
    HttpFetchResult, HttpTransport, InstallMode, KeyStatus, LockedStagedFile, ManifestAsset,
    ManifestSignature, ManifestVerifyError, PostUpdateHandoff, ReconcileOutcome, ReleaseManifest,
    SemVer, StagingGuard, TrustedManifestKey, UpdateChannel, UpdateConfig, UpdateEngine,
    UpdateError, UpdateEvent, UpdateState, bounded_backoff_secs, cleanup_staging_dir,
    is_safe_staging_cleanup_name, reconcile_post_update, transition_state,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct MockResponse {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    delay: Duration,
    truncate_after: Option<usize>,
}

impl MockResponse {
    fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: Vec::new(),
            body,
            delay: Duration::ZERO,
            truncate_after: None,
        }
    }

    fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_owned(), v.to_owned()));
        self
    }

    fn status(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            headers: Vec::new(),
            body: Vec::new(),
            delay: Duration::ZERO,
            truncate_after: None,
        }
    }
}

struct MockReleaseServer {
    addr: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockReleaseServer {
    fn start(routes: HashMap<String, MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        listener.set_nonblocking(true).unwrap();
        let addr = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        handle_client(&mut stream, &routes);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockReleaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_client(stream: &mut TcpStream, routes: &HashMap<String, MockResponse>) {
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req_text = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_text.lines();
    let Some(first) = lines.next() else { return };
    let path = first.split_whitespace().nth(1).unwrap_or("/");
    let if_none_match = lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("if-none-match")
            .then(|| v.trim().to_owned())
    });

    let resp = match routes.get(path) {
        Some(r) => r,
        None => {
            let _ = write!(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return;
        }
    };
    if !resp.delay.is_zero() {
        std::thread::sleep(resp.delay);
    }
    if let Some(req_etag) = if_none_match
        && resp
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("etag") && v == &req_etag)
    {
        let _ = write!(
            stream,
            "HTTP/1.1 304 Not Modified\r\nETag: {req_etag}\r\nConnection: close\r\n\r\n"
        );
        return;
    }

    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        resp.reason,
        resp.body.len()
    );
    for (k, v) in &resp.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let send_slice = match resp.truncate_after {
        Some(cut) => &resp.body[..cut.min(resp.body.len())],
        None => &resp.body,
    };
    let _ = stream.write_all(send_slice);
    let _ = stream.flush();
}

/// Deterministic mock signer/verifier using real OS SHA-256 via `platform_crypto()` for hashing
/// while keeping test signatures deterministic across OSes.
struct MockCrypto {
    real: Box<dyn CryptoProvider>,
}

impl MockCrypto {
    fn new() -> Self {
        #[cfg(windows)]
        let real: Box<dyn CryptoProvider> =
            Box::new(scratchpad_platform::update::windows_backend::WinCryptoProvider);
        #[cfg(target_os = "macos")]
        let real: Box<dyn CryptoProvider> =
            Box::new(scratchpad_platform::update::macos_backend::MacCryptoProvider);
        Self { real }
    }

    fn sign(&self, pubkey_xy: &[u8; 64], msg: &[u8]) -> [u8; 64] {
        let mut combined = Vec::with_capacity(64 + msg.len());
        combined.extend_from_slice(pubkey_xy);
        combined.extend_from_slice(msg);
        let h1 = self.real.sha256(&combined).unwrap();
        let mut h2_in = h1.to_vec();
        h2_in.extend_from_slice(b"sig-part-2");
        let h2 = self.real.sha256(&h2_in).unwrap();
        let mut sig = [0u8; 64];
        sig[..32].copy_from_slice(&h1);
        sig[32..].copy_from_slice(&h2);
        sig
    }
}

impl CryptoProvider for MockCrypto {
    fn sha256(&self, data: &[u8]) -> Result<[u8; 32], String> {
        self.real.sha256(data)
    }

    fn verify_ecdsa_p256_p1363(
        &self,
        pubkey_xy: &[u8; 64],
        message: &[u8],
        sig_rs: &[u8; 64],
    ) -> Result<bool, String> {
        let expected = self.sign(pubkey_xy, message);
        Ok(expected == *sig_rs)
    }
}

struct MockCodeSign {
    fail_with: Option<String>,
    outcome: CodeSignOutcome,
}

impl CodeSignatureVerifier for MockCodeSign {
    fn verify_installer(
        &self,
        _path: &Path,
        authenticode_required: bool,
        _expected_thumbprint: Option<&str>,
        _expected_team_id: Option<&str>,
    ) -> Result<CodeSignOutcome, UpdateError> {
        if let Some(ref msg) = self.fail_with {
            return Err(UpdateError::CodeSignature(msg.clone()));
        }
        if authenticode_required && self.outcome == CodeSignOutcome::Unsigned {
            return Err(UpdateError::CodeSignature(
                "missing required signature".into(),
            ));
        }
        Ok(self.outcome)
    }
}

struct TestLockedFile {
    path: PathBuf,
    file: File,
}

impl LockedStagedFile for TestLockedFile {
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
        let mut buf = Vec::new();
        self.file
            .read_to_end(&mut buf)
            .map_err(|e| UpdateError::Io(e.to_string()))?;
        crypto.sha256(&buf).map_err(UpdateError::CodeSignature)
    }
}

struct MockStaging {
    force_reparse: bool,
    spawn_called: Arc<AtomicUsize>,
    fail_spawn: bool,
    tamper_before_spawn: Arc<Mutex<Option<Vec<u8>>>>,
}

impl MockStaging {
    fn normal() -> (Self, Arc<AtomicUsize>) {
        let called = Arc::new(AtomicUsize::new(0));
        (
            Self {
                force_reparse: false,
                spawn_called: called.clone(),
                fail_spawn: false,
                tamper_before_spawn: Arc::new(Mutex::new(None)),
            },
            called,
        )
    }
}

impl StagingGuard for MockStaging {
    fn ensure_safe_dir(&self, dir: &Path) -> Result<(), UpdateError> {
        fs::create_dir_all(dir).map_err(|e| UpdateError::Io(e.to_string()))?;
        if self.force_reparse {
            return Err(UpdateError::ReparsePointRejected {
                path: dir.to_path_buf(),
            });
        }
        Ok(())
    }
    fn is_reparse_point(&self, _path: &Path) -> Result<bool, UpdateError> {
        Ok(self.force_reparse)
    }
    fn create_staging_writer(&self, path: &Path) -> Result<Box<dyn Write + Send>, UpdateError> {
        let f = File::create(path).map_err(|e| UpdateError::Io(e.to_string()))?;
        Ok(Box::new(f))
    }
    fn open_locked_for_verify(
        &self,
        path: &Path,
    ) -> Result<Box<dyn LockedStagedFile>, UpdateError> {
        if let Some(tampered) = self.tamper_before_spawn.lock().unwrap().take() {
            let _ = fs::write(path, tampered);
        }
        let f = File::open(path).map_err(|e| UpdateError::Io(e.to_string()))?;
        Ok(Box::new(TestLockedFile {
            path: path.to_path_buf(),
            file: f,
        }))
    }
    fn remove_file_best_effort(&self, path: &Path) {
        let _ = fs::remove_file(path);
    }
    fn spawn_verified_installer(&self, _locked: &dyn LockedStagedFile) -> Result<(), UpdateError> {
        if self.fail_spawn {
            return Err(UpdateError::Io("simulated spawn failure".into()));
        }
        self.spawn_called.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

// macOS production transport refuses download_stream (check-only platform); adapt loopback tests via get_bytes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct BufferedStreamTransport<T>(T);

impl<T: HttpTransport> HttpTransport for BufferedStreamTransport<T> {
    fn get_bytes(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpFetchResult, UpdateError> {
        self.0
            .get_bytes(url, if_none_match, timeout, max_bytes, cancel)
    }

    fn download_stream(
        &self,
        url: &str,
        timeout: Duration,
        max_bytes: u64,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError> {
        let cap = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        match self.0.get_bytes(url, None, timeout, cap, cancel)? {
            HttpFetchResult::Ok { body, .. } => on_chunk(&body),
            HttpFetchResult::NotModified { .. } => {
                Err(UpdateError::Network("unexpected 304 for asset".into()))
            }
            HttpFetchResult::RateLimited {
                retry_after_secs,
                status,
            } => Err(UpdateError::RateLimited {
                retry_after_secs,
                status,
            }),
            HttpFetchResult::HttpError { status } => Err(UpdateError::HttpStatus(status)),
        }
    }
}

fn native_transport() -> Box<dyn HttpTransport> {
    #[cfg(windows)]
    {
        Box::new(scratchpad_platform::update::windows_backend::WinHttpTransport::new(true))
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(BufferedStreamTransport(
            scratchpad_platform::update::macos_backend::NsUrlSessionTransport::new(true),
        ))
    }
}

fn test_key(status: KeyStatus, not_after: Option<i64>) -> TrustedManifestKey {
    TrustedManifestKey {
        key_id: "test-key-1",
        pubkey_p256_xy: [0x42u8; 64],
        status,
        not_after_unix: not_after,
    }
}

fn encode_b64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_signed_bundle(
    server_url: &str,
    version: &str,
    seq: u64,
    channel: UpdateChannel,
    published_at: i64,
    expires_at: i64,
    yanked: bool,
    payload: &[u8],
    os: &str,
    arch: &str,
    kind: AssetKind,
) -> (Vec<u8>, Vec<u8>) {
    let crypto = MockCrypto::new();
    let sha = encode_hex_lower(&crypto.sha256(payload).unwrap());
    let manifest = ReleaseManifest {
        schema_version: 1,
        sequence: seq,
        version: version.to_owned(),
        channel,
        published_at_unix: published_at,
        expires_at_unix: expires_at,
        min_supported_version: None,
        yanked,
        release_notes: "Release notes".to_owned(),
        release_url: format!("{server_url}/releases/v{version}"),
        assets: vec![ManifestAsset {
            os: os.to_owned(),
            arch: arch.to_owned(),
            kind,
            filename: format!("Scratchpad-{version}-setup.exe"),
            url: format!("{server_url}/asset.exe"),
            size_bytes: payload.len() as u64,
            sha256_hex: sha,
            authenticode_required: false,
            authenticode_thumbprint: None,
            macos_team_id: None,
        }],
    };
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let key = test_key(KeyStatus::Active, None);
    let sig_raw = crypto.sign(&key.pubkey_p256_xy, &manifest_bytes);
    let sig_env = ManifestSignature {
        key_id: key.key_id.to_owned(),
        algorithm: scratchpad_platform::update::MANIFEST_ALGORITHM.to_owned(),
        signature_base64: encode_b64(&sig_raw),
    };
    let sig_bytes = serde_json::to_vec(&sig_env).unwrap();
    (manifest_bytes, sig_bytes)
}

fn make_engine(
    manifest_url: String,
    staging_dir: PathBuf,
    install_mode: InstallMode,
    keys: Vec<TrustedManifestKey>,
    staging: Box<dyn StagingGuard>,
    codesign: Box<dyn CodeSignatureVerifier>,
    timeout: Duration,
) -> UpdateEngine {
    let cfg = UpdateConfig {
        manifest_url,
        releases_page_url: "https://github.com/aemreaydin/Scratchpad/releases".to_owned(),
        current_version: SemVer::parse("0.3.0").unwrap(),
        install_mode,
        staging_dir,
        trusted_keys: keys,
        check_timeout: timeout,
        download_timeout: timeout,
        allow_insecure_loopback: true,
        target_os: "windows".to_owned(),
        target_arch: "x86_64".to_owned(),
    };
    UpdateEngine::new(
        cfg,
        native_transport(),
        Box::new(MockCrypto::new()),
        codesign,
        staging,
    )
}

#[test]
fn happy_path_etag_304_latency_and_verified_handoff() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = b"FAKE_SIGNED_NSIS_INSTALLER_BYTES_1234567890".to_vec();
    let listener_probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener_probe.local_addr().unwrap().port();
    drop(listener_probe);
    let _ = port;

    let mut placeholder_routes = HashMap::new();
    let server = MockReleaseServer::start(placeholder_routes.clone());
    let (manifest_bytes, sig_bytes) = build_signed_bundle(
        &server.addr,
        "0.4.0",
        10,
        UpdateChannel::Stable,
        1_700_000_000,
        1_702_592_000,
        false,
        &payload,
        "windows",
        "x86_64",
        AssetKind::NsisInstaller,
    );
    drop(server);

    // Restart on a fresh server using relative-agnostic mock URLs via same addr? Even simpler:
    // use a single MockReleaseServer with asset route and build manifest pointing to it via helper!
    placeholder_routes.insert(
        "/update-manifest.json".to_owned(),
        MockResponse::ok(manifest_bytes).with_header("ETag", "\"v0.4.0\""),
    );
    placeholder_routes.insert(
        "/update-manifest.json.sig".to_owned(),
        MockResponse::ok(sig_bytes),
    );
    placeholder_routes.insert("/asset.exe".to_owned(), MockResponse::ok(payload.clone()));
    let srv2 = MockReleaseServer::start(placeholder_routes);
    let (manifest_bytes2, sig_bytes2) = build_signed_bundle(
        &srv2.addr,
        "0.4.0",
        10,
        UpdateChannel::Stable,
        1_700_000_000,
        1_702_592_000,
        false,
        &payload,
        "windows",
        "x86_64",
        AssetKind::NsisInstaller,
    );
    // Start a clean server matching manifest URLs via a 2-phase fixed route setup using our helper:
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);
    let _ = (srv2, manifest_bytes2, sig_bytes2, addr);

    // Actually serve dynamic URLs cleanly by using a shared route table!
    let routes = Arc::new(Mutex::new(HashMap::<String, MockResponse>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let routes_bg = routes.clone();
    let th = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let r = routes_bg.lock().unwrap().clone();
                    handle_client(&mut s, &r);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let (m, sig) = build_signed_bundle(
        &base,
        "0.4.0",
        10,
        UpdateChannel::Stable,
        1_700_000_000,
        1_702_592_000,
        false,
        &payload,
        "windows",
        "x86_64",
        AssetKind::NsisInstaller,
    );
    {
        let mut r = routes.lock().unwrap();
        r.insert(
            "/update-manifest.json".to_owned(),
            MockResponse::ok(m).with_header("ETag", "\"etag-10\""),
        );
        r.insert(
            "/update-manifest.json.sig".to_owned(),
            MockResponse::ok(sig),
        );
        r.insert("/asset.exe".to_owned(), MockResponse::ok(payload.clone()));
    }

    let (staging, spawn_called) = MockStaging::normal();
    let engine = make_engine(
        format!("{base}/update-manifest.json"),
        tmp.path().join("stage"),
        InstallMode::WindowsNsis,
        vec![test_key(KeyStatus::Active, None)],
        Box::new(staging),
        Box::new(MockCodeSign {
            fail_with: None,
            outcome: CodeSignOutcome::Verified,
        }),
        Duration::from_secs(5),
    );

    let cancel = AtomicBool::new(false);
    let t0 = Instant::now();
    let out = engine
        .check_for_updates(
            &CheckParams {
                allow_prerelease: false,
                last_etag: None,
                last_seen_seq: Some(9),
                last_seen_timestamp: Some(1_699_999_000),
                now_unix: 1_700_000_100,
            },
            &cancel,
        )
        .unwrap();
    let check_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        check_ms < 50.0 || cfg!(debug_assertions),
        "check latency was {check_ms:.2}ms"
    );
    let offer = out.offer.expect("expected update offer");
    assert_eq!(offer.version.to_string(), "0.4.0");
    assert_eq!(out.etag.as_deref(), Some("\"etag-10\""));

    // ETag 304 Not Modified path
    let out_304 = engine
        .check_for_updates(
            &CheckParams {
                allow_prerelease: false,
                last_etag: out.etag.as_deref(),
                last_seen_seq: out.manifest_seq,
                last_seen_timestamp: out.manifest_timestamp,
                now_unix: 1_700_000_200,
            },
            &cancel,
        )
        .unwrap();
    assert!(out_304.not_modified);
    assert!(out_304.offer.is_none());

    // Download + verify + TOCTOU-closed handoff
    let mut progress_hits = 0usize;
    let mut saw_verify = false;
    let (staged, auth_ok) = engine
        .download_and_verify(
            &offer,
            &cancel,
            &mut |got, total| {
                assert!(got <= total);
                progress_hits += 1;
            },
            &mut || {
                saw_verify = true;
            },
        )
        .unwrap();
    assert!(auth_ok);
    assert!(saw_verify);
    assert!(progress_hits >= 1);
    engine.verify_and_launch_installer(&staged, &offer).unwrap();
    assert_eq!(spawn_called.load(Ordering::Acquire), 1);

    stop.store(true, Ordering::Release);
    let _ = th.join();
}

fn with_dynamic_server(f: impl FnOnce(&str, &Arc<Mutex<HashMap<String, MockResponse>>>)) {
    let routes = Arc::new(Mutex::new(HashMap::<String, MockResponse>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let routes_bg = routes.clone();
    let th = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let r = routes_bg.lock().unwrap().clone();
                    handle_client(&mut s, &r);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });
    f(&base, &routes);
    stop.store(true, Ordering::Release);
    let _ = th.join();
}

#[test]
fn rejects_all_manifest_and_download_faults() {
    let payload = b"GOOD_INSTALLER_PAYLOAD_BYTES_ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_vec();
    let cancel = AtomicBool::new(false);

    with_dynamic_server(|base, routes| {
        let tmp = tempfile::tempdir().unwrap();
        let stage_dir = tmp.path().join("stage");
        let (m_ok, sig_ok) = build_signed_bundle(
            base,
            "0.4.0",
            10,
            UpdateChannel::Stable,
            1_700_000_000,
            1_702_592_000,
            false,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );

        let setup = |m: Vec<u8>, sig: Vec<u8>, asset: MockResponse| {
            let mut r = routes.lock().unwrap();
            r.clear();
            r.insert("/update-manifest.json".to_owned(), MockResponse::ok(m));
            r.insert(
                "/update-manifest.json.sig".to_owned(),
                MockResponse::ok(sig),
            );
            r.insert("/asset.exe".to_owned(), asset);
        };

        let std_params = CheckParams {
            allow_prerelease: false,
            last_etag: None,
            last_seen_seq: Some(10),
            last_seen_timestamp: Some(1_700_000_000),
            now_unix: 1_700_000_100,
        };

        // 1. Bad signature
        let mut bad_m = m_ok.clone();
        bad_m[0] ^= 0x01;
        setup(bad_m, sig_ok.clone(), MockResponse::ok(payload.clone()));
        let (st, _) = MockStaging::normal();
        let eng = make_engine(
            format!("{base}/update-manifest.json"),
            stage_dir.clone(),
            InstallMode::WindowsNsis,
            vec![test_key(KeyStatus::Active, None)],
            Box::new(st),
            Box::new(MockCodeSign {
                fail_with: None,
                outcome: CodeSignOutcome::Verified,
            }),
            Duration::from_secs(3),
        );
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(ManifestVerifyError::BadSignature))
        ));

        // 2. Missing signature (404)
        routes.lock().unwrap().remove("/update-manifest.json.sig");
        routes.lock().unwrap().insert(
            "/update-manifest.json".to_owned(),
            MockResponse::ok(m_ok.clone()),
        );
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::HttpStatus(404))
        ));

        // 3. Expired manifest (freeze attack)
        let (m_exp, sig_exp) = build_signed_bundle(
            base,
            "0.4.0",
            11,
            UpdateChannel::Stable,
            1_600_000_000,
            1_602_592_000,
            false,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );
        setup(m_exp, sig_exp, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(ManifestVerifyError::ManifestExpired))
        ));

        // 4. Rollback sequence & timestamp
        let (m_rb, sig_rb) = build_signed_bundle(
            base,
            "0.4.0",
            5,
            UpdateChannel::Stable,
            1_700_000_000,
            1_702_592_000,
            false,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );
        setup(m_rb, sig_rb, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(
                ManifestVerifyError::SequenceRollback { .. }
            ))
        ));

        // 5. Downgrade attempt
        let (m_down, sig_down) = build_signed_bundle(
            base,
            "0.2.9",
            12,
            UpdateChannel::Stable,
            1_700_000_000,
            1_702_592_000,
            false,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );
        setup(m_down, sig_down, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(ManifestVerifyError::NotNewer { .. }))
        ));

        // 6. Prerelease on stable channel
        let (m_pre, sig_pre) = build_signed_bundle(
            base,
            "0.4.0-rc.1",
            12,
            UpdateChannel::Prerelease,
            1_700_000_000,
            1_702_592_000,
            false,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );
        setup(m_pre, sig_pre, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(
                ManifestVerifyError::PrereleaseRejected(_)
            ))
        ));
        let mut pre_params = std_params.clone();
        pre_params.allow_prerelease = true;
        assert!(
            eng.check_for_updates(&pre_params, &cancel)
                .unwrap()
                .offer
                .is_some()
        );

        // 7. Yanked release
        let (m_yank, sig_yank) = build_signed_bundle(
            base,
            "0.4.0",
            12,
            UpdateChannel::Stable,
            1_700_000_000,
            1_702_592_000,
            true,
            &payload,
            "windows",
            "x86_64",
            AssetKind::NsisInstaller,
        );
        setup(m_yank, sig_yank, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(ManifestVerifyError::ReleaseYanked(_)))
        ));

        // 8. Wrong OS/arch asset
        let (m_arch, sig_arch) = build_signed_bundle(
            base,
            "0.4.0",
            12,
            UpdateChannel::Stable,
            1_700_000_000,
            1_702_592_000,
            false,
            &payload,
            "windows",
            "aarch64",
            AssetKind::NsisInstaller,
        );
        setup(m_arch, sig_arch, MockResponse::ok(payload.clone()));
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(
                ManifestVerifyError::MissingMatchingAsset { .. }
            ))
        ));

        // 9. Revoked / expired key
        setup(
            m_ok.clone(),
            sig_ok.clone(),
            MockResponse::ok(payload.clone()),
        );
        let (st_rev, _) = MockStaging::normal();
        let eng_rev = make_engine(
            format!("{base}/update-manifest.json"),
            stage_dir.clone(),
            InstallMode::WindowsNsis,
            vec![test_key(KeyStatus::Revoked, None)],
            Box::new(st_rev),
            Box::new(MockCodeSign {
                fail_with: None,
                outcome: CodeSignOutcome::Verified,
            }),
            Duration::from_secs(3),
        );
        assert!(matches!(
            eng_rev.check_for_updates(&std_params, &cancel),
            Err(UpdateError::Manifest(ManifestVerifyError::RevokedKey(_)))
        ));

        // 10. 403 rate limit + Retry-After + bounded backoff
        routes.lock().unwrap().insert(
            "/update-manifest.json".to_owned(),
            MockResponse::status(403, "Forbidden").with_header("Retry-After", "9999"),
        );
        assert!(matches!(
            eng.check_for_updates(&std_params, &cancel),
            Err(UpdateError::RateLimited {
                status: 403,
                retry_after_secs: Some(9999)
            })
        ));
        assert_eq!(bounded_backoff_secs(1, Some(9999)), 300);

        // 11. 500 server error
        routes.lock().unwrap().insert(
            "/update-manifest.json".to_owned(),
            MockResponse::status(500, "Internal Server Error"),
        );
        let err_500 = eng.check_for_updates(&std_params, &cancel).unwrap_err();
        assert!(matches!(err_500, UpdateError::HttpStatus(500)));
        assert!(err_500.is_retryable());

        // 12. Truncated download
        let mut trunc = MockResponse::ok(payload.clone());
        trunc.truncate_after = Some(10);
        setup(m_ok.clone(), sig_ok.clone(), trunc);
        let offer = eng
            .check_for_updates(&std_params, &cancel)
            .unwrap()
            .offer
            .unwrap();
        assert!(matches!(
            eng.download_and_verify(&offer, &cancel, &mut |_, _| {}, &mut || {}),
            Err(UpdateError::SizeMismatch { .. }) | Err(UpdateError::Network(_))
        ));

        // 13. Corrupted bytes (same length, 1 bit flipped)
        let mut corrupt = payload.clone();
        corrupt[5] ^= 0xFF;
        setup(m_ok.clone(), sig_ok.clone(), MockResponse::ok(corrupt));
        assert!(matches!(
            eng.download_and_verify(&offer, &cancel, &mut |_, _| {}, &mut || {}),
            Err(UpdateError::HashMismatch)
        ));

        // 14. Symlink/reparse-point staging dir rejected
        let (mut st_rp, _) = (MockStaging::normal().0, 0);
        st_rp.force_reparse = true;
        setup(
            m_ok.clone(),
            sig_ok.clone(),
            MockResponse::ok(payload.clone()),
        );
        let eng_rp = make_engine(
            format!("{base}/update-manifest.json"),
            stage_dir.clone(),
            InstallMode::WindowsNsis,
            vec![test_key(KeyStatus::Active, None)],
            Box::new(st_rp),
            Box::new(MockCodeSign {
                fail_with: None,
                outcome: CodeSignOutcome::Verified,
            }),
            Duration::from_secs(3),
        );
        assert!(matches!(
            eng_rp.download_and_verify(&offer, &cancel, &mut |_, _| {}, &mut || {}),
            Err(UpdateError::ReparsePointRejected { .. })
        ));

        // 15. Cancel mid-download
        let cancel_mid = AtomicBool::new(true);
        assert!(matches!(
            eng.download_and_verify(&offer, &cancel_mid, &mut |_, _| {}, &mut || {}),
            Err(UpdateError::Cancelled)
        ));

        // 16. Slow timeout (delay > WinHTTP receive timeout)
        let mut slow = MockResponse::ok(m_ok.clone());
        slow.delay = Duration::from_millis(2500);
        routes
            .lock()
            .unwrap()
            .insert("/update-manifest.json".to_owned(), slow);
        let (st_to, _) = MockStaging::normal();
        let eng_to = make_engine(
            format!("{base}/update-manifest.json"),
            stage_dir.clone(),
            InstallMode::WindowsNsis,
            vec![test_key(KeyStatus::Active, None)],
            Box::new(st_to),
            Box::new(MockCodeSign {
                fail_with: None,
                outcome: CodeSignOutcome::Verified,
            }),
            Duration::from_millis(500),
        );
        let to_res = eng_to.check_for_updates(&std_params, &cancel);
        assert!(
            matches!(
                to_res,
                Err(UpdateError::Timeout) | Err(UpdateError::Network(_))
            ),
            "expected timeout/network error, got {to_res:?}"
        );

        // 17. Mid-handoff TOCTOU tamper rejected before spawn
        setup(m_ok, sig_ok, MockResponse::ok(payload.clone()));
        let (st_tamper, tamper_spawns) = MockStaging::normal();
        let tamper_slot = st_tamper.tamper_before_spawn.clone();
        let eng_tamper = make_engine(
            format!("{base}/update-manifest.json"),
            stage_dir.clone(),
            InstallMode::WindowsNsis,
            vec![test_key(KeyStatus::Active, None)],
            Box::new(st_tamper),
            Box::new(MockCodeSign {
                fail_with: None,
                outcome: CodeSignOutcome::Verified,
            }),
            Duration::from_secs(3),
        );
        let (staged, _) = eng_tamper
            .download_and_verify(&offer, &cancel, &mut |_, _| {}, &mut || {})
            .unwrap();
        *tamper_slot.lock().unwrap() = Some(b"EVIL_TAMPERED_BYTES".to_vec());
        assert!(matches!(
            eng_tamper.verify_and_launch_installer(&staged, &offer),
            Err(UpdateError::SizeMismatch { .. }) | Err(UpdateError::HashMismatch)
        ));
        assert_eq!(tamper_spawns.load(Ordering::Acquire), 0);

        // 18. Mismatched install mode refuses in-app install
        #[cfg(target_os = "macos")]
        assert!(matches!(
            scratchpad_platform::update::macos_backend::NsUrlSessionTransport::new(true)
                .download_stream(
                    &format!("{base}/asset.exe"),
                    Duration::from_secs(3),
                    1024,
                    &cancel,
                    &mut |_| Ok(()),
                ),
            Err(UpdateError::InstallModeMismatch(InstallMode::MacOsBundle))
        ));
        for mode in [
            InstallMode::WindowsPortable,
            InstallMode::MacOsBundle,
            InstallMode::DevBuild,
        ] {
            let (st_m, _) = MockStaging::normal();
            let eng_m = make_engine(
                format!("{base}/update-manifest.json"),
                stage_dir.clone(),
                mode,
                vec![test_key(KeyStatus::Active, None)],
                Box::new(st_m),
                Box::new(MockCodeSign {
                    fail_with: None,
                    outcome: CodeSignOutcome::Verified,
                }),
                Duration::from_secs(3),
            );
            assert!(matches!(
                eng_m.download_and_verify(&offer, &cancel, &mut |_, _| {}, &mut || {}),
                Err(UpdateError::InstallModeMismatch(_))
            ));
        }

        // 19. URL parser smuggling (# fragment) and non-443 port rejected
        assert!(!scratchpad_platform::update::is_allowed_update_url(
            "https://github.com#x:8443/aemreaydin/Scratchpad/releases",
            false
        ));
        assert!(!scratchpad_platform::update::is_allowed_update_url(
            "https://github.com/otheruser/otherrepo/releases/latest/download/update-manifest.json",
            false
        ));
        assert!(scratchpad_platform::update::is_allowed_update_url(
            "https://github.com/aemreaydin/Scratchpad/releases/latest/download/update-manifest.json",
            false
        ));
    });
}

#[test]
fn real_os_sha256_matches_fips_vector_and_rejects_bad_p256_sig() {
    let crypto = MockCrypto::new();
    let digest = crypto.real.sha256(b"abc").unwrap();
    assert_eq!(
        encode_hex_lower(&digest),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // NIST P-256 generator point G with a bogus signature must verify false (never panic/accept).
    let g_xy: [u8; 64] = decode_hex(
        "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296\
         4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
    )
    .unwrap()
    .try_into()
    .unwrap();
    let bad_sig = [0x11u8; 64];
    let ok = crypto
        .real
        .verify_ecdsa_p256_p1363(&g_xy, b"Scratchpad", &bad_sig)
        .unwrap();
    assert!(!ok);
}

proptest! {
    #[test]
    fn semver_ordering_is_total_and_prerelease_ranks_below_final(
        maj in 0u64..10,
        min in 0u64..10,
        pat in 0u64..10,
        pre_n in 0u64..100,
    ) {
        let pre = SemVer::parse(&format!("{maj}.{min}.{pat}-rc.{pre_n}")).unwrap();
        let fin = SemVer::parse(&format!("{maj}.{min}.{pat}")).unwrap();
        prop_assert!(pre < fin);
        prop_assert_eq!(pre.cmp(&pre), std::cmp::Ordering::Equal);
        prop_assert_eq!(fin.cmp(&fin), std::cmp::Ordering::Equal);
        if pre_n < 99 {
            let pre_next = SemVer::parse(&format!("{maj}.{min}.{pat}-rc.{}", pre_n + 1)).unwrap();
            prop_assert!(pre < pre_next);
            prop_assert!(pre_next < fin);
        }
    }

    #[test]
    fn update_state_machine_never_reaches_ready_without_verifying(
        bytes in 0u64..10_000,
        total in 1u64..10_000,
    ) {
        let s0 = UpdateState::Idle;
        let s1 = transition_state(&s0, UpdateEvent::VerifiedReady {
            version: "9.9.9".into(),
            staged_path: PathBuf::from("evil.exe"),
            authenticode_verified: true,
            release_url: "https://github.com/aemreaydin/Scratchpad/releases".into(),
        });
        prop_assert_eq!(s1, UpdateState::Idle);

        let dl = UpdateState::Downloading {
            version: "0.4.0".into(),
            bytes_received: 0,
            total_bytes: total,
        };
        let dl2 = transition_state(&dl, UpdateEvent::DownloadProgress {
            bytes_received: bytes,
            total_bytes: total,
        });
        if let UpdateState::Downloading { bytes_received, total_bytes, .. } = dl2 {
            prop_assert!(bytes_received <= total_bytes);
        } else {
            prop_assert!(false, "expected Downloading state");
        }

        let verifying = UpdateState::Verifying { version: "0.4.0".into() };
        prop_assert_eq!(transition_state(&verifying, UpdateEvent::Cancel), verifying);
        prop_assert_eq!(transition_state(&UpdateState::Checking, UpdateEvent::Cancel), UpdateState::Idle);
    }

    #[test]
    fn reconcile_post_update_never_false_positives(
        m1 in 0u64..10,
        n1 in 0u64..10,
        p1 in 0u64..10,
        m2 in 0u64..10,
        n2 in 0u64..10,
        p2 in 0u64..10,
    ) {
        let prev = SemVer { major: m1, minor: n1, patch: p1, pre: Vec::new() };
        let cur = SemVer { major: m2, minor: n2, patch: p2, pre: Vec::new() };
        let prev_s = prev.to_string();
        let handoff = PostUpdateHandoff {
            from_version: prev_s.clone(),
            target_version: cur.to_string(),
            staged_filename: None,
        };

        let out_h = reconcile_post_update(&cur, Some(&prev_s), Some(&handoff));
        let out_n = reconcile_post_update(&cur, Some(&prev_s), None);

        if cur > prev {
            let h_ok = matches!(out_h, ReconcileOutcome::Updated { clear_skipped: true, .. });
            let n_ok = matches!(out_n, ReconcileOutcome::Updated { clear_skipped: true, .. });
            prop_assert!(h_ok);
            prop_assert!(n_ok);
            // Consumed restart fires at most once.
            prop_assert_eq!(
                reconcile_post_update(&cur, Some(&cur.to_string()), None),
                ReconcileOutcome::NoChange
            );
        } else if cur < prev {
            let h_ok = matches!(out_h, ReconcileOutcome::Downgraded { .. });
            let n_ok = matches!(out_n, ReconcileOutcome::Downgraded { .. });
            prop_assert!(h_ok);
            prop_assert!(n_ok);
        } else {
            let h_ok = matches!(out_h, ReconcileOutcome::InstallFailed { .. });
            prop_assert!(h_ok);
            prop_assert_eq!(out_n, ReconcileOutcome::NoChange);
        }
    }
}

#[test]
fn reconcile_handles_first_run_and_corrupt_handoff_cleanly() {
    let cur = SemVer::parse("0.5.0").unwrap();
    assert_eq!(
        reconcile_post_update(&cur, None, None),
        ReconcileOutcome::FirstRun
    );

    let corrupt = PostUpdateHandoff {
        from_version: "0.4.0\u{202E}evil".into(),
        target_version: "0.5.0".into(),
        staged_filename: None,
    };
    assert_eq!(
        reconcile_post_update(&cur, None, Some(&corrupt)),
        ReconcileOutcome::FirstRun
    );
    assert_eq!(
        reconcile_post_update(&cur, Some("0.4.1"), Some(&corrupt)),
        ReconcileOutcome::Updated {
            from_version: "0.4.1".into(),
            to_version: "0.5.0".into(),
            clear_skipped: true,
        }
    );
}

#[test]
fn just_updated_state_transitions_and_semver_caps() {
    let s = transition_state(
        &UpdateState::Idle,
        UpdateEvent::PostUpdateConfirmed {
            from_version: Some("0.4.0".into()),
            version: "0.4.1".into(),
        },
    );
    assert_eq!(
        s,
        UpdateState::JustUpdated {
            from_version: Some("0.4.0".into()),
            version: "0.4.1".into(),
        }
    );
    assert_eq!(
        transition_state(&s, UpdateEvent::AcknowledgeUpdated),
        UpdateState::Idle
    );
    assert_eq!(
        transition_state(&s, UpdateEvent::StartCheck),
        UpdateState::Checking
    );
    assert!(SemVer::parse("1.2.3-\u{202E}rc.1").is_err());
    assert!(SemVer::parse(&format!("1.2.3-{}", "a".repeat(33))).is_err());
    assert!(SemVer::parse("1.2.3-a.b.c.d.e.f.g.h.i").is_err());
}

#[test]
fn staging_cleanup_respects_allowlist_and_protected_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    // Canonicalize so macOS's /var -> /private/var system symlink does not trip strict ancestor checks.
    let root = fs::canonicalize(tmp.path()).unwrap();
    let staging = root.join("updates");
    let data = root.join("data");
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(staging.join("subdir.exe")).unwrap();
    fs::write(staging.join("Scratchpad-0.4.1-setup.exe"), b"exe").unwrap();
    fs::write(staging.join("Scratchpad-0.4.1-setup.exe.partial"), b"part").unwrap();
    fs::write(staging.join("notes.md"), b"keep").unwrap();
    fs::write(staging.join("helper.dll"), b"keep").unwrap();
    fs::write(data.join("old.exe"), b"keep").unwrap();

    assert!(!is_safe_staging_cleanup_name("CON.exe"));
    assert!(!is_safe_staging_cleanup_name("NUL.exe.partial"));
    assert!(!is_safe_staging_cleanup_name("../evil.exe"));
    assert!(!is_safe_staging_cleanup_name("notes.md"));
    assert!(is_safe_staging_cleanup_name("Scratchpad-0.4.1-setup.exe"));
    assert!(is_safe_staging_cleanup_name(
        "Scratchpad-0.4.1-setup.exe.partial"
    ));

    #[cfg(windows)]
    let guard = scratchpad_platform::update::windows_backend::WinStagingGuard;
    #[cfg(target_os = "macos")]
    let guard = scratchpad_platform::update::macos_backend::PosixStagingGuard;

    // Overlap with protected dir must delete nothing.
    assert_eq!(cleanup_staging_dir(&guard, &data, &[data.as_path()]), 0);
    assert!(data.join("old.exe").exists());

    assert_eq!(cleanup_staging_dir(&guard, &staging, &[data.as_path()]), 2);
    assert!(!staging.join("Scratchpad-0.4.1-setup.exe").exists());
    assert!(!staging.join("Scratchpad-0.4.1-setup.exe.partial").exists());
    assert!(staging.join("notes.md").exists());
    assert!(staging.join("helper.dll").exists());
    assert!(staging.join("subdir.exe").is_dir());
}
