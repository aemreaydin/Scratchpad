#![cfg(windows)]

use rand::Rng;
use rand::SeedableRng;
use rand::rngs::StdRng;
use scratchpad_storage::format::{ParsedSnapshot, parse_snapshot};
use scratchpad_storage::{DurableDocStore, StoreConfig};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{INFINITE, TerminateProcess, WaitForSingleObject};

const ACK_MAGIC: [u8; 4] = *b"SACK";
const ACK_RECORD_SIZE: usize = 20;
const PHASE_COMMIT_ACK: u8 = 1;
const PHASE_CHECKPOINT_ENTER: u8 = 2;

/// Deterministic document oracle shared between parent verifier and killed child worker.
fn expected_doc(iter_seed: u64, seq: u64) -> String {
    if seq == 0 {
        return String::new();
    }
    let mut rng = StdRng::seed_from_u64(iter_seed ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mode = rng.random_range(0u8..5);
    match mode {
        0 => format!("# Draft {seq}\n- [ ] task {seq} café 🚀"),
        1 => {
            // 8 KiB paste burst
            let mut s = format!("burst-{seq}:");
            for i in 0..256 {
                s.push_str(&format!(" word{i}_日本語"));
            }
            s
        }
        2 => String::new(), // empty clear
        3 => format!("line1\nline2\nseq={seq}\n**bold** and `code`"),
        _ => format!("quick note #{seq} — {}", rng.random::<u64>()),
    }
}

fn qpc() -> i64 {
    let mut v = 0i64;
    unsafe { QueryPerformanceCounter(&mut v).unwrap() };
    v
}

fn qpf() -> i64 {
    let mut f = 0i64;
    unsafe { QueryPerformanceFrequency(&mut f).unwrap() };
    f
}

fn spin_wait_us(us: u64) {
    let freq = qpf() as u64;
    let ticks = (freq * us) / 1_000_000;
    let start = qpc() as u64;
    while (qpc() as u64).saturating_sub(start) < ticks {
        std::hint::spin_loop();
    }
}

fn emit_ack(stderr: &mut std::io::StderrLock<'_>, seq: u64, phase: u8, body: &str) {
    let crc = crc32c::crc32c(body.as_bytes());
    let mut rec = [0u8; ACK_RECORD_SIZE];
    rec[0..4].copy_from_slice(&ACK_MAGIC);
    rec[4..12].copy_from_slice(&seq.to_le_bytes());
    rec[12] = phase;
    rec[13..17].copy_from_slice(&crc.to_le_bytes());
    let _ = stderr.write_all(&rec);
    let _ = stderr.flush();
}

/// Worker entrypoint invoked by the parent test via self-re-exec.
#[test]
#[ignore]
fn __crash_worker() {
    let dir = PathBuf::from(std::env::var("SP_CRASH_DIR").expect("SP_CRASH_DIR missing"));
    let iter_seed: u64 = std::env::var("SP_CRASH_SEED")
        .expect("SP_CRASH_SEED missing")
        .parse()
        .unwrap();

    let cfg = StoreConfig {
        checkpoint_every_n_commits: 4,
        wal_max_bytes: 16 * 1024,
        ..StoreConfig::default()
    };
    let mut store = DurableDocStore::open_with_config(&dir, "scratchpad", cfg).unwrap();

    let current_seq = Arc::new(AtomicU64::new(store.seq()));
    let seq_for_hook = current_seq.clone();
    store.set_checkpoint_enter_hook(Arc::new(move || {
        let mut err = std::io::stderr().lock();
        emit_ack(
            &mut err,
            seq_for_hook.load(Ordering::Relaxed),
            PHASE_CHECKPOINT_ENTER,
            "",
        );
    }));

    let mut err = std::io::stderr().lock();
    // Signal ready with baseline seq
    emit_ack(&mut err, store.seq(), PHASE_COMMIT_ACK, store.content());

    loop {
        let next_seq = store.seq() + 1;
        let doc = expected_doc(iter_seed, next_seq);
        let stats = store.commit(&doc).unwrap();
        assert_eq!(stats.seq, next_seq);
        current_seq.store(next_seq, Ordering::Relaxed);
        emit_ack(&mut err, next_seq, PHASE_COMMIT_ACK, &doc);
    }
}

/// 100-iteration TerminateProcess hard-kill crash harness:
/// 10 persistent directories x 10 consecutive hard-kills each (compounded recovery),
/// mixing tight sub-ms kills, medium burst kills, checkpoint-targeted kills, and AV locker antagonism.
#[test]
fn hard_kill_100_iterations_zero_data_loss() {
    let exe = std::env::current_exe().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(0x5C8A_7C4D_2026);

    for dir_idx in 0..10usize {
        let dir = root.path().join(format!("slot_dir_{dir_idx}"));
        std::fs::create_dir_all(&dir).unwrap();
        let iter_seed = 0x1000_0000_u64 + (dir_idx as u64) * 97;

        for kill_idx in 0..10usize {
            let global_iter = dir_idx * 10 + kill_idx;
            let pre_seq = {
                let s = DurableDocStore::open_default(&dir, "scratchpad").unwrap();
                s.seq()
            };

            // Antagonist AV/Indexer thread on 50% of iterations
            let stop_antagonist = Arc::new(AtomicBool::new(false));
            let antagonist_handle = if global_iter % 2 == 0 {
                let stop_bg = stop_antagonist.clone();
                let dir_bg = dir.clone();
                Some(std::thread::spawn(move || {
                    let target = dir_bg.join("scratchpad.md");
                    let mut n = 0usize;
                    while !stop_bg.load(Ordering::Relaxed) {
                        n += 1;
                        let share = if n.is_multiple_of(10) { 1 } else { 7 }; // 1 = FILE_SHARE_READ, 7 = R|W|D
                        if let Ok(f) = std::fs::OpenOptions::new()
                            .read(true)
                            .share_mode(share)
                            .open(&target)
                        {
                            if share == 1 {
                                std::thread::sleep(Duration::from_millis(2));
                            }
                            drop(f);
                        }
                        std::thread::sleep(Duration::from_micros(500));
                    }
                }))
            } else {
                None
            };

            let mut child = Command::new(&exe)
                .args(["--ignored", "--exact", "__crash_worker", "--nocapture"])
                .env("SP_CRASH_DIR", &dir)
                .env("SP_CRASH_SEED", iter_seed.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("failed to spawn crash worker");

            let mut child_stderr = child.stderr.take().unwrap();
            let last_acked_seq = Arc::new(AtomicU64::new(pre_seq));
            let last_phase = Arc::new(AtomicU8::new(0));
            let checkpoint_seen = Arc::new(AtomicBool::new(false));

            let ack_seq_bg = last_acked_seq.clone();
            let phase_bg = last_phase.clone();
            let cp_bg = checkpoint_seen.clone();
            let reader = std::thread::spawn(move || {
                let mut buf = [0u8; ACK_RECORD_SIZE];
                while child_stderr.read_exact(&mut buf).is_ok() {
                    if buf[0..4] != ACK_MAGIC {
                        continue;
                    }
                    let seq = u64::from_le_bytes(buf[4..12].try_into().unwrap());
                    let phase = buf[12];
                    phase_bg.store(phase, Ordering::Release);
                    if phase == PHASE_COMMIT_ACK {
                        ack_seq_bg.store(seq, Ordering::Release);
                    } else if phase == PHASE_CHECKPOINT_ENTER {
                        cp_bg.store(true, Ordering::Release);
                    }
                }
            });

            // 40 tight sub-ms, 40 medium burst, 20 checkpoint-targeted kills
            let bucket = global_iter % 10;
            let target_delta = rng.random_range(1u64..=8);
            let target_seq = pre_seq + target_delta;

            if bucket < 2 {
                // Checkpoint-targeted (20%)
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while !checkpoint_seen.load(Ordering::Acquire)
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_micros(200));
                }
                let us = rng.random_range(0u64..=1_500);
                spin_wait_us(us);
            } else if bucket < 6 {
                // Tight sub-ms (40%)
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while last_acked_seq.load(Ordering::Acquire) < target_seq
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_micros(200));
                }
                let us = rng.random_range(50u64..=2_000);
                spin_wait_us(us);
            } else {
                // Medium burst (40%)
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while last_acked_seq.load(Ordering::Acquire) < target_seq
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_micros(500));
                }
                let us = rng.random_range(2_000u64..=15_000);
                std::thread::sleep(Duration::from_micros(us));
            }

            // Hard kill child process immediately
            let raw_handle = HANDLE(child.as_raw_handle());
            unsafe {
                let _ = TerminateProcess(raw_handle, 0xDEAD);
                let _ = WaitForSingleObject(raw_handle, INFINITE);
            }
            let _ = child.wait();
            reader.join().unwrap();

            stop_antagonist.store(true, Ordering::Relaxed);
            if let Some(h) = antagonist_handle {
                h.join().unwrap();
            }

            let acked = last_acked_seq.load(Ordering::Acquire);

            // Post-kill verification assertions
            let mut recovered = DurableDocStore::open_default(&dir, "scratchpad")
                .unwrap_or_else(|e| panic!("iter {global_iter} failed to reopen: {e}"));
            let rec_seq = recovered.seq();

            assert!(
                rec_seq >= acked,
                "iter {global_iter}: DATA LOSS! recovered seq={rec_seq} < acked={acked}"
            );
            assert!(
                rec_seq <= acked + 1,
                "iter {global_iter}: phantom seq={rec_seq} > acked+1={}",
                acked + 1
            );

            let expected = expected_doc(iter_seed, rec_seq);
            assert_eq!(
                recovered.content(),
                expected,
                "iter {global_iter}: content corruption at seq={rec_seq}"
            );

            // Verify primary snapshot on disk has valid CRC32C when present
            let primary = dir.join("scratchpad.md");
            if primary.exists() {
                let bytes = std::fs::read(&primary).unwrap();
                match parse_snapshot(&bytes) {
                    ParsedSnapshot::Valid { seq, body, .. } => {
                        assert_eq!(seq, rec_seq);
                        assert_eq!(body, expected);
                    }
                    other => panic!("iter {global_iter}: invalid on-disk primary: {other:?}"),
                }
            }

            // Verify zero leftover .tmp or .corrupt files
            for entry in std::fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                assert!(
                    !name.ends_with(".tmp"),
                    "iter {global_iter}: leftover tmp {name}"
                );
                assert!(
                    !name.starts_with("scratchpad.corrupt."),
                    "iter {global_iter}: unexpected quarantine {name}"
                );
            }

            // Continuity verification: commit next deterministic oracle doc and reopen
            let verify_seq = rec_seq + 1;
            let verify_doc = expected_doc(iter_seed, verify_seq);
            recovered.commit(&verify_doc).unwrap();
            drop(recovered);
            let check = DurableDocStore::open_default(&dir, "scratchpad").unwrap();
            assert_eq!(check.seq(), verify_seq);
            assert_eq!(check.content(), verify_doc);
        }
    }
}

