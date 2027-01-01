use crate::sync_watcher::VaultWatcher;
use async_channel::{Receiver, Sender};
use parking_lot::Mutex;
use scratchpad_storage::sync::{
    ActiveDirtyNote, FolderSyncProvider, SyncEngine, SyncEvent, SyncStatus,
};
use scratchpad_storage::{StorageBackend, VaultSwitchMode};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const WATCHER_DEBOUNCE: Duration = Duration::from_millis(300);
const WATCHER_MAX_WAIT: Duration = Duration::from_millis(1000);
const FOCUS_RECONCILE_MIN_INTERVAL: Duration = Duration::from_secs(2);

pub type DirtyNoteSnapshotFn = Arc<dyn Fn() -> Option<ActiveDirtyNote> + Send + Sync>;

enum WorkerMessage {
    NotifyLocalWrite,
    ReconcileNow,
    WatcherDirty,
    SwitchVault {
        target: Option<PathBuf>,
        mode: VaultSwitchMode,
        reply: mpsc::Sender<Result<PathBuf, String>>,
    },
    Shutdown,
}

/// Non-blocking handle used by `ScratchpadView` and `main.rs` to signal the background sync worker.
#[derive(Clone)]
pub struct SyncServiceHandle {
    cmd_tx: mpsc::Sender<WorkerMessage>,
    last_focus_reconcile: Arc<Mutex<Option<Instant>>>,
}

impl SyncServiceHandle {
    /// Records a local vault commit in `SyncLedger` so the subsequent OS watcher echo is suppressed.
    pub fn notify_local_write(&self) {
        let _ = self.cmd_tx.send(WorkerMessage::NotifyLocalWrite);
    }

    /// Triggers an immediate reconciliation (used on explicit "Sync now" or wake).
    pub fn reconcile_now(&self) {
        let _ = self.cmd_tx.send(WorkerMessage::ReconcileNow);
    }

    /// Rate-limited reconciliation triggered on popup show/focus (at most once every 2s).
    pub fn reconcile_on_focus(&self) {
        let mut last = self.last_focus_reconcile.lock();
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < FOCUS_RECONCILE_MIN_INTERVAL) {
            return;
        }
        *last = Some(now);
        drop(last);
        let _ = self.cmd_tx.send(WorkerMessage::ReconcileNow);
    }

    /// Switches the active vault folder safely on the background worker and retargets the watcher.
    pub fn switch_vault(
        &self,
        target: Option<PathBuf>,
        mode: VaultSwitchMode,
    ) -> Result<PathBuf, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerMessage::SwitchVault {
                target,
                mode,
                reply: reply_tx,
            })
            .map_err(|_| "sync worker is not running".to_owned())?;
        reply_rx
            .recv()
            .map_err(|_| "sync worker exited before replying".to_owned())?
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(WorkerMessage::Shutdown);
    }
}

pub struct SyncService {
    handle: SyncServiceHandle,
    event_rx: Receiver<SyncEvent>,
    thread: Option<JoinHandle<()>>,
}

impl SyncService {
    /// Starts the dedicated idle-sleeping sync worker thread + `VaultWatcher` for `storage`.
    /// Returns `None` if `storage` is not backed by `VaultStorage` (e.g. legacy mock in tests).
    pub fn start(
        storage: Arc<Mutex<Box<dyn StorageBackend>>>,
        dirty_snapshot: DirtyNoteSnapshotFn,
    ) -> Option<Self> {
        let initial_vault_dir = {
            let guard = storage.lock();
            guard.as_vault().map(|v| v.vault_dir().to_path_buf())
        }?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMessage>();
        let (event_tx, event_rx) = async_channel::bounded::<SyncEvent>(64);

        let handle = SyncServiceHandle {
            cmd_tx: cmd_tx.clone(),
            last_focus_reconcile: Arc::new(Mutex::new(None)),
        };

        let thread = std::thread::Builder::new()
            .name("ScratchpadSyncWorker".to_owned())
            .spawn(move || {
                run_sync_worker(
                    storage,
                    initial_vault_dir,
                    dirty_snapshot,
                    cmd_tx,
                    cmd_rx,
                    event_tx,
                );
            })
            .ok()?;

        Some(Self {
            handle,
            event_rx,
            thread: Some(thread),
        })
    }

    pub fn handle(&self) -> SyncServiceHandle {
        self.handle.clone()
    }

    pub fn event_receiver(&self) -> Receiver<SyncEvent> {
        self.event_rx.clone()
    }
}

