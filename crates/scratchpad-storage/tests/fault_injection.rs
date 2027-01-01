use proptest::prelude::*;
use scratchpad_storage::error::StorageError;
#[cfg(windows)]
use scratchpad_storage::error::win_codes;

#[cfg(windows)]
const TEST_RETRYABLE_ERR: i32 = win_codes::ERROR_SHARING_VIOLATION;
#[cfg(unix)]
const TEST_RETRYABLE_ERR: i32 = libc::EBUSY;

#[cfg(windows)]
const TEST_DISK_FULL_ERR: i32 = win_codes::ERROR_DISK_FULL;
#[cfg(unix)]
const TEST_DISK_FULL_ERR: i32 = libc::ENOSPC;

#[cfg(windows)]
const TEST_IO_DEVICE_ERR: i32 = win_codes::ERROR_IO_DEVICE;
#[cfg(unix)]
const TEST_IO_DEVICE_ERR: i32 = libc::EIO;
use scratchpad_storage::format::{
    ParsedSnapshot, decode_wal_stream, encode_snapshot, encode_wal_frame, parse_snapshot,
};
use scratchpad_storage::fs_ops::{FsOps, LockGuard, WalHandle};
use scratchpad_storage::{
    AppMetadata, DurableDocStore, StorageBackend, StoreConfig, UpdateHandoffReceipt, VaultConfig,
    VaultStorage, WorkspaceStorage, sanitize_semver_string,
};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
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
        self.state
            .lock()
            .unwrap()
            .events
            .push(format!("wal_truncate:{new_len}"));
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
    fn acquire_exclusive_lock(
        &self,
        path: &Path,
        payload: &[u8],
    ) -> io::Result<Box<dyn LockGuard>> {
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
        assert_eq!(
            tmp.parent(),
            target.parent(),
            "staging file must live in same directory"
        );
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
    fn write_vault_file_atomic(&self, tmp: &Path, target: &Path, data: &[u8]) -> io::Result<()> {
        assert!(
            tmp.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new(".tmp")),
            "vault staging file must live in .scratchpad/.tmp"
        );
        let mut st = self.state.lock().unwrap();
        if st.fail_replace_times > 0 {
            st.fail_replace_times -= 1;
            let code = st.replace_err_code;
            st.events.push(format!("vault_atomic_replace_fail:{code}"));
            return Err(io::Error::from_raw_os_error(code));
        }
        st.events.push("vault_atomic_replace_ok".to_owned());
        drop(st);
        self.inner.write_vault_file_atomic(tmp, target, data)
    }
    fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
        self.state
            .lock()
            .unwrap()
            .events
            .push("snapshot_backup".to_owned());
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
    let replace_idx = events
        .iter()
        .position(|e| e == "atomic_replace_ok")
        .unwrap();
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
        replace_err_code: TEST_RETRYABLE_ERR,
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

    // Inject disk-full error on WAL append
    state.lock().unwrap().fail_wal_write_code = Some(TEST_DISK_FULL_ERR);
    let t0 = Instant::now();
    let err = store.commit("cannot fit").unwrap_err();
    assert!(matches!(err, StorageError::DiskFull { .. }));
    assert!(
        t0.elapsed() < Duration::from_millis(100),
        "disk full must fail fast"
    );

    // Inject I/O device error on WAL append
    state.lock().unwrap().fail_wal_write_code = Some(TEST_IO_DEVICE_ERR);
    let t1 = Instant::now();
    let err2 = store.commit("usb unplugged").unwrap_err();
    assert!(matches!(err2, StorageError::DeviceUnavailable { .. }));
    assert!(
        t1.elapsed() < Duration::from_millis(100),
        "io device error must fail fast"
    );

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
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("scratchpad.corrupt.")
        });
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
        #[cfg(windows)]
        use std::os::windows::fs::OpenOptionsExt;
        let target = dir_bg.join("scratchpad.md");
        while !stop_bg.load(Ordering::Relaxed) {
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true);
            #[cfg(windows)]
            opts.share_mode(1); // FILE_SHARE_READ only — blocks non-POSIX renames & simulates AV scan
            if let Ok(f) = opts.open(&target) {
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
fn urgent_shutdown_flush_and_dynamic_tab_workspace_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let (id1, id2, id3);
    {
        let mut ws = WorkspaceStorage::open(tmp.path()).unwrap();
        let tabs = ws.load_tabs();
        assert_eq!(tabs.len(), 1);
        id1 = tabs[0].0.id.clone();
        let r2 = ws
            .create_tab(Some("Notes".into()), "initial 2", false)
            .unwrap();
        let r3 = ws.create_tab(None, "initial 3", true).unwrap();
        id2 = r2.id;
        id3 = r3.id;
        ws.commit_tab(&id1, "# Tab 1\n- [x] Ship storage").unwrap();
        let all = vec![
            (id1.clone(), "# Tab 1\n- [x] Ship storage".to_owned()),
            (id2.clone(), "urgent tab 2".to_owned()),
            (id3.clone(), "urgent tab 3".to_owned()),
        ];
        let t0 = Instant::now();
        let flushed = ws.flush_all_urgent(&all, &id2, None).unwrap();
        assert_eq!(flushed.len(), 3);
        let elapsed = t0.elapsed();
        let budget = if std::env::var_os("CI").is_some() {
            Duration::from_millis(2000)
        } else {
            Duration::from_millis(300)
        };
        assert!(
            elapsed < budget,
            "urgent shutdown flush exceeded budget: {elapsed:?} >= {budget:?}"
        );
    }
    let mut reopened = WorkspaceStorage::open(tmp.path()).unwrap();
    let loaded = reopened.load_tabs();
    assert_eq!(loaded.len(), 3);
    assert_eq!(reopened.active_tab_id(), id2);
    assert_eq!(loaded[0].1, "# Tab 1\n- [x] Ship storage");
    assert_eq!(loaded[1].0.title.as_deref(), Some("Notes"));
    assert_eq!(loaded[1].1, "urgent tab 2");
    assert_eq!(loaded[2].1, "urgent tab 3");

    // Reorder and rename, then verify persistence.
    reopened
        .reorder_tabs(&[id3.clone(), id1.clone(), id2.clone()], &id1)
        .unwrap();
    reopened.rename_tab(&id3, Some("Renamed".into())).unwrap();
    drop(reopened);

    let mut reopened2 = WorkspaceStorage::open(tmp.path()).unwrap();
    let loaded2 = reopened2.load_tabs();
    assert_eq!(loaded2[0].0.id, id3);
    assert_eq!(loaded2[0].0.title.as_deref(), Some("Renamed"));
    assert_eq!(loaded2[1].0.id, id1);
    assert_eq!(loaded2[2].0.id, id2);
    assert_eq!(reopened2.active_tab_id(), id1);

    // Close down to the last tab and verify closing the last tab creates a fresh replacement.
    reopened2.close_tab(&id1, true).unwrap();
    reopened2.close_tab(&id2, true).unwrap();
    let (active_after_last, repl) = reopened2.close_tab(&id3, true).unwrap();
    let repl = repl.expect("closing last tab must synthesize a replacement");
    assert_eq!(active_after_last, repl.id);
    assert_ne!(repl.id, id3);
    assert_eq!(reopened2.load_tabs().len(), 1);
    assert_eq!(reopened2.load_tabs()[0].1, "");
}

