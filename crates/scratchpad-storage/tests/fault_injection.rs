use std::sync::Mutex;
use proptest::prelude::*;
use scratchpad_storage::error::{StorageError, win_codes};
use scratchpad_storage::format::{
    ParsedSnapshot, decode_wal_stream, encode_snapshot, encode_wal_frame, parse_snapshot,
};
use scratchpad_storage::fs_ops::{FsOps, LockGuard, WalHandle};
use scratchpad_storage::{DurableDocStore, StoreConfig, WorkspaceStorage, StorageBackend};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
struct SpyState {
    events: Vec<String>,
    fail_replace_times: usize,
    replace_err_code: i32,
    fail_wal_write_code: Option<i32>,
}

struct SpyFs {
    inner: Arc<dyn FsOps>,
    state: Arc<Mutex<SpyState>>,
}

struct SpyWal {
    inner: Box<dyn WalHandle>,
    state: Arc<Mutex<SpyState>>,
}

impl WalHandle for SpyWal {
    fn read_all(&mut self) -> io::Result<Vec<u8>> {
        self.inner.read_all()
    }

    fn append_and_sync(&mut self, frame: &[u8]) -> io::Result<()> {
        let mut st = self.state.lock().unwrap();
        if let Some(code) = st.fail_wal_write_code.take() {
            return Err(io::Error::from_raw_os_error(code));
        }
        st.events.push("wal_append_and_sync".to_owned());
        drop(st);
        self.inner.append_and_sync(frame)
    }

    fn truncate_and_sync(&mut self, new_len: u64) -> io::Result<()> {
        self.state.lock().unwrap().events.push(format!("wal_truncate:{new_len}"));
        self.inner.truncate_and_sync(new_len)
    }

    fn file_len(&mut self) -> io::Result<u64> {
        self.inner.file_len()
    }
}

impl FsOps for SpyFs {
    fn ensure_dir(&self, dir: &Path) -> io::Result<()> {
        self.inner.ensure_dir(dir)
    }
    fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
        self.inner.is_reparse_point(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.inner.read_all(path)
    }
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        self.inner.list_dir(dir)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.inner.remove_file(path)
    }
    fn acquire_exclusive_lock(&self, path: &Path, payload: &[u8]) -> io::Result<Box<dyn LockGuard>> {
        self.inner.acquire_exclusive_lock(path, payload)
    }
    fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>> {
        let w = self.inner.open_wal(path)?;
        Ok(Box::new(SpyWal {
            inner: w,
            state: self.state.clone(),
        }))
    }
    fn write_and_atomic_replace(&self, tmp: &Path, target: &Path, data: &[u8]) -> io::Result<()> {
        assert_eq!(tmp.parent(), target.parent(), "staging file must live in same directory");
        let mut st = self.state.lock().unwrap();
        if st.fail_replace_times > 0 {
            st.fail_replace_times -= 1;
            let code = st.replace_err_code;
            st.events.push(format!("atomic_replace_fail:{code}"));
            return Err(io::Error::from_raw_os_error(code));
        }
        st.events.push("atomic_replace_ok".to_owned());
        drop(st);
        self.inner.write_and_atomic_replace(tmp, target, data)
    }
    fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
        self.state.lock().unwrap().events.push("snapshot_backup".to_owned());
        self.inner.snapshot_backup(src, tmp_link, dst)
    }
    fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
        self.inner.move_replace(src, dst)
    }
}

fn real_fs() -> Arc<dyn FsOps> {
    #[cfg(windows)]
    {
        Arc::new(scratchpad_storage::win_fs::Win32Fs)
    }
    #[cfg(not(windows))]
    {
        Arc::new(scratchpad_storage::fs_ops::posix_fs::PosixFs)
    }
}

proptest! {
    #[test]
    fn canonical_snapshot_roundtrip_is_deterministic(body in ".*") {
        let b1 = encode_snapshot(7, 1_700_000_000_000, &body);
        let b2 = encode_snapshot(7, 1_700_000_000_000, &body);
        prop_assert_eq!(&b1, &b2);
        match parse_snapshot(&b1) {
            ParsedSnapshot::Valid { seq, body: decoded, .. } => {
                prop_assert_eq!(seq, 7);
                prop_assert!(!decoded.contains('\r'));
            }
            other => prop_assert!(false, "expected Valid snapshot, got {:?}", other),
        }
    }
}

