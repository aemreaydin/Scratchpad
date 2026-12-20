use async_channel::{Receiver, Sender};
use parking_lot::Mutex;
use scratchpad_platform::SecretStore;
use scratchpad_platform::current::{
    PlatformSecretStore, coordinated_read_file, coordinated_write_file,
};
use scratchpad_storage::StorageBackend;
use scratchpad_sync_core::{
    CoordinatedIo, DeviceId, KeyStorage, SyncEngine, SyncStatusSnapshot, VaultMarker,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct PlatformKeyStorageAdapter(PlatformSecretStore);

impl KeyStorage for PlatformKeyStorageAdapter {
    fn get_secret(&self, account: &str) -> Result<Option<Vec<u8>>, String> {
        self.0.get_secret(account).map_err(|e| e.to_string())
    }
    fn set_secret(&self, account: &str, secret: &[u8]) -> Result<(), String> {
        self.0
            .set_secret(account, secret)
            .map_err(|e| e.to_string())
    }
    fn delete_secret(&self, account: &str) -> Result<(), String> {
        self.0.delete_secret(account).map_err(|e| e.to_string())
    }
}

struct PlatformCoordinatedIoAdapter;

impl CoordinatedIo for PlatformCoordinatedIoAdapter {
    fn read_file(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        coordinated_read_file(path)
    }
    fn write_file_atomic(&self, path: &Path, data: &[u8]) -> std::io::Result<()> {
        coordinated_write_file(path, data)
    }
}

#[derive(Debug, Clone, Copy)]
enum SyncTrigger {
    LocalEdit,
    Immediate,
    Shutdown,
}

/// UI-facing controller trait consumed by `SettingsView::Sync`.
pub trait SyncUiController: Send + Sync {
    fn status(&self) -> SyncStatusSnapshot;
    fn secret_store_backend_label(&self) -> &'static str;
    fn inspect_folder(&self, folder: &Path) -> Result<Option<VaultMarker>, String>;
    fn init_new_vault(&self, folder: PathBuf, encrypted: bool) -> Result<Option<String>, String>;
    fn join_existing_vault(
        &self,
        folder: PathBuf,
        recovery_key: Option<&str>,
    ) -> Result<String, String>;
    fn sync_now(&self) -> Result<String, String>;
    fn disconnect(&self) -> Result<(), String>;
    fn revoke_device(&self, device_id: DeviceId) -> Result<u64, String>;
}

/// Coordinates Phase 1 zero-network folder sync on a lazily spawned background thread.
/// Guarantees zero background threads, timers, or idle CPU when sync is disabled.
pub struct SyncCoordinator {
    engine: Arc<Mutex<SyncEngine>>,
    storage: Arc<Mutex<Box<dyn StorageBackend>>>,
    secret_backend_label: &'static str,
    enabled: Arc<AtomicBool>,
    syncing_now: Arc<AtomicBool>,
    worker_started: AtomicBool,
    wake_tx: Sender<SyncTrigger>,
    wake_rx: Receiver<SyncTrigger>,
    inbound_tx: Sender<Vec<(String, Option<String>, String)>>,
}

impl SyncCoordinator {
    pub fn open(
        local_storage_dir: &Path,
        storage: Arc<Mutex<Box<dyn StorageBackend>>>,
        inbound_tx: Sender<Vec<(String, Option<String>, String)>>,
    ) -> Result<Arc<Self>, String> {
        let secret_store = PlatformSecretStore::new(local_storage_dir.join("sync"));
        let secret_backend_label = secret_store.backend().label();
        let secrets: Arc<dyn KeyStorage> = Arc::new(PlatformKeyStorageAdapter(secret_store));
        let io: Arc<dyn CoordinatedIo> = Arc::new(PlatformCoordinatedIoAdapter);
        let engine =
            SyncEngine::open(local_storage_dir, secrets, Some(io)).map_err(|e| e.to_string())?;
        let is_enabled = engine.config().enabled && engine.config().sync_folder.is_some();

        let (wake_tx, wake_rx) = async_channel::bounded(8);
        let coord = Arc::new(Self {
            engine: Arc::new(Mutex::new(engine)),
            storage,
            secret_backend_label,
            enabled: Arc::new(AtomicBool::new(is_enabled)),
            syncing_now: Arc::new(AtomicBool::new(false)),
            worker_started: AtomicBool::new(false),
            wake_tx,
            wake_rx,
            inbound_tx,
        });
        if is_enabled {
            coord.ensure_worker_started();
        }
        Ok(coord)
    }

    fn ensure_worker_started(self: &Arc<Self>) {
        if self.worker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("ScratchpadSyncWorker".to_owned())
            .spawn(move || {
                this.worker_loop();
            });
    }

    fn worker_loop(&self) {
        let mut pending_local_since: Option<Instant> = None;
        loop {
            let timeout = if let Some(since) = pending_local_since {
                Duration::from_secs(5).saturating_sub(since.elapsed())
            } else {
                // Sleep indefinitely while idle — zero headless wakeups!
                Duration::from_secs(3600)
            };

            let evt = if pending_local_since.is_some() {
                match self.wake_rx.try_recv() {
                    Ok(t) => Some(t),
                    Err(_) => {
                        if timeout.is_zero() {
                            None
                        } else {
                            std::thread::sleep(timeout.min(Duration::from_millis(250)));
                            continue;
                        }
                    }
                }
            } else {
                self.wake_rx.recv_blocking().ok()
            };

            match evt {
                Some(SyncTrigger::Shutdown) => break,
                Some(SyncTrigger::LocalEdit) => {
                    if pending_local_since.is_none() {
                        pending_local_since = Some(Instant::now());
                    }
                }
                Some(SyncTrigger::Immediate) => {
                    pending_local_since = None;
                    if self.enabled.load(Ordering::Acquire) {
                        let _ = self.run_sync_cycle_blocking();
                    }
                }
                None => {
                    pending_local_since = None;
                    if self.enabled.load(Ordering::Acquire) {
                        let _ = self.run_sync_cycle_blocking();
                    }
                }
            }
        }
    }

    /// Non-blocking hint after local tab edits/creates/closes/renames/reorders.
    /// Zero cost when sync is disabled.
    pub fn notify_local_change(&self) {
        if self.enabled.load(Ordering::Acquire) {
            let _ = self.wake_tx.try_send(SyncTrigger::LocalEdit);
        }
    }

    /// Triggers an asynchronous pull/push when the popup window is shown.
    pub fn notify_window_shown(&self) {
        if self.enabled.load(Ordering::Acquire) {
            let _ = self.wake_tx.try_send(SyncTrigger::Immediate);
        }
    }

    pub fn shutdown(&self) {
        if self.worker_started.load(Ordering::Acquire) {
            let _ = self.wake_tx.try_send(SyncTrigger::Shutdown);
        }
    }

    fn snapshot_local_tabs(&self) -> Vec<(String, Option<String>, String)> {
        let store = self.storage.lock();
        store
            .load_tabs()
            .into_iter()
            .map(|(rec, md)| (rec.id, rec.title, md))
            .collect()
    }

    fn apply_inbound_tabs(&self, tabs: Vec<(String, Option<String>, String)>) {
        if tabs.is_empty() {
            return;
        }
        {
            let mut store = self.storage.lock();
            let _ = store.apply_synced_tabs(&tabs);
        }
        let _ = self.inbound_tx.try_send(tabs);
    }

    fn run_sync_cycle_blocking(&self) -> Result<String, String> {
        if !self.enabled.load(Ordering::Acquire) {
            return Err("Sync is not enabled.".to_owned());
        }
        self.syncing_now.store(true, Ordering::Release);
        let local_tabs = self.snapshot_local_tabs();
        let res = {
            let mut eng = self.engine.lock();
            eng.sync_cycle(&local_tabs)
        };
        self.syncing_now.store(false, Ordering::Release);

        match res {
            Ok(outcome) => {
                if outcome.remote_changed_tabs {
                    self.apply_inbound_tabs(outcome.tabs);
                }
                if outcome.imported_envelopes > 0 && outcome.pushed_envelope {
                    Ok(format!(
                        "Synced ({} received, local changes pushed).",
                        outcome.imported_envelopes
                    ))
                } else if outcome.imported_envelopes > 0 {
                    Ok(format!(
                        "Synced ({} update(s) received).",
                        outcome.imported_envelopes
                    ))
                } else if outcome.pushed_envelope {
                    Ok("Synced (local changes pushed).".to_owned())
                } else {
                    Ok("Up to date.".to_owned())
                }
            }
            Err(err) => Err(err.to_string()),
        }
    }
}

impl SyncUiController for Arc<SyncCoordinator> {
    fn status(&self) -> SyncStatusSnapshot {
        let syncing = self.syncing_now.load(Ordering::Acquire);
        self.engine.lock().status_snapshot(syncing)
    }

    fn secret_store_backend_label(&self) -> &'static str {
        self.secret_backend_label
    }

    fn inspect_folder(&self, folder: &Path) -> Result<Option<VaultMarker>, String> {
        self.engine
            .lock()
            .inspect_folder(folder)
            .map_err(|e| e.to_string())
    }

    fn init_new_vault(&self, folder: PathBuf, encrypted: bool) -> Result<Option<String>, String> {
        let local_tabs = self.snapshot_local_tabs();
        let rec = self
            .engine
            .lock()
            .init_new_vault(folder, encrypted, &local_tabs)
            .map_err(|e| e.to_string())?;
        self.enabled.store(true, Ordering::Release);
        self.ensure_worker_started();
        Ok(rec)
    }

    fn join_existing_vault(
        &self,
        folder: PathBuf,
        recovery_key: Option<&str>,
    ) -> Result<String, String> {
        let local_tabs = self.snapshot_local_tabs();
        let outcome = self
            .engine
            .lock()
            .join_existing_vault(folder, recovery_key, &local_tabs)
            .map_err(|e| e.to_string())?;
        self.enabled.store(true, Ordering::Release);
        self.ensure_worker_started();
        if outcome.remote_changed_tabs || !outcome.tabs.is_empty() {
            self.apply_inbound_tabs(outcome.tabs);
        }
        Ok(format!(
            "Joined sync vault ({} update(s) imported).",
            outcome.imported_envelopes
        ))
    }

    fn sync_now(&self) -> Result<String, String> {
        self.run_sync_cycle_blocking()
    }

    fn disconnect(&self) -> Result<(), String> {
        self.enabled.store(false, Ordering::Release);
        self.engine.lock().disconnect().map_err(|e| e.to_string())
    }

    fn revoke_device(&self, device_id: DeviceId) -> Result<u64, String> {
        self.engine
            .lock()
            .revoke_device(device_id)
            .map_err(|e| e.to_string())
    }
}