#[test]
fn legacy_5_slot_migration_backs_up_preserves_order_and_wal_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // Seed legacy slot-1..slot-5 files including uncheckpointed WAL on slot-2.
    {
        let mut s1 = DurableDocStore::open_with_config(
            dir,
            "slot-1",
            StoreConfig {
                acquire_instance_lock: false,
                ..Default::default()
            },
        )
        .unwrap();
        s1.commit("alpha note").unwrap();
        s1.checkpoint().unwrap();

        let mut s2 = DurableDocStore::open_with_config(
            dir,
            "slot-2",
            StoreConfig {
                acquire_instance_lock: false,
                checkpoint_every_n_commits: 99,
                ..Default::default()
            },
        )
        .unwrap();
        s2.commit("# Project Beta\n- old checkpoint").unwrap();
        s2.checkpoint().unwrap();
        // Uncheckpointed WAL frame must survive migration byte-for-byte.
        s2.commit("# Project Beta\n- uncheckpointed line 🚀")
            .unwrap();

        for n in 3..=5 {
            let mut empty = DurableDocStore::open_with_config(
                dir,
                format!("slot-{n}"),
                StoreConfig {
                    acquire_instance_lock: false,
                    ..Default::default()
                },
            )
            .unwrap();
            empty.commit("").unwrap();
            empty.checkpoint().unwrap();
        }

        let mut meta = DurableDocStore::open_with_config(
            dir,
            "meta",
            StoreConfig {
                acquire_instance_lock: false,
                ..Default::default()
            },
        )
        .unwrap();
        meta.commit(r#"{"active_slot":1,"pinned":true,"window_width":900.0,"window_height":700.0,"settings":{"theme_id":"paper"}}"#)
            .unwrap();
        meta.checkpoint().unwrap();
    }

    let ws = WorkspaceStorage::open(dir).unwrap();
    let backup = ws
        .last_migration_backup()
        .expect("legacy migration must create backup")
        .to_path_buf();
    assert!(backup.join("backup.done").exists());
    assert!(backup.join("slot-1.md").exists());
    assert!(backup.join("slot-2.wal").exists());
    assert!(backup.join("slot-5.md").exists());

    // Empty slots 3..5 must be pruned from live root; non-empty 1 & 2 preserved in order.
    for n in 1..=5 {
        assert!(
            !dir.join(format!("slot-{n}.md")).exists(),
            "legacy slot-{n}.md should be pruned after backup + commit"
        );
    }
    let tabs = ws.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].0.id, "tab-1");
    assert_eq!(tabs[0].1, "alpha note");
    assert_eq!(tabs[1].0.id, "tab-2");
    assert_eq!(tabs[1].1, "# Project Beta\n- uncheckpointed line 🚀");
    assert_eq!(ws.active_tab_id(), "tab-2");
    assert!(ws.load_metadata().pinned);
    assert_eq!(ws.load_metadata().window_width, 900.0);
    assert_eq!(
        ws.load_metadata().settings.theme_id,
        scratchpad_storage::ThemeId::paper()
    );
    drop(ws);

    // Reopening is idempotent and keeps exact tabs/active tab.
    let reopened = WorkspaceStorage::open(dir).unwrap();
    assert_eq!(reopened.load_tabs().len(), 2);
    assert_eq!(reopened.active_tab_id(), "tab-2");
    assert_eq!(
        reopened.load_tabs()[1].1,
        "# Project Beta\n- uncheckpointed line 🚀"
    );
}

