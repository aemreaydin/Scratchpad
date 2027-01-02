use crate::error::{StorageError, StorageResult};
use crate::format::{
    MAX_DOC_BYTES, ParsedSnapshot, canonicalize_lf, decode_wal_stream, encode_snapshot,
    encode_wal_frame, parse_snapshot,
};
use crate::fs_ops::{FsOps, LockGuard, WalHandle};
use rand::Rng;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BACKUP_GENERATIONS: usize = 3;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub checkpoint_every_n_commits: usize,
    pub wal_max_bytes: usize,
    pub normal_retry_budget: Duration,
    pub urgent_retry_budget: Duration,
    pub max_retry_attempts: usize,
    pub acquire_instance_lock: bool,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            checkpoint_every_n_commits: 64,
            wal_max_bytes: 256 * 1024,
            normal_retry_budget: Duration::from_millis(1500),
            urgent_retry_budget: Duration::from_millis(300),
            max_retry_attempts: 12,
            acquire_instance_lock: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub recovered_from_wal: bool,
    pub recovered_from_backup: bool,
    pub adopted_external_markdown: bool,
    pub quarantined_corrupt_files: usize,
    pub truncated_wal_tail: bool,
    pub swept_tmp_files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitStats {
    pub seq: u64,
    pub checkpointed: bool,
    pub checkpoint_pending: bool,
}