#[test]
#[ignore]
fn __migration_crash_worker() {
    let dir = PathBuf::from(std::env::var("SP_MIGRATE_DIR").expect("SP_MIGRATE_DIR missing"));
    let _ = scratchpad_storage::WorkspaceStorage::open(&dir);
}

#[test]
fn hard_kill_during_legacy_migration_never_loses_data() {
    use scratchpad_storage::{StorageBackend, WorkspaceStorage};

    let exe = std::env::current_exe().unwrap();
    let root = tempfile::tempdir().unwrap();
    let payload_a = "# Alpha Project\n- [x] keep every byte\n- café 日本語 🚀";
    let payload_b = "beta uncheckpointed wal payload";

    for i in 0..12usize {
        let dir = root.path().join(format!("mig_{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut s1 = DurableDocStore::open_with_config(
                &dir,
                "slot-1",
                StoreConfig {
                    acquire_instance_lock: false,
                    ..Default::default()
                },
            )
            .unwrap();
            s1.commit(payload_a).unwrap();
            s1.checkpoint().unwrap();

            let mut s2 = DurableDocStore::open_with_config(
                &dir,
                "slot-2",
                StoreConfig {
                    acquire_instance_lock: false,
                    checkpoint_every_n_commits: 99,
                    ..Default::default()
                },
            )
            .unwrap();
            s2.commit(payload_b).unwrap();

            for n in 3..=5 {
                let mut e = DurableDocStore::open_with_config(
                    &dir,
                    format!("slot-{n}"),
                    StoreConfig {
                        acquire_instance_lock: false,
                        ..Default::default()
                    },
                )
                .unwrap();
                e.commit("").unwrap();
                e.checkpoint().unwrap();
            }
        }

        let mut child = Command::new(&exe)
            .args([
                "--ignored",
                "--exact",
                "__migration_crash_worker",
                "--nocapture",
            ])
            .env("SP_MIGRATE_DIR", &dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn migration worker");

        spin_wait_us((i as u64) * 350 + 50);
        let raw_handle = HANDLE(child.as_raw_handle());
        unsafe {
            let _ = TerminateProcess(raw_handle, 0xDEAD);
            let _ = WaitForSingleObject(raw_handle, INFINITE);
        }
        let _ = child.wait();

        let ws = WorkspaceStorage::open(&dir)
            .unwrap_or_else(|e| panic!("iter {i} reopen after migration kill failed: {e}"));
        let tabs = ws.load_tabs();
        assert_eq!(tabs.len(), 2, "iter {i}: expected 2 surviving tabs");
        assert_eq!(tabs[0].1, payload_a, "iter {i}: payload_a lost");
        assert_eq!(tabs[1].1, payload_b, "iter {i}: payload_b lost");
        for n in 1..=5 {
            assert!(
                !dir.join(format!("slot-{n}.md")).exists(),
                "iter {i}: leftover slot-{n}.md"
            );
        }
    }
}