#[test]
fn migration_failure_before_manifest_commit_leaves_legacy_intact_and_recovers() {
    struct FailManifestReplaceFs {
        inner: Arc<dyn FsOps>,
        fail_manifest: AtomicBool,
        fail_backup: AtomicBool,
    }
    impl FsOps for FailManifestReplaceFs {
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
        fn acquire_exclusive_lock(
            &self,
            path: &Path,
            payload: &[u8],
        ) -> io::Result<Box<dyn LockGuard>> {
            self.inner.acquire_exclusive_lock(path, payload)
        }
        fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>> {
            self.inner.open_wal(path)
        }
        fn write_and_atomic_replace(
            &self,
            tmp: &Path,
            target: &Path,
            data: &[u8],
        ) -> io::Result<()> {
            let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "backup.done" && self.fail_backup.load(Ordering::Acquire) {
                return Err(io::Error::from_raw_os_error(TEST_DISK_FULL_ERR));
            }
            if name == "manifest.md" && self.fail_manifest.load(Ordering::Acquire) {
                return Err(io::Error::from_raw_os_error(TEST_DISK_FULL_ERR));
            }
            self.inner.write_and_atomic_replace(tmp, target, data)
        }
        fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
            self.inner.snapshot_backup(src, tmp_link, dst)
        }
        fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
            self.inner.move_replace(src, dst)
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut s2 = DurableDocStore::open_with_config(
        dir,
        "slot-2",
        StoreConfig {
            acquire_instance_lock: false,
            ..Default::default()
        },
    )
    .unwrap();
    s2.commit("precious note").unwrap();
    s2.checkpoint().unwrap();
    drop(s2);

    // 1. Fail backup step: legacy slot-2.md MUST remain untouched.
    let fs_fail_backup = Arc::new(FailManifestReplaceFs {
        inner: real_fs(),
        fail_manifest: AtomicBool::new(false),
        fail_backup: AtomicBool::new(true),
    });
    assert!(WorkspaceStorage::open_with_fs(fs_fail_backup, dir.to_path_buf()).is_err());
    assert!(dir.join("slot-2.md").exists());

    // 2. Backup succeeds, manifest replace fails: legacy slot-2.md MUST still remain untouched.
    let fs_fail_manifest = Arc::new(FailManifestReplaceFs {
        inner: real_fs(),
        fail_manifest: AtomicBool::new(true),
        fail_backup: AtomicBool::new(false),
    });
    assert!(WorkspaceStorage::open_with_fs(fs_fail_manifest, dir.to_path_buf()).is_err());
    assert!(dir.join("slot-2.md").exists());

    // 3. Retry cleanly: migration finishes with zero lost data and prunes legacy file.
    let ws = WorkspaceStorage::open(dir).unwrap();
    let tabs = ws.load_tabs();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].1, "precious note");
    assert!(!dir.join("slot-2.md").exists());
}