/// Crash-safe single-document storage engine backed by framed WAL + atomic NTFS rename + backups.
pub struct DurableDocStore {
    fs: Arc<dyn FsOps>,
    dir: PathBuf,
    stem: String,
    config: StoreConfig,
    _lock: Option<Box<dyn LockGuard>>,
    wal: Box<dyn WalHandle>,
    seq: u64,
    content: String,
    wal_frames_since_checkpoint: usize,
    wal_bytes_since_checkpoint: usize,
    checkpoint_pending: bool,
    tmp_gen: AtomicU64,
    recovery: RecoveryReport,
    on_checkpoint_enter: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl DurableDocStore {
    pub fn open_default(dir: impl AsRef<Path>, stem: impl Into<String>) -> StorageResult<Self> {
        Self::open_with_config(dir, stem, StoreConfig::default())
    }

    pub fn open_with_config(
        dir: impl AsRef<Path>,
        stem: impl Into<String>,
        config: StoreConfig,
    ) -> StorageResult<Self> {
        Self::open_with_fs(
            default_fs_ops(),
            dir.as_ref().to_path_buf(),
            stem.into(),
            config,
        )
    }

    pub fn open_with_fs(
        fs: Arc<dyn FsOps>,
        dir: PathBuf,
        stem: String,
        config: StoreConfig,
    ) -> StorageResult<Self> {
        let lock = ensure_safe_dir_and_lock(&*fs, &dir, config.acquire_instance_lock)?;

        let mut report = RecoveryReport::default();
        let primary_path = dir.join(format!("{stem}.md"));
        let wal_path = dir.join(format!("{stem}.wal"));
        let tmp_prefix = format!("{stem}.md.");

        // 1. Sweep orphaned .tmp files
        if let Ok(entries) = fs.list_dir(&dir) {
            for entry in entries {
                if let Some(name) = entry.file_name().and_then(|n| n.to_str())
                    && (name.starts_with(&tmp_prefix) || name.starts_with(&format!("{stem}.bak.")))
                    && name.ends_with(".tmp")
                {
                    let _ = fs.remove_file(&entry);
                    report.swept_tmp_files += 1;
                }
            }
        }

        // Guard against reparse points on primary and WAL
        for p in [&primary_path, &wal_path] {
            if fs.is_reparse_point(p).map_err(|e| {
                StorageError::classify_io("is_reparse_point", e, Some(p.to_path_buf()))
            })? {
                return Err(StorageError::ReparsePointRejected {
                    path: p.to_path_buf(),
                });
            }
        }

        // 2. Inspect primary & rotating backups
        let mut best_snap: Option<(u64, String, bool)> = None; // (seq, body, is_primary)
        let mut primary_corrupt = false;
        let mut primary_external: Option<String> = None;

        if fs.exists(&primary_path) {
            let bytes = retry_io("read_primary", &config, false, || {
                fs.read_all(&primary_path)
            })?;
            match parse_snapshot(&bytes) {
                ParsedSnapshot::Valid { seq, body, .. } => {
                    best_snap = Some((seq, body, true));
                }
                ParsedSnapshot::ExternalMarkdown { body } => {
                    primary_external = Some(body);
                }
                ParsedSnapshot::Corrupt { .. } => {
                    primary_corrupt = true;
                }
            }
        }

        if let Some((bak_seq, bak_body)) =
            find_best_backup(&*fs, &dir, &stem, Some(&config), |b| Some(b.to_owned()))
            && best_snap
                .as_ref()
                .is_none_or(|(best_seq, _, _)| bak_seq > *best_seq)
        {
            best_snap = Some((bak_seq, bak_body, false));
        }

        // 3. Open & scan WAL
        let mut wal = retry_io("open_wal", &config, false, || fs.open_wal(&wal_path))?;
        let wal_bytes = wal
            .read_all()
            .map_err(|e| StorageError::classify_io("read_wal", e, Some(wal_path.clone())))?;
        let scan = decode_wal_stream(&wal_bytes);
        if scan.valid_end_offset < wal_bytes.len() {
            wal.truncate_and_sync(scan.valid_end_offset as u64)
                .map_err(|e| {
                    StorageError::classify_io("truncate_wal", e, Some(wal_path.clone()))
                })?;
            report.truncated_wal_tail = true;
        }
        let best_wal = scan.frames.last().map(|f| (f.seq, f.body.clone()));

        // 4. Determine winning state
        let mut needs_materialize = false;
        let (winning_seq, winning_content) = match (&best_snap, &best_wal, &primary_external) {
            (Some((s_seq, s_body, is_primary)), Some((w_seq, w_body)), ext_opt) => {
                if ext_opt.is_some() && fs.exists(&primary_path) {
                    let quarantine = dir.join(format!(
                        "{stem}.external.{}.{}.md",
                        now_unix_ms(),
                        std::process::id()
                    ));
                    let _ = fs.move_replace(&primary_path, &quarantine);
                }
                if *w_seq > *s_seq {
                    report.recovered_from_wal = true;
                    needs_materialize = true;
                    (*w_seq, w_body.clone())
                } else {
                    if !*is_primary {
                        report.recovered_from_backup = true;
                        needs_materialize = true;
                    }
                    (*s_seq, s_body.clone())
                }
            }
            (None, Some((w_seq, w_body)), Some(_)) => {
                // External primary conflicts with uncheckpointed WAL: preserve WAL and quarantine external file.
                let quarantine = dir.join(format!("{stem}.external.{}.md", now_unix_ms()));
                let _ = fs.move_replace(&primary_path, &quarantine);
                report.recovered_from_wal = true;
                needs_materialize = true;
                (*w_seq, w_body.clone())
            }
            (None, Some((w_seq, w_body)), None) => {
                report.recovered_from_wal = true;
                needs_materialize = true;
                (*w_seq, w_body.clone())
            }
            (Some((s_seq, s_body, is_primary)), None, None) => {
                if !*is_primary {
                    report.recovered_from_backup = true;
                    needs_materialize = true;
                }
                (*s_seq, s_body.clone())
            }
            (Some((s_seq, _, _)), None, Some(ext_body)) => {
                report.adopted_external_markdown = true;
                needs_materialize = true;
                (*s_seq + 1, ext_body.clone())
            }
            (None, None, Some(ext_body)) => {
                report.adopted_external_markdown = true;
                needs_materialize = true;
                (1, ext_body.clone())
            }
            (None, None, None) => (0, String::new()),
        };

        // 5. Quarantine corrupt primary before overwriting (never silently delete)
        if primary_corrupt && fs.exists(&primary_path) {
            let quarantine = dir.join(format!(
                "{stem}.corrupt.{}.{}.md",
                now_unix_ms(),
                std::process::id()
            ));
            if retry_io("quarantine_corrupt", &config, false, || {
                fs.move_replace(&primary_path, &quarantine)
            })
            .is_ok()
            {
                report.quarantined_corrupt_files += 1;
            }
            needs_materialize = true;
        }

        let wal_len_after = scan.valid_end_offset;
        let mut store = Self {
            fs,
            dir,
            stem,
            config,
            _lock: lock,
            wal,
            seq: winning_seq,
            content: winning_content,
            wal_frames_since_checkpoint: scan.frames.len(),
            wal_bytes_since_checkpoint: wal_len_after,
            checkpoint_pending: false,
            tmp_gen: AtomicU64::new(1),
            recovery: report,
            on_checkpoint_enter: None,
        };

        if needs_materialize && store.seq > 0 {
            let _ = store.checkpoint();
        }

        Ok(store)
    }

    pub fn set_checkpoint_enter_hook(&mut self, hook: Arc<dyn Fn() + Send + Sync>) {
        self.on_checkpoint_enter = Some(hook);
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn recovery_report(&self) -> &RecoveryReport {
        &self.recovery
    }

    pub fn primary_path(&self) -> PathBuf {
        self.dir.join(format!("{}.md", self.stem))
    }

    pub fn wal_path(&self) -> PathBuf {
        self.dir.join(format!("{}.wal", self.stem))
    }

    /// Synchronous urgent flush for `WM_QUERYENDSESSION`/`WM_ENDSESSION` bounded by `urgent_retry_budget`.
    pub fn flush_urgent(&mut self, body: &str) -> StorageResult<CommitStats> {
        self.commit_inner(body, true, None)
    }

    /// Synchronous urgent flush bounded by a caller-shared `deadline` across multiple stores.
    pub fn flush_urgent_until(
        &mut self,
        body: &str,
        deadline: Instant,
    ) -> StorageResult<CommitStats> {
        self.commit_inner(body, true, Some(deadline))
    }

    /// Commits a document update durably to the WAL (`FlushFileBuffers` before returning `Ok`),
    /// triggering an atomic checkpoint when thresholds are reached.
    pub fn commit(&mut self, body: &str) -> StorageResult<CommitStats> {
        self.commit_inner(body, false, None)
    }

    fn commit_inner(
        &mut self,
        body: &str,
        urgent: bool,
        deadline: Option<Instant>,
    ) -> StorageResult<CommitStats> {
        let canonical = canonicalize_lf(body);
        if canonical.len() > MAX_DOC_BYTES {
            return Err(StorageError::DocumentTooLarge {
                max: MAX_DOC_BYTES,
                actual: canonical.len(),
            });
        }
        let next_seq = self.seq + 1;
        let ts = now_unix_ms();
        let frame = encode_wal_frame(next_seq, ts, &canonical).map_err(|actual| {
            StorageError::DocumentTooLarge {
                max: MAX_DOC_BYTES,
                actual,
            }
        })?;

        retry_io_deadline("wal_append", &self.config, urgent, deadline, || {
            self.wal.append_and_sync(&frame)
        })?;

        self.seq = next_seq;
        self.content = canonical;
        self.wal_frames_since_checkpoint += 1;
        self.wal_bytes_since_checkpoint += frame.len();

        let should_checkpoint = !urgent
            && (self.checkpoint_pending
                || self.wal_frames_since_checkpoint >= self.config.checkpoint_every_n_commits
                || self.wal_bytes_since_checkpoint >= self.config.wal_max_bytes);

        let mut checkpointed = false;
        if should_checkpoint {
            match self.checkpoint() {
                Ok(()) => {
                    checkpointed = true;
                    self.checkpoint_pending = false;
                }
                Err(StorageError::LockTimeout { .. }) => {
                    // Edit is already fsynced in WAL; defer checkpoint to next idle tick.
                    self.checkpoint_pending = true;
                }
                Err(e) => return Err(e),
            }
        }

        Ok(CommitStats {
            seq: self.seq,
            checkpointed,
            checkpoint_pending: self.checkpoint_pending,
        })
    }

    /// Materializes verified canonical `stem.md` via atomic NTFS rename, rotates `.bak.1..3`,
    /// and truncates WAL strictly *after* primary rename + flush succeed.
    pub fn checkpoint(&mut self) -> StorageResult<()> {
        if self.seq == 0 && !self.fs.exists(&self.primary_path()) && self.content.is_empty() {
            return Ok(());
        }
        if let Some(ref hook) = self.on_checkpoint_enter {
            hook();
        }

        let snap_bytes = encode_snapshot(self.seq, now_unix_ms(), &self.content);
        let primary = self.primary_path();

        // Rotate backups best-effort before replacing primary
        if self.fs.exists(&primary) {
            self.rotate_backups_best_effort(&primary);
        }

        let pid = std::process::id();
        let fs = self.fs.clone();
        retry_io("checkpoint_replace", &self.config, false, || {
            let generation = self.tmp_gen.fetch_add(1, Ordering::Relaxed);
            let tmp = self
                .dir
                .join(format!("{}.md.{pid}.{generation}.tmp", self.stem));
            fs.write_and_atomic_replace(&tmp, &primary, &snap_bytes)
        })?;

        // Truncate WAL strictly after primary rename + post-rename flush succeeded.
        retry_io("wal_truncate", &self.config, false, || {
            self.wal.truncate_and_sync(0)
        })?;
        self.wal_frames_since_checkpoint = 0;
        self.wal_bytes_since_checkpoint = 0;
        self.checkpoint_pending = false;
        Ok(())
    }

    fn rotate_backups_best_effort(&self, primary: &Path) {
        let pid = std::process::id();
        for generation in (1..BACKUP_GENERATIONS).rev() {
            let src = self.dir.join(format!("{}.md.bak.{generation}", self.stem));
            let dst = self
                .dir
                .join(format!("{}.md.bak.{}", self.stem, generation + 1));
            if self.fs.exists(&src) {
                let _ = self.fs.move_replace(&src, &dst);
            }
        }
        let generation = self.tmp_gen.fetch_add(1, Ordering::Relaxed);
        let tmp_link = self
            .dir
            .join(format!("{}.bak.{pid}.{generation}.tmp", self.stem));
        let bak1 = self.dir.join(format!("{}.md.bak.1", self.stem));
        let _ = self.fs.snapshot_backup(primary, &tmp_link, &bak1);
    }
}

pub(crate) fn retry_io<T, F>(
    op: &'static str,
    config: &StoreConfig,
    urgent: bool,
    f: F,
) -> StorageResult<T>
where
    F: FnMut() -> io::Result<T>,
{
    retry_io_deadline(op, config, urgent, None, f)
}

pub(crate) fn retry_io_deadline<T, F>(
    op: &'static str,
    config: &StoreConfig,
    urgent: bool,
    deadline: Option<Instant>,
    mut f: F,
) -> StorageResult<T>
where
    F: FnMut() -> io::Result<T>,
{
    let budget = if urgent {
        config.urgent_retry_budget
    } else {
        config.normal_retry_budget
    };
    let cap_ms: u64 = if urgent { 50 } else { 250 };
    let started = Instant::now();
    let effective_deadline = deadline.unwrap_or_else(|| started + budget);
    let mut backoff_ms: u64 = 5;
    let mut rng = rand::rng();

    for attempt in 1..=config.max_retry_attempts {
        match f() {
            Ok(v) => return Ok(v),
            Err(err) => {
                if StorageError::is_non_retryable_io(&err) || !StorageError::is_retryable_io(&err) {
                    return Err(StorageError::classify_io(op, err, None));
                }
                let now = Instant::now();
                if attempt == config.max_retry_attempts || now >= effective_deadline {
                    return Err(StorageError::LockTimeout { op, source: err });
                }
                let jitter = rng.random_range(0.75_f64..=1.25_f64);
                let sleep_ms = ((backoff_ms as f64 * jitter).round() as u64).min(cap_ms);
                let remaining = effective_deadline.saturating_duration_since(now);
                let sleep_dur = Duration::from_millis(sleep_ms).min(remaining);
                if !sleep_dur.is_zero() {
                    std::thread::sleep(sleep_dur);
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(cap_ms);
            }
        }
    }
    unreachable!()
}

pub(crate) fn default_fs_ops() -> Arc<dyn FsOps> {
    #[cfg(windows)]
    {
        Arc::new(crate::win_fs::Win32Fs)
    }
    #[cfg(not(windows))]
    {
        Arc::new(crate::fs_ops::posix_fs::PosixFs)
    }
}

pub(crate) fn ensure_safe_dir_and_lock(
    fs: &dyn FsOps,
    dir: &Path,
    acquire_lock: bool,
) -> StorageResult<Option<Box<dyn LockGuard>>> {
    if fs.exists(dir)
        && fs.is_reparse_point(dir).map_err(|e| {
            StorageError::classify_io("is_reparse_point", e, Some(dir.to_path_buf()))
        })?
    {
        return Err(StorageError::ReparsePointRejected {
            path: dir.to_path_buf(),
        });
    }
    fs.ensure_dir(dir)
        .map_err(|e| StorageError::classify_io("ensure_dir", e, Some(dir.to_path_buf())))?;
    if fs
        .is_reparse_point(dir)
        .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(dir.to_path_buf())))?
    {
        return Err(StorageError::ReparsePointRejected {
            path: dir.to_path_buf(),
        });
    }
    if !acquire_lock {
        return Ok(None);
    }
    let lock_path = dir.join("instance.lock");
    if fs
        .is_reparse_point(&lock_path)
        .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(lock_path.clone())))?
    {
        return Err(StorageError::ReparsePointRejected { path: lock_path });
    }
    let payload = format!(
        "{{\"pid\":{},\"started_ms\":{}}}",
        std::process::id(),
        now_unix_ms()
    );
    match fs.acquire_exclusive_lock(&lock_path, payload.as_bytes()) {
        Ok(guard) => Ok(Some(guard)),
        Err(err) if StorageError::is_retryable_io(&err) => {
            let pid = read_lock_pid(fs, &lock_path);
            Err(StorageError::AlreadyLocked { pid })
        }
        Err(err) => Err(StorageError::classify_io(
            "acquire_lock",
            err,
            Some(lock_path),
        )),
    }
}

