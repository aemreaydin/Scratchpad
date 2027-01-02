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
    pub vault_dir: PathBuf,
    pub is_custom_vault: bool,
    pub unresolved_conflicts: Vec<ConflictSummary>,
}

impl Default for SyncRuntimeState {
    fn default() -> Self {
        Self {
            status: SyncStatus::Idle,
            last_synced_unix: None,
            vault_dir: PathBuf::new(),
            is_custom_vault: false,
            unresolved_conflicts: Vec::new(),
        }
    }
}

impl SyncRuntimeState {
    pub fn refresh_from_vault(&mut self, vault: &scratchpad_storage::VaultStorage) {
        self.vault_dir = vault.vault_dir().to_path_buf();
        self.is_custom_vault = vault.is_custom_vault();
        self.unresolved_conflicts = vault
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
    }

    pub fn to_snapshot(&self) -> SyncUiSnapshot {
        let status = match &self.status {
            SyncStatus::Idle if !self.unresolved_conflicts.is_empty() => {
                SyncStatus::ConflictCount(self.unresolved_conflicts.len())
            }
            SyncStatus::ConflictCount(_) if self.unresolved_conflicts.is_empty() => {
                SyncStatus::Idle
            }
            SyncStatus::ConflictCount(_) => {
                SyncStatus::ConflictCount(self.unresolved_conflicts.len())
            }
            other => other.clone(),
        };
        SyncUiSnapshot {
            vault_dir: self.vault_dir.clone(),
            is_custom_vault: self.is_custom_vault,
            provider_kind: if self.is_custom_vault {
                SyncProviderKind::FolderByo
            } else {
                SyncProviderKind::LocalOnly
            },
            status,
            last_synced_unix: self.last_synced_unix,
            unresolved_conflicts: self.unresolved_conflicts.clone(),
        }
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub type PrepareVaultSwitchFn = Arc<dyn Fn(VaultSwitchMode) + Send + Sync>;

pub struct LiveSyncUiController {
    storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    sync_handle: Option<SyncServiceHandle>,
    runtime_state: Arc<Mutex<SyncRuntimeState>>,
    prepare_switch: Option<PrepareVaultSwitchFn>,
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
            prepare_switch: None,
        }
    }

    pub fn with_prepare_switch(mut self, prepare: PrepareVaultSwitchFn) -> Self {
        self.prepare_switch = Some(prepare);
        self
    }
}