#[test]
fn corrupt_manifest_recovers_from_backup_or_discovers_tab_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    {
        let mut ws = WorkspaceStorage::open(dir).unwrap();
        let t1 = ws.load_tabs()[0].0.id.clone();
        ws.commit_tab(&t1, "first body").unwrap();
        let t2 = ws.create_tab(None, "second body", true).unwrap();
        ws.commit_tab(&t2.id, "second body").unwrap();
        ws.checkpoint_all().unwrap();
    }

    // Destroy manifest primary, wal, and backups — orphan tab-*.md recovery must find both tabs!
    for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("manifest.") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    std::fs::write(dir.join("manifest.md"), "{corrupt").unwrap();

    let ws = WorkspaceStorage::open(dir).unwrap();
    let tabs = ws.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].1, "first body");
    assert_eq!(tabs[1].1, "second body");
}

#[test]
fn manifest_loss_with_leftover_legacy_slot_preserves_live_tab_content() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    {
        let mut ws = WorkspaceStorage::open(dir).unwrap();
        let t1 = ws.load_tabs()[0].0.id.clone();
        ws.commit_tab(&t1, "NEW live content").unwrap();
        let t2 = ws.create_tab(None, "tab two live", false).unwrap();
        ws.commit_tab(&t2.id, "tab two live").unwrap();
        ws.checkpoint_all().unwrap();
    }
    // Simulate a stale leftover legacy slot-1.md alongside a destroyed manifest.
    let mut legacy = DurableDocStore::open_with_config(
        dir,
        "slot-1",
        StoreConfig {
            acquire_instance_lock: false,
            ..Default::default()
        },
    )
    .unwrap();
    legacy.commit("STALE legacy content").unwrap();
    legacy.checkpoint().unwrap();
    drop(legacy);
    for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("manifest.") {
            let _ = std::fs::remove_file(entry.path());
        }
    }

    let ws = WorkspaceStorage::open(dir).unwrap();
    let tabs = ws.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].1, "NEW live content");
    assert_eq!(tabs[1].1, "tab two live");
}