pub(crate) fn find_best_backup<T>(
    fs: &dyn FsOps,
    dir: &Path,
    stem: &str,
    retry_cfg: Option<&StoreConfig>,
    parse: impl Fn(&str) -> Option<T>,
) -> Option<(u64, T)> {
    let mut best: Option<(u64, T)> = None;
    for generation in 1..=BACKUP_GENERATIONS {
        let bak = dir.join(format!("{stem}.md.bak.{generation}"));
        if !fs.exists(&bak) || matches!(fs.is_reparse_point(&bak), Ok(true)) {
            continue;
        }
        let read_res = match retry_cfg {
            Some(cfg) => retry_io("read_backup", cfg, false, || fs.read_all(&bak)),
            None => fs
                .read_all(&bak)
                .map_err(|e| StorageError::classify_io("read_backup", e, Some(bak.clone()))),
        };
        if let Ok(bytes) = read_res
            && let ParsedSnapshot::Valid { seq, body, .. } = parse_snapshot(&bytes)
            && best.as_ref().is_none_or(|(b_seq, _)| seq > *b_seq)
            && let Some(val) = parse(&body)
        {
            best = Some((seq, val));
        }
    }
    best
}

fn read_lock_pid(fs: &dyn FsOps, lock_path: &Path) -> Option<u32> {
    let bytes = fs.read_all(lock_path).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    val.get("pid")?.as_u64().map(|p| p as u32)
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