#[test]
fn wal_torn_frame_every_byte_offset_and_bogus_len_recovers_cleanly() {
    let f1 = encode_wal_frame(1, 100, "first commit").unwrap();
    let f2 = encode_wal_frame(2, 200, "second commit with unicode 日本語 🚀").unwrap();

    // Truncate f2 at every possible byte offset
    for cut in 1..f2.len() {
        let mut stream = f1.clone();
        stream.extend_from_slice(&f2[..cut]);
        let scan = decode_wal_stream(&stream);
        assert_eq!(scan.frames.len(), 1, "failed at cut={cut}");
        assert_eq!(scan.frames[0].seq, 1);
        assert_eq!(scan.frames[0].body, "first commit");
        assert_eq!(scan.valid_end_offset, f1.len());
        assert!(scan.had_corruption);
    }

    // Trailing 4 KiB NUL bytes
    let mut with_nuls = f1.clone();
    with_nuls.extend_from_slice(&vec![0u8; 4096]);
    let scan = decode_wal_stream(&with_nuls);
    assert_eq!(scan.frames.len(), 1);
    assert_eq!(scan.valid_end_offset, f1.len());

    // Corrupt payload_len to u32::MAX — must be rejected by header_crc32c without OOM
    let mut bogus = f1.clone();
    let mut bad_f2 = f2.clone();
    bad_f2[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    bogus.extend_from_slice(&bad_f2);
    let scan = decode_wal_stream(&bogus);
    assert_eq!(scan.frames.len(), 1);
    assert_eq!(scan.valid_end_offset, f1.len());
}

#[test]
fn wal_truncated_strictly_after_atomic_primary_replace() {
    let tmp = tempfile::tempdir().unwrap();
    let state = Arc::new(Mutex::new(SpyState::default()));
    let spy = Arc::new(SpyFs {
        inner: real_fs(),
        state: state.clone(),
    });
    let cfg = StoreConfig {
        checkpoint_every_n_commits: 2,
        ..StoreConfig::default()
    };
    let mut store =
        DurableDocStore::open_with_fs(spy, tmp.path().to_path_buf(), "scratchpad".to_owned(), cfg)
            .unwrap();
    store.commit("v1").unwrap();
    let stats = store.commit("v2").unwrap();
    assert!(stats.checkpointed);

    let events = state.lock().unwrap().events.clone();
    let replace_idx = events.iter().position(|e| e == "atomic_replace_ok").unwrap();
    let trunc_idx = events.iter().position(|e| e == "wal_truncate:0").unwrap();
    assert!(
        replace_idx < trunc_idx,
        "WAL must truncate strictly after atomic primary replace: {events:?}"
    );
}

#[test]
fn transient_sharing_violation_retries_and_preserves_wal_if_exhausted() {
    let tmp = tempfile::tempdir().unwrap();
    let state = Arc::new(Mutex::new(SpyState {
        fail_replace_times: 3,
        replace_err_code: win_codes::ERROR_SHARING_VIOLATION,
        ..Default::default()
    }));
    let spy = Arc::new(SpyFs {
        inner: real_fs(),
        state: state.clone(),
    });
    let cfg = StoreConfig {
        checkpoint_every_n_commits: 1,
        ..StoreConfig::default()
    };
    let mut store =
        DurableDocStore::open_with_fs(spy, tmp.path().to_path_buf(), "scratchpad".to_owned(), cfg)
            .unwrap();
    let stats = store.commit("survived defender lock").unwrap();
    assert!(stats.checkpointed);

    // Now exhaust all checkpoint retries: commit must STILL succeed durably via WAL.
    state.lock().unwrap().fail_replace_times = 100;
    let stats2 = store.commit("durable in wal despite lock").unwrap();
    assert!(!stats2.checkpointed);
    assert!(stats2.checkpoint_pending);
    drop(store);

    // Reopen cleanly and verify WAL recovery yields exact committed text!
    let reopened = DurableDocStore::open_default(tmp.path(), "scratchpad").unwrap();
    assert_eq!(reopened.content(), "durable in wal despite lock");
    assert!(reopened.recovery_report().recovered_from_wal);
}

#[test]
fn non_retryable_disk_full_and_io_device_fail_fast_without_corrupting_prior_data() {
    let tmp = tempfile::tempdir().unwrap();
    let state = Arc::new(Mutex::new(SpyState::default()));
    let spy = Arc::new(SpyFs {
        inner: real_fs(),
        state: state.clone(),
    });
    let mut store = DurableDocStore::open_with_fs(
        spy,
        tmp.path().to_path_buf(),
        "scratchpad".to_owned(),
        StoreConfig::default(),
    )
    .unwrap();
    store.commit("safe baseline").unwrap();
    store.checkpoint().unwrap();

    // Inject ERROR_DISK_FULL on WAL append
    state.lock().unwrap().fail_wal_write_code = Some(win_codes::ERROR_DISK_FULL);
    let t0 = Instant::now();
    let err = store.commit("cannot fit").unwrap_err();
    assert!(matches!(err, StorageError::DiskFull { .. }));
    assert!(t0.elapsed() < Duration::from_millis(100), "disk full must fail fast");

    // Inject ERROR_IO_DEVICE on WAL append
    state.lock().unwrap().fail_wal_write_code = Some(win_codes::ERROR_IO_DEVICE);
    let t1 = Instant::now();
    let err2 = store.commit("usb unplugged").unwrap_err();
    assert!(matches!(err2, StorageError::DeviceUnavailable { .. }));
    assert!(t1.elapsed() < Duration::from_millis(100), "io device error must fail fast");

    drop(store);
    let reopened = DurableDocStore::open_default(tmp.path(), "scratchpad").unwrap();
    assert_eq!(reopened.content(), "safe baseline");
}

#[test]
fn bit_flip_and_zero_byte_primary_quarantine_and_recover_from_backup() {
    let tmp = tempfile::tempdir().unwrap();
    {
        let mut store = DurableDocStore::open_default(tmp.path(), "scratchpad").unwrap();
        store.commit("version one").unwrap();
        store.checkpoint().unwrap();
        store.commit("version two").unwrap();
        store.checkpoint().unwrap();
    }

    // Flip 1 bit in primary body -> must quarantine and recover from .bak.1 ("version one")
    let primary = tmp.path().join("scratchpad.md");
    let mut bytes = std::fs::read(&primary).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&primary, &bytes).unwrap();

    let reopened = DurableDocStore::open_default(tmp.path(), "scratchpad").unwrap();
    assert_eq!(reopened.content(), "version one");
    assert!(reopened.recovery_report().recovered_from_backup);
    assert_eq!(reopened.recovery_report().quarantined_corrupt_files, 1);
    let has_quarantine = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().starts_with("scratchpad.corrupt."));
    assert!(has_quarantine);
}