#[test]
fn commit_tab_ignores_closed_tab_and_prevents_zombie_resurrection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut ws = WorkspaceStorage::open(dir).unwrap();
    let t2 = ws.create_tab(None, "temporary", false).unwrap();
    ws.close_tab(&t2.id, true).unwrap();
    // Stale detached background commit for closed tab must be ignored.
    let _ = ws.commit_tab(&t2.id, "zombie text").unwrap();
    assert!(!dir.join(format!("{}.wal", t2.id)).exists());
    assert_eq!(ws.load_tabs().len(), 1);
}

#[test]
fn update_handoff_receipt_sanitizes_and_persists() {
    assert_eq!(sanitize_semver_string("v0.4.1"), Some("0.4.1".into()));
    assert_eq!(
        sanitize_semver_string("0.4.1-rc.2"),
        Some("0.4.1-rc.2".into())
    );
    assert_eq!(sanitize_semver_string("0.4.1+sha"), None);
    assert_eq!(sanitize_semver_string("0.4.1\u{202E}"), None);
    assert_eq!(sanitize_semver_string("0.4.1\n"), None);
    assert_eq!(sanitize_semver_string("01.2.3"), None);

    let bad = UpdateHandoffReceipt {
        from_version: "bad".into(),
        target_version: "0.5.0".into(),
        ..Default::default()
    };
    assert!(bad.sanitized().is_none());

    let sanitized = UpdateHandoffReceipt {
        from_version: "0.4.1".into(),
        target_version: "0.5.0".into(),
        staged_filename: Some("CON.exe".into()),
        popup_visible: true,
        settings_open: true,
        settings_section: Some("updates".into()),
        active_tab_id: Some("tab-1".into()),
        cursor_offset: Some(12),
        selection_anchor: Some(4),
        scroll_y: Some(f32::NAN),
    }
    .sanitized()
    .expect("valid versions keep receipt");
    assert_eq!(sanitized.staged_filename, None);
    assert_eq!(sanitized.scroll_y, None);

    let tmp = tempfile::tempdir().unwrap();
    {
        let mut ws = WorkspaceStorage::open(tmp.path()).unwrap();
        let mut meta = AppMetadata {
            last_run_version: Some("0.4.1".into()),
            pending_update_handoff: Some(sanitized.clone()),
            ..Default::default()
        };
        meta.settings.skipped_update_version = Some("0.4.9\u{202E}".into());
        meta.settings.last_seen_manifest_seq = Some(42);
        ws.save_metadata(&meta).unwrap();
    }
    let reopened = WorkspaceStorage::open(tmp.path()).unwrap();
    let loaded = reopened.load_metadata();
    assert_eq!(loaded.last_run_version.as_deref(), Some("0.4.1"));
    assert_eq!(loaded.settings.skipped_update_version, None);
    assert_eq!(loaded.settings.last_seen_manifest_seq, Some(42));
    assert_eq!(loaded.pending_update_handoff, Some(sanitized));
}

#[test]
fn corrupt_meta_json_quarantines_and_recovers_from_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    {
        let mut ws = WorkspaceStorage::open(dir).unwrap();
        let mut m1 = ws.load_metadata();
        m1.last_run_version = Some("0.4.1".into());
        m1.settings.last_seen_manifest_seq = Some(77);
        ws.save_metadata(&m1).unwrap();
        let mut m2 = m1.clone();
        m2.settings.last_seen_manifest_seq = Some(78);
        ws.save_metadata(&m2).unwrap();
    }
    // Overwrite meta.md with a validly framed snapshot containing broken JSON.
    let corrupt_snap = encode_snapshot(999, 1_700_000_000, "{truncated");
    std::fs::write(dir.join("meta.md"), &corrupt_snap).unwrap();
    let _ = std::fs::remove_file(dir.join("meta.wal"));

    let ws = WorkspaceStorage::open(dir).unwrap();
    let recovered = ws.load_metadata();
    assert_eq!(recovered.last_run_version.as_deref(), Some("0.4.1"));
    assert_eq!(recovered.settings.last_seen_manifest_seq, Some(77));
    let quarantined = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("meta.md.corrupt.")
        });
    assert!(quarantined, "corrupt meta.md should be quarantined");
}