impl SyncUiController for LiveSyncUiController {
    fn snapshot(&self) -> SyncUiSnapshot {
        // Non-blocking try_lock keeps snapshot fresh when idle without ever stalling the UI
        // while the sync worker holds storage.lock() during cloud I/O or vault switches.
        if let Some(guard) = self.storage.try_lock()
            && let Some(vault) = guard.as_vault()
        {
            let mut rt = self.runtime_state.lock();
            rt.refresh_from_vault(vault);
            return rt.to_snapshot();
        }
        self.runtime_state.lock().to_snapshot()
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
        if let Some(ref prepare) = self.prepare_switch {
            prepare(mode);
        }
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
            self.runtime_state.lock().refresh_from_vault(vault);
            drop(guard);
            Ok(self.snapshot())
        }
    }

    fn reset_to_default_vault(&self, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String> {
        if let Some(ref prepare) = self.prepare_switch {
            prepare(mode);
        }
        if let Some(ref handle) = self.sync_handle {
            handle.switch_vault(None, mode)?;
            Ok(self.snapshot())
        } else {
            let mut guard = self.storage.lock();
            let vault = guard
                .as_vault_mut()
                .ok_or_else(|| "vault storage is not active".to_owned())?;
            vault.switch_vault(None, mode).map_err(|e| e.to_string())?;
            self.runtime_state.lock().refresh_from_vault(vault);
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
    Shutdown(Option<mpsc::Sender<()>>),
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
        let _ = self.cmd_tx.send(WorkerMessage::Shutdown(None));
    }

    /// Signals shutdown and waits up to `timeout` for any in-flight `SwitchVault` or reconcile pass to finish.
    pub fn shutdown_and_wait(&self, timeout: Duration) {
        let (tx, rx) = mpsc::channel();
        if self.cmd_tx.send(WorkerMessage::Shutdown(Some(tx))).is_ok() {
            let _ = rx.recv_timeout(timeout);
        }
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
            guard.as_vault().map(|v| {
                runtime_state.lock().refresh_from_vault(v);
                v.vault_dir().to_path_buf()
            })
        }?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMessage>();
        let (event_tx, event_rx) = async_channel::unbounded::<SyncEvent>();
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

fn run_sync_worker(
    storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    initial_vault_dir: PathBuf,
    dirty_snapshot: DirtyNoteSnapshotFn,
    cmd_tx: mpsc::Sender<WorkerMessage>,
    cmd_rx: mpsc::Receiver<WorkerMessage>,
    event_tx: Sender<SyncEvent>,
    runtime_state: Arc<Mutex<SyncRuntimeState>>,
) {
    let mut engine: Option<SyncEngine> = {
        let guard = storage.lock();
        let Some(vault) = guard.as_vault() else {
            return;
        };
        match SyncEngine::open(vault) {
            Ok(e) => Some(e),
            Err(err) => {
                let st = SyncStatus::Error(err.to_string());
                runtime_state.lock().status = st.clone();
                let _ = event_tx.try_send(SyncEvent::StatusChanged(st));
                None
            }
        }
    };

    let on_watcher_dirty: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = cmd_tx.send(WorkerMessage::WatcherDirty);
    });
    let mut watcher = VaultWatcher::start(&initial_vault_dir, on_watcher_dirty.clone()).ok();

    // Run an initial startup reconcile (handles any startup WAL divergences or offline changes).
    if let Some(ref mut eng) = engine {
        run_reconcile_pass(&storage, eng, &dirty_snapshot, &event_tx, &runtime_state);
    }

    let mut debounce_deadline: Option<Instant> = None;
    let mut debounce_first: Option<Instant> = None;

    loop {
        let msg = match debounce_deadline {
            Some(deadline) => {
                let now = Instant::now();
                // Honor WATCHER_MAX_WAIT strictly even under continuous queued watcher bursts.
                if now >= deadline {
                    None
                } else {
                    let wait = deadline.saturating_duration_since(now);
                    match cmd_rx.recv_timeout(wait) {
                        Ok(m) => Some(m),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            }
            None => match cmd_rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };

        match msg {
            Some(WorkerMessage::Shutdown(reply)) => {
                if let Some(tx) = reply {
                    let _ = tx.send(());
                }
                break;
            }
            Some(WorkerMessage::NotifyLocalWrite) => {
                if let Some(ref mut eng) = engine {
                    let guard = storage.lock();
                    if let Some(vault) = guard.as_vault() {
                        let _ = eng.record_local_vault_state(vault);
                    }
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
                if let Some(ref mut eng) = engine {
                    run_reconcile_pass(&storage, eng, &dirty_snapshot, &event_tx, &runtime_state);
                }
            }
            Some(WorkerMessage::SwitchVault {
                target,
                mode,
                reply,
            }) => {
                debounce_deadline = None;
                debounce_first = None;
                let mut post_events = Vec::new();
                let mut switched_themes_dir: Option<PathBuf> = None;
                let res = {
                    let mut guard = storage.lock();
                    if let Some(vault) = guard.as_vault_mut() {
                        match vault.switch_vault(target, mode) {
                            Ok(()) => {
                                match engine.as_mut() {
                                    Some(eng) => {
                                        let _ = eng.reset_for_vault(vault);
                                    }
                                    None => {
                                        engine = SyncEngine::open(vault).ok();
                                    }
                                }
                                runtime_state.lock().refresh_from_vault(vault);
                                switched_themes_dir = Some(vault.themes_dir());
                                post_events.push(SyncEvent::ThemesReloaded);
                                post_events.push(SyncEvent::TabsReconciled {
                                    tabs: vault.load_tabs(),
                                    active_tab_id: vault.active_tab_id().to_owned(),
                                    vault_switched: true,
                                });
                                post_events.push(SyncEvent::SettingsReloaded(
                                    vault.portable_settings().clone(),
                                ));
                                Ok(vault.vault_dir().to_path_buf())
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    } else {
                        Err("vault storage is not active".to_owned())
                    }
                };
                // Reload custom theme catalog outside storage.lock() before emitting ThemesReloaded/SettingsReloaded.
                if let Some(themes_dir) = switched_themes_dir {
                    crate::theme_catalog::reload_custom_themes(&themes_dir);
                }
                if let Ok(ref new_dir) = res {
                    let retargeted = watcher
                        .as_mut()
                        .is_some_and(|w| w.retarget(new_dir, on_watcher_dirty.clone()).is_ok());
                    if !retargeted {
                        watcher = VaultWatcher::start(new_dir, on_watcher_dirty.clone()).ok();
                    }
                }
                for ev in post_events {
                    let _ = event_tx.try_send(ev);
                }
                if let Some(ref mut eng) = engine {
                    run_reconcile_pass(&storage, eng, &dirty_snapshot, &event_tx, &runtime_state);
                }
                let _ = reply.send(res);
            }
            None => {
                // Debounce window elapsed: run a single coalesced reconciliation pass.
                debounce_deadline = None;
                debounce_first = None;
                if let Some(ref mut eng) = engine {
                    run_reconcile_pass(&storage, eng, &dirty_snapshot, &event_tx, &runtime_state);
                }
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
    let is_custom = runtime_state.lock().is_custom_vault;
    if is_custom {
        runtime_state.lock().status = SyncStatus::Syncing;
        let _ = event_tx.try_send(SyncEvent::StatusChanged(SyncStatus::Syncing));
    }

    let (result, themes_dir) = {
        let mut guard = storage.lock();
        let Some(vault) = guard.as_vault_mut() else {
            return;
        };
        let themes_dir = vault.themes_dir();
        let provider = FolderSyncProvider::new(
            vault.fs_ops(),
            vault.vault_dir().to_path_buf(),
            vault.is_custom_vault(),
            vault.store_config().clone(),
        );
        let res = engine.reconcile(vault, &provider, active_dirty.as_ref());
        runtime_state.lock().refresh_from_vault(vault);
        (res, themes_dir)
    };

    match result {
        Ok(events) => {
            // Reload custom themes on this background worker thread so UI never does disk I/O.
            if events
                .iter()
                .any(|e| matches!(e, SyncEvent::ThemesReloaded))
                && !themes_dir.as_os_str().is_empty()
            {
                crate::theme_catalog::reload_custom_themes(&themes_dir);
            }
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

        // snapshot() must remain non-blocking even while storage.lock() is held by another thread.
        let _held = storage.lock();
        let non_blocking = ctrl.snapshot();
        assert_eq!(non_blocking.provider_kind, SyncProviderKind::LocalOnly);
    }
}