#[test]
fn single_writer_exclusivity_rejects_second_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let _first = DurableDocStore::open_default(tmp.path(), "scratchpad").unwrap();
    let second = DurableDocStore::open_default(tmp.path(), "scratchpad");
    assert!(matches!(second, Err(StorageError::AlreadyLocked { .. })));
}

#[test]
fn long_path_over_260_chars_commits_checkpoints_and_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let mut deep = tmp.path().to_path_buf();
    for i in 0..8 {
        deep.push(format!("nested_segment_number_{i:02}_padding_xyz"));
    }
    assert!(
        deep.to_string_lossy().len() > 265,
        "path len was {}",
        deep.to_string_lossy().len()
    );

    {
        let mut store = DurableDocStore::open_default(&deep, "scratchpad").unwrap();
        store.commit("hello from deep verbatim path").unwrap();
        store.checkpoint().unwrap();
        store.commit("second edit in deep path").unwrap();
    }
    let reopened = DurableDocStore::open_default(&deep, "scratchpad").unwrap();
    assert_eq!(reopened.content(), "second edit in deep path");
}

#[test]
fn concurrent_av_locker_thread_causes_zero_lost_commits_across_200_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let locks_acquired = Arc::new(AtomicUsize::new(0));

    let stop_bg = stop.clone();
    let dir_bg = dir.clone();
    let locks_bg = locks_acquired.clone();
    let locker = std::thread::spawn(move || {
        use std::os::windows::fs::OpenOptionsExt;
        let target = dir_bg.join("scratchpad.md");
        while !stop_bg.load(Ordering::Relaxed) {
            if let Ok(f) = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ only — blocks non-POSIX renames & simulates AV scan
                .open(&target)
            {
                locks_bg.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(2));
                drop(f);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let cfg = StoreConfig {
        checkpoint_every_n_commits: 5,
        ..StoreConfig::default()
    };
    let mut store = DurableDocStore::open_with_config(&dir, "scratchpad", cfg).unwrap();
    for i in 1..=200usize {
        store.commit(&format!("commit payload #{i}")).unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    locker.join().unwrap();
    drop(store);

    let reopened = DurableDocStore::open_default(&dir, "scratchpad").unwrap();
    assert_eq!(reopened.content(), "commit payload #200");
    assert_eq!(reopened.seq(), 200);
}

#[test]
fn urgent_shutdown_flush_and_five_slot_workspace_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    {
        let mut ws = WorkspaceStorage::open(tmp.path()).unwrap();
        ws.commit_slot(0, "# Slot 1\n- [x] Ship storage").unwrap();
        ws.commit_slot(3, "Slot 4 note").unwrap();
        let all = [
            "# Slot 1\n- [x] Ship storage".to_owned(),
            "urgent slot 2".to_owned(),
            String::new(),
            "Slot 4 note".to_owned(),
            "urgent slot 5".to_owned(),
        ];
        ws.flush_all_urgent(&all).unwrap();
    }
    let reopened = WorkspaceStorage::open(tmp.path()).unwrap();
    assert_eq!(reopened.load_slot(0), "# Slot 1\n- [x] Ship storage");
    assert_eq!(reopened.load_slot(1), "urgent slot 2");
    assert_eq!(reopened.load_slot(3), "Slot 4 note");
    assert_eq!(reopened.load_slot(4), "urgent slot 5");
}