#[test]
fn flush_all_urgent_returns_err_when_metadata_replace_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let state = Arc::new(Mutex::new(SpyState::default()));
    let inner: Arc<dyn FsOps> = {
        #[cfg(windows)]
        {
            Arc::new(scratchpad_storage::win_fs::Win32Fs)
        }
        #[cfg(not(windows))]
        {
            Arc::new(scratchpad_storage::fs_ops::posix_fs::PosixFs)
        }
    };
    let spy = Arc::new(SpyFs {
        inner,
        state: state.clone(),
    });
    let mut ws = WorkspaceStorage::open_with_fs(spy, dir.to_path_buf()).unwrap();
    let tab_id = ws.active_tab_id().to_owned();
    ws.commit_tab(&tab_id, "saved tab").unwrap();

    // Fail WAL append on metadata flush after tab is already up-to-date.
    state.lock().unwrap().fail_wal_write_code = Some(TEST_IO_DEVICE_ERR);
    let mut meta = ws.load_metadata();
    meta.last_run_version = Some("0.9.0".into());
    let active_id = ws.active_tab_id().to_owned();
    let res = ws.flush_all_urgent(&[(tab_id, "saved tab".into())], &active_id, Some(&meta));
    assert!(
        res.is_err(),
        "flush_all_urgent must not swallow metadata flush failure"
    );
}

#[test]
fn vault_storage_sharing_violation_preserves_local_wal_and_flushes_when_unlocked() {
    let tmp = tempfile::tempdir().unwrap();
    let state = Arc::new(Mutex::new(SpyState::default()));
    let inner: Arc<dyn FsOps> = {
        #[cfg(windows)]
        {
            Arc::new(scratchpad_storage::win_fs::Win32Fs)
        }
        #[cfg(not(windows))]
        {
            Arc::new(scratchpad_storage::fs_ops::posix_fs::PosixFs)
        }
    };
    let spy = Arc::new(SpyFs {
        inner,
        state: state.clone(),
    });
    let mut cfg = VaultConfig::default();
    cfg.store.normal_retry_budget = Duration::from_millis(60);
    cfg.store.max_retry_attempts = 2;

    let mut vault =
        VaultStorage::open_with_config(spy, tmp.path().to_path_buf(), None, cfg).unwrap();

    // Exhaust retries on vault replace to simulate Dropbox/OneDrive holding a lock on tab-1.md.
    {
        let mut st = state.lock().unwrap();
        st.fail_replace_times = 10;
        st.replace_err_code = TEST_RETRYABLE_ERR;
        st.events.clear();
    }

    let stats = vault.commit_tab("tab-1", "locked vault write").unwrap();
    assert!(!stats.checkpointed);
    assert!(stats.checkpoint_pending);
    assert!(
        std::fs::metadata(tmp.path().join("wal/tab-1.wal"))
            .unwrap()
            .len()
            > 0,
        "local WAL must stay intact until vault replace succeeds"
    );

    // Clear simulated lock and checkpoint: vault replace succeeds strictly before WAL truncate.
    {
        let mut st = state.lock().unwrap();
        st.fail_replace_times = 0;
        st.events.clear();
    }
    vault.checkpoint_all().unwrap();
    assert_eq!(
        std::fs::read_to_string(vault.vault_dir().join("tab-1.md")).unwrap(),
        "locked vault write"
    );
    assert_eq!(
        std::fs::metadata(tmp.path().join("wal/tab-1.wal"))
            .unwrap()
            .len(),
        0
    );
    let events = state.lock().unwrap().events.clone();
    let replace_idx = events
        .iter()
        .position(|e| e == "vault_atomic_replace_ok")
        .expect("vault_atomic_replace_ok event");
    let trunc_idx = events
        .iter()
        .position(|e| e == "wal_truncate:0")
        .expect("wal_truncate event");
    assert!(
        replace_idx < trunc_idx,
        "WAL must truncate strictly after atomic vault replace: {events:?}"
    );
}
