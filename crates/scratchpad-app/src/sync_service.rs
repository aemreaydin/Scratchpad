use crate::sync_watcher::VaultWatcher;
use async_channel::{Receiver, Sender};
use parking_lot::Mutex;
use scratchpad_storage::sync::{
    ActiveDirtyNote, FolderSyncProvider, SyncEngine, SyncEvent, SyncProviderKind, SyncStatus,
};
use scratchpad_storage::{StorageBackend, VaultSwitchMode};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WATCHER_DEBOUNCE: Duration = Duration::from_millis(300);
const WATCHER_MAX_WAIT: Duration = Duration::from_millis(1000);
const FOCUS_RECONCILE_MIN_INTERVAL: Duration = Duration::from_secs(2);

pub type DirtyNoteSnapshotFn = Arc<dyn Fn() -> Option<ActiveDirtyNote> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictSummary {
    pub conflict_tab_id: String,
    pub original_tab_id: Option<String>,
    pub conflict_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncUiSnapshot {
    pub vault_dir: PathBuf,
    pub is_custom_vault: bool,
    pub provider_kind: SyncProviderKind,
    pub status: SyncStatus,
    pub last_synced_unix: Option<i64>,
    pub unresolved_conflicts: Vec<ConflictSummary>,
}

impl SyncUiSnapshot {
    pub fn local_default(vault_dir: PathBuf) -> Self {
        Self {
            vault_dir,
            is_custom_vault: false,
            provider_kind: SyncProviderKind::LocalOnly,
            status: SyncStatus::Idle,
            last_synced_unix: None,
            unresolved_conflicts: Vec::new(),
        }
    }
}

pub trait SyncUiController: Send + Sync {
    fn snapshot(&self) -> SyncUiSnapshot;

    /// Returns `true` when the live implementation should open GPUI's async `prompt_for_paths`
    /// folder dialog instead of calling `pick_folder()` synchronously.
    fn uses_native_async_picker(&self) -> bool {
        false
    }

    /// Deterministic synchronous folder picker hook (used by Tier 1 headless E2E mocks).
    fn pick_folder(&self) -> Option<PathBuf> {
        None
    }

    fn target_has_existing_content(&self, target: &Path) -> bool;

    fn switch_vault(
        &self,
        target: PathBuf,
        mode: VaultSwitchMode,
    ) -> Result<SyncUiSnapshot, String>;

    fn reset_to_default_vault(&self, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String>;

    fn trigger_reconcile(&self);

    fn reveal_vault_folder(&self) -> bool;
}

/// Code-only Phase 2 extension slot for Paid Hosted Sync inside `SettingsSection::Sync`.
/// Unpopulated (`None`) in Phase 1 so zero "Coming soon" or marketing UI is rendered.
pub trait HostedSyncUiController: Send + Sync {
    fn account_email(&self) -> Option<String>;
    fn plan_label(&self) -> String;
    fn is_signed_in(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct SyncRuntimeState {
    pub status: SyncStatus,
    pub last_synced_unix: Option<i64>,
}

impl Default for SyncRuntimeState {
    fn default() -> Self {
        Self {
            status: SyncStatus::Idle,
            last_synced_unix: None,
        }
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub struct LiveSyncUiController {
    storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    sync_handle: Option<SyncServiceHandle>,
    runtime_state: Arc<Mutex<SyncRuntimeState>>,
}

impl LiveSyncUiController {
    pub fn new(
        storage: Arc<Mutex<Box<dyn StorageBackend>>>,
        sync_handle: Option<SyncServiceHandle>,
        runtime_state: Arc<Mutex<SyncRuntimeState>>,
    ) -> Self {
        Self {
            storage,
            sync_handle,
            runtime_state,
        }
    }
}

impl SyncUiController for LiveSyncUiController {
    fn snapshot(&self) -> SyncUiSnapshot {
        let rt = self.runtime_state.lock().clone();
        let guard = self.storage.lock();
        if let Some(vault) = guard.as_vault() {
            let is_custom = vault.is_custom_vault();
            let conflicts: Vec<ConflictSummary> = vault
                .list_conflict_tabs()
                .into_iter()
                .map(
                    |(conflict_tab_id, original_tab_id, conflict_file)| ConflictSummary {
                        conflict_tab_id,
                        original_tab_id,
                        conflict_file,
                    },
                )
                .collect();
            let status = match rt.status {
                SyncStatus::Idle if !conflicts.is_empty() => {
                    SyncStatus::ConflictCount(conflicts.len())
                }
                SyncStatus::ConflictCount(_) if conflicts.is_empty() => SyncStatus::Idle,
                other => other,
            };
            SyncUiSnapshot {
                vault_dir: vault.vault_dir().to_path_buf(),
                is_custom_vault: is_custom,
                provider_kind: if is_custom {
                    SyncProviderKind::FolderByo
                } else {
                    SyncProviderKind::LocalOnly
                },
                status,
                last_synced_unix: rt.last_synced_unix,
                unresolved_conflicts: conflicts,
            }
        } else {
            SyncUiSnapshot::local_default(PathBuf::new())
        }
    }

    fn uses_native_async_picker(&self) -> bool {
        true
    }

    fn target_has_existing_content(&self, target: &Path) -> bool {
        let guard = self.storage.lock();
        guard
            .as_vault()
            .is_some_and(|v| v.target_folder_has_existing_content(target))
    }

    fn switch_vault(
        &self,
        target: PathBuf,
        mode: VaultSwitchMode,
    ) -> Result<SyncUiSnapshot, String> {
        if let Some(ref handle) = self.sync_handle {
            handle.switch_vault(Some(target), mode)?;
            Ok(self.snapshot())
        } else {
            let mut guard = self.storage.lock();
            let vault = guard
                .as_vault_mut()
                .ok_or_else(|| "vault storage is not active".to_owned())?;
            vault
                .switch_vault(Some(target), mode)
                .map_err(|e| e.to_string())?;
            drop(guard);
            Ok(self.snapshot())
        }
    }

    fn reset_to_default_vault(&self, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String> {
        if let Some(ref handle) = self.sync_handle {
            handle.switch_vault(None, mode)?;
            Ok(self.snapshot())
        } else {
            let mut guard = self.storage.lock();
            let vault = guard
                .as_vault_mut()
                .ok_or_else(|| "vault storage is not active".to_owned())?;
            vault.switch_vault(None, mode).map_err(|e| e.to_string())?;
            drop(guard);
            Ok(self.snapshot())
        }
    }

    fn trigger_reconcile(&self) {
        if let Some(ref handle) = self.sync_handle {
            handle.reconcile_now();
        }
    }

    fn reveal_vault_folder(&self) -> bool {
        let dir = self.snapshot().vault_dir;
        scratchpad_platform::reveal_path_in_file_manager(&dir)
    }
}

/// Default no-op controller for headless tests that do not exercise Sync UI.
pub struct NoopSyncUiController {
    vault_dir: PathBuf,
}

impl NoopSyncUiController {
    pub fn new(vault_dir: PathBuf) -> Self {
        Self { vault_dir }
    }
}

impl SyncUiController for NoopSyncUiController {
    fn snapshot(&self) -> SyncUiSnapshot {
        SyncUiSnapshot::local_default(self.vault_dir.clone())
    }

    fn target_has_existing_content(&self, _target: &Path) -> bool {
        false
    }

    fn switch_vault(
        &self,
        _target: PathBuf,
        _mode: VaultSwitchMode,
    ) -> Result<SyncUiSnapshot, String> {
        Ok(self.snapshot())
    }

    fn reset_to_default_vault(&self, _mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String> {
        Ok(self.snapshot())
    }

    fn trigger_reconcile(&self) {}

    fn reveal_vault_folder(&self) -> bool {
        false
    }
}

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
    runtime_state: Arc<Mutex<SyncRuntimeState>>,
    thread: Option<JoinHandle<()>>,
}

impl SyncService {
    /// Starts the dedicated idle-sleeping sync worker thread + `VaultWatcher` for `storage`.
    /// Returns `None` if `storage` is not backed by `VaultStorage` (e.g. legacy mock in tests).
    pub fn start(
        storage: Arc<Mutex<Box<dyn StorageBackend>>>,
        dirty_snapshot: DirtyNoteSnapshotFn,
    ) -> Option<Self> {
        Self::start_with_runtime_state(
            storage,
            dirty_snapshot,
            Arc::new(Mutex::new(SyncRuntimeState::default())),
        )
    }

    /// Starts the sync worker thread using a caller-owned `SyncRuntimeState` handle.
    pub fn start_with_runtime_state(
        storage: Arc<Mutex<Box<dyn StorageBackend>>>,
        dirty_snapshot: DirtyNoteSnapshotFn,
        runtime_state: Arc<Mutex<SyncRuntimeState>>,
    ) -> Option<Self> {
        let initial_vault_dir = {
            let guard = storage.lock();
            guard.as_vault().map(|v| v.vault_dir().to_path_buf())
        }?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMessage>();
        let (event_tx, event_rx) = async_channel::bounded::<SyncEvent>(64);
        let rt_worker = runtime_state.clone();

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
                    rt_worker,
                );
            })
            .ok()?;

        Some(Self {
            handle,
            event_rx,
            runtime_state,
            thread: Some(thread),
        })
    }

    pub fn handle(&self) -> SyncServiceHandle {
        self.handle.clone()
    }

    pub fn event_receiver(&self) -> Receiver<SyncEvent> {
        self.event_rx.clone()
    }

    pub fn runtime_state(&self) -> Arc<Mutex<SyncRuntimeState>> {
        self.runtime_state.clone()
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
    runtime_state: Arc<Mutex<SyncRuntimeState>>,
) {
    let mut engine = {
        let guard = storage.lock();
        let Some(vault) = guard.as_vault() else {
            return;
        };
        match SyncEngine::open(vault) {
            Ok(e) => e,
            Err(err) => {
                let st = SyncStatus::Error(err.to_string());
                runtime_state.lock().status = st.clone();
                let _ = event_tx.try_send(SyncEvent::StatusChanged(st));
                return;
            }
        }
    };

    let wake_tx = spawn_watcher_bridge(cmd_tx.clone());
    let mut watcher = VaultWatcher::start(&initial_vault_dir, wake_tx.clone()).ok();

    // Run an initial startup reconcile (handles any startup WAL divergences or offline changes).
    run_reconcile_pass(
        &storage,
        &mut engine,
        &dirty_snapshot,
        &event_tx,
        &runtime_state,
    );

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
                run_reconcile_pass(
                    &storage,
                    &mut engine,
                    &dirty_snapshot,
                    &event_tx,
                    &runtime_state,
                );
            }
            Some(WorkerMessage::SwitchVault {
                target,
                mode,
                reply,
            }) => {
                debounce_deadline = None;
                debounce_first = None;
                let mut post_events = Vec::new();
                let res = {
                    let mut guard = storage.lock();
                    if let Some(vault) = guard.as_vault_mut() {
                        match vault.switch_vault(target, mode) {
                            Ok(()) => {
                                let _ = engine.reset_for_vault(vault);
                                post_events.push(SyncEvent::TabsReconciled {
                                    tabs: vault.load_tabs(),
                                    active_tab_id: vault.active_tab_id().to_owned(),
                                });
                                post_events.push(SyncEvent::SettingsReloaded(
                                    vault.portable_settings().clone(),
                                ));
                                post_events.push(SyncEvent::ThemesReloaded);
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
                for ev in post_events {
                    let _ = event_tx.try_send(ev);
                }
                run_reconcile_pass(
                    &storage,
                    &mut engine,
                    &dirty_snapshot,
                    &event_tx,
                    &runtime_state,
                );
                let _ = reply.send(res);
            }
            None => {
                // Debounce window elapsed: run a single coalesced reconciliation pass.
                debounce_deadline = None;
                debounce_first = None;
                run_reconcile_pass(
                    &storage,
                    &mut engine,
                    &dirty_snapshot,
                    &event_tx,
                    &runtime_state,
                );
            }
        }
    }
}

fn run_reconcile_pass(
    storage: &Arc<Mutex<Box<dyn StorageBackend>>>,
    engine: &mut SyncEngine,
    dirty_snapshot: &DirtyNoteSnapshotFn,
    event_tx: &Sender<SyncEvent>,
    runtime_state: &Arc<Mutex<SyncRuntimeState>>,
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
                if let SyncEvent::StatusChanged(ref st) = ev {
                    let mut rt = runtime_state.lock();
                    rt.status = st.clone();
                    if matches!(st, SyncStatus::Idle | SyncStatus::ConflictCount(_)) {
                        rt.last_synced_unix = Some(now_unix_secs());
                    }
                }
                let _ = event_tx.try_send(ev);
            }
        }
        Err(err) => {
            let st = SyncStatus::Error(err.to_string());
            runtime_state.lock().status = st.clone();
            let _ = event_tx.try_send(SyncEvent::StatusChanged(st));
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

    #[test]
    fn live_sync_ui_controller_tracks_snapshots_conflicts_and_vault_switch() {
        let app_dir = TempDir::new().unwrap();
        let target_dir = TempDir::new().unwrap();
        let vault = VaultStorage::open(app_dir.path()).unwrap();
        let storage: Arc<Mutex<Box<dyn StorageBackend>>> = Arc::new(Mutex::new(Box::new(vault)));
        let dirty: DirtyNoteSnapshotFn = Arc::new(|| None);

        let svc = SyncService::start(storage.clone(), dirty).expect("start sync service");
        let ctrl =
            LiveSyncUiController::new(storage.clone(), Some(svc.handle()), svc.runtime_state());

        let snap = ctrl.snapshot();
        assert!(!snap.is_custom_vault);
        assert_eq!(snap.provider_kind, SyncProviderKind::LocalOnly);
        assert!(!ctrl.target_has_existing_content(target_dir.path()));

        let moved = ctrl
            .switch_vault(
                target_dir.path().to_path_buf(),
                VaultSwitchMode::MoveExisting,
            )
            .expect("move vault");
        assert!(moved.is_custom_vault);
        assert_eq!(moved.provider_kind, SyncProviderKind::FolderByo);
        assert_eq!(moved.vault_dir, target_dir.path());
        assert!(moved.last_synced_unix.is_some());

        let reset = ctrl
            .reset_to_default_vault(VaultSwitchMode::OpenExisting)
            .expect("reset to default");
        assert!(!reset.is_custom_vault);
        assert_eq!(reset.provider_kind, SyncProviderKind::LocalOnly);
    }
}