impl Drop for SyncService {
    fn drop(&mut self) {
        self.handle.shutdown();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn spawn_watcher_bridge(cmd_tx: mpsc::Sender<WorkerMessage>) -> mpsc::Sender<()> {
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let _ = std::thread::Builder::new()
        .name("ScratchpadWatcherBridge".to_owned())
        .spawn(move || {
            while wake_rx.recv().is_ok() {
                if cmd_tx.send(WorkerMessage::WatcherDirty).is_err() {
                    break;
                }
            }
        });
    wake_tx
}

fn run_sync_worker(
    storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    initial_vault_dir: PathBuf,
    dirty_snapshot: DirtyNoteSnapshotFn,
    cmd_tx: mpsc::Sender<WorkerMessage>,
    cmd_rx: mpsc::Receiver<WorkerMessage>,
    event_tx: Sender<SyncEvent>,
) {
    let mut engine = {
        let guard = storage.lock();
        let Some(vault) = guard.as_vault() else {
            return;
        };
        match SyncEngine::open(vault) {
            Ok(e) => e,
            Err(err) => {
                let _ =
                    event_tx.try_send(SyncEvent::StatusChanged(SyncStatus::Error(err.to_string())));
                return;
            }
        }
    };

    let wake_tx = spawn_watcher_bridge(cmd_tx.clone());
    let mut watcher = VaultWatcher::start(&initial_vault_dir, wake_tx.clone()).ok();

    // Run an initial startup reconcile (handles any startup WAL divergences or offline changes).
    run_reconcile_pass(&storage, &mut engine, &dirty_snapshot, &event_tx);

    let mut debounce_deadline: Option<Instant> = None;
    let mut debounce_first: Option<Instant> = None;

    loop {
        let msg = match debounce_deadline {
            Some(deadline) => {
                let now = Instant::now();
                let wait = deadline.saturating_duration_since(now);
                match cmd_rx.recv_timeout(wait) {
                    Ok(m) => Some(m),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match cmd_rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };

        match msg {
            Some(WorkerMessage::Shutdown) => break,
            Some(WorkerMessage::NotifyLocalWrite) => {
                let guard = storage.lock();
                if let Some(vault) = guard.as_vault() {
                    let _ = engine.record_local_vault_state(vault);
                }
            }
            Some(WorkerMessage::WatcherDirty) => {
                let now = Instant::now();
                let first = *debounce_first.get_or_insert(now);
                let sliding = now + WATCHER_DEBOUNCE;
                let capped = first + WATCHER_MAX_WAIT;
                debounce_deadline = Some(sliding.min(capped));
            }
            Some(WorkerMessage::ReconcileNow) => {
                debounce_deadline = None;
                debounce_first = None;
                run_reconcile_pass(&storage, &mut engine, &dirty_snapshot, &event_tx);
            }
            Some(WorkerMessage::SwitchVault {
                target,
                mode,
                reply,
            }) => {
                debounce_deadline = None;
                debounce_first = None;
                let res = {
                    let mut guard = storage.lock();
                    if let Some(vault) = guard.as_vault_mut() {
                        match vault.switch_vault(target, mode) {
                            Ok(()) => {
                                let _ = engine.reset_for_vault(vault);
                                Ok(vault.vault_dir().to_path_buf())
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    } else {
                        Err("vault storage is not active".to_owned())
                    }
                };
                if let Ok(ref new_dir) = res {
                    match watcher.as_mut() {
                        Some(w) => {
                            let _ = w.retarget(new_dir, wake_tx.clone());
                        }
                        None => {
                            watcher = VaultWatcher::start(new_dir, wake_tx.clone()).ok();
                        }
                    }
                }
                let _ = reply.send(res);
                run_reconcile_pass(&storage, &mut engine, &dirty_snapshot, &event_tx);
            }
            None => {
                // Debounce window elapsed: run a single coalesced reconciliation pass.
                debounce_deadline = None;
                debounce_first = None;
                run_reconcile_pass(&storage, &mut engine, &dirty_snapshot, &event_tx);
            }
        }
    }
}

fn run_reconcile_pass(
    storage: &Arc<Mutex<Box<dyn StorageBackend>>>,
    engine: &mut SyncEngine,
    dirty_snapshot: &DirtyNoteSnapshotFn,
    event_tx: &Sender<SyncEvent>,
) {
    let active_dirty = dirty_snapshot();
    let result = {
        let mut guard = storage.lock();
        let Some(vault) = guard.as_vault_mut() else {
            return;
        };
        let provider = FolderSyncProvider::new(
            vault.fs_ops(),
            vault.vault_dir().to_path_buf(),
            vault.is_custom_vault(),
            vault.store_config().clone(),
        );
        engine.reconcile(vault, &provider, active_dirty.as_ref())
    };

    match result {
        Ok(events) => {
            for ev in events {
                let _ = event_tx.try_send(ev);
            }
        }
        Err(err) => {
            let _ = event_tx.try_send(SyncEvent::StatusChanged(SyncStatus::Error(err.to_string())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchpad_storage::VaultStorage;
    use tempfile::TempDir;

    #[test]
    fn external_vault_edit_triggers_debounced_reload_and_suppresses_self_writes() {
        let tmp = TempDir::new().unwrap();
        let vault = VaultStorage::open(tmp.path()).unwrap();
        let vault_dir = vault.vault_dir().to_path_buf();
        let storage: Arc<Mutex<Box<dyn StorageBackend>>> = Arc::new(Mutex::new(Box::new(vault)));
        let dirty: DirtyNoteSnapshotFn = Arc::new(|| None);

        let svc = SyncService::start(storage.clone(), dirty).expect("start sync service");
        let rx = svc.event_receiver();

        // Drain initial startup StatusChanged(Idle).
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(SyncEvent::StatusChanged(SyncStatus::Idle)) = rx.try_recv() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Local commit + notify_local_write must NOT produce a TabReloaded echo.
        {
            let mut guard = storage.lock();
            guard.commit_tab("tab-1", "written locally").unwrap();
        }
        svc.handle().notify_local_write();
        std::thread::sleep(Duration::from_millis(500));
        while let Ok(ev) = rx.try_recv() {
            assert!(
                !matches!(ev, SyncEvent::TabReloaded { .. }),
                "self-write should not trigger TabReloaded: {ev:?}"
            );
        }

        // External edit to tab-1.md should trigger Watcher -> debounce -> TabReloaded within < 2s.
        std::fs::write(vault_dir.join("tab-1.md"), "edited externally by dropbox").unwrap();

        let mut got_reload = false;
        let wait_until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < wait_until {
            if let Ok(ev) = rx.try_recv()
                && matches!(
                    ev,
                    SyncEvent::TabReloaded { ref tab_id, ref markdown, .. }
                        if tab_id == "tab-1" && markdown == "edited externally by dropbox"
                )
            {
                got_reload = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            got_reload,
            "expected live TabReloaded event after external .md edit"
        );
    }
}
