# Spec: `sync-engine` — V1

**Capability map:** [capability-map-sync.md](./capability-map-sync.md)
**Intent:** [multi-device-sync.md](../docs/intent/multi-device-sync.md)
**Depends on:** [SPEC-vault-storage.md](./SPEC-vault-storage.md)

## Objective

Build the unified synchronization core and `SyncProvider` seam that powers **both** Phase 1 (BYO folder sync via Dropbox, Git, OneDrive, iCloud Drive, Syncthing) and Phase 2 (Paid Hosted Sync) with 100% behavioral and data parity.

Specifically:
1. Track every portable vault file via a machine-local SHA-256 `SyncLedger` so local edits, external/remote edits, self-write echoes, and true offline divergences are distinguished deterministically (never relying on wall-clock timestamps alone).
2. Watch the active `<vault_dir>` and reconcile on filesystem events, startup, popup focus/show, and sleep wake without adding measurable latency to open, typing, or close.
3. Live-reload clean external edits into open tabs, settings, and custom themes without stealing focus or disrupting typing.
4. Resolve concurrent offline divergences safely via conflict copies (`<stem>.conflict-<device>-<YYYYMMDD-HHMMSS>.md`) for notes and deterministic union-merge for `.scratchpad/tabs.json` — never silently overwriting user data.
5. Define the `SyncProvider` trait contract so Phase 2's `HostedSyncProvider` plugs directly into `SyncEngine` without rewriting storage, ledger, or conflict logic.

## Tech Stack

- Rust `stable` (edition 2024)
- Existing workspace crates: `scratchpad-storage` (sync engine, ledger, `SyncProvider` trait, `FolderSyncProvider`), `scratchpad-platform` (`VaultWatcher` OS adapter), `scratchpad-app` (background worker wiring + `SyncEvent` consumer)
- Existing dependencies + approved `sha2` and `notify` (mature cross-platform watcher crate, isolated behind `VaultWatcher`; zero network deps — note: on Linux `notify` pulls `mio`, so place `notify` in `scratchpad-app` or update `scripts/check-network-isolation.ps1` Linux allowlist cleanly without relaxing HTTP/TLS checks) (`async-channel`, `parking_lot`, `serde`, `serde_json`, `thiserror`, `windows`, `objc2-core-foundation`)
- Zero network I/O (`scratchpad-storage` remains 100% network-free; Phase 1 adds zero network traffic)

## Commands

- Format: `cargo fmt --check`
- Lint: `cargo clippy --workspace --all-targets --locked -- -D warnings`
- Storage Tests: `cargo test -p scratchpad-storage --locked`
- Platform Tests: `cargo test -p scratchpad-platform --locked`
- Full Workspace Tests: `cargo test --workspace --locked`
- Network Isolation Guard: `.\scripts\check-network-isolation.ps1`
- Latency/Memory Harness: `cargo run --release --bin scratchpad -- --bench-latency`

## Project Structure

```text
crates/scratchpad-storage/src/
├── sync/
│   ├── mod.rs            # SyncEngine, SyncCommand, SyncEvent, SyncStatus
│   ├── ledger.rs         # SyncLedger persistence (<app_data_dir>/sync/ledger.json) & 3-way classifier
│   ├── provider.rs       # SyncProvider trait, LocalChange, RemoteChange, PullBatch, PushResult
│   ├── folder.rs         # Phase 1 FolderSyncProvider (100% local, scans vault via mtime+size -> sha256)
│   └── merge.rs          # Conflict-copy naming, tabs.json union-merge, settings.json sanitization
crates/scratchpad-platform/src/
└── watcher.rs            # VaultWatcher trait + `notify`-backed cross-platform watcher (ReadDirectoryChangesW / FSEvents / inotify) with debounced event stream
crates/scratchpad-app/src/
└── sync_service.rs       # Background worker thread bridging VaultStorage + SyncEngine + GPUI view via async_channel
```

## Data Model, Contracts & Code Style

### Canonical Portable File Set (`VaultRelPath`)
Every file tracked by `SyncLedger` and `SyncProvider` uses normalized forward-slash relative paths rooted at `<vault_dir>`:
- Top-level notes: `<filename>.md` (case-preserving, sanitized per `SPEC-vault-storage.md`)
- Tab registry: `.scratchpad/tabs.json`
- Portable settings: `.scratchpad/settings.json`
- Custom themes: `.scratchpad/themes/<filename>`

**Always ignored** by scanner, watcher, and all providers:
- `.scratchpad/.tmp/**`, `.scratchpad/.gitignore`
- `.git/**`, `.DS_Store`, `Thumbs.db`, `desktop.ini`, `.dropbox*`, `*.tmp`, `*.part`, `~*`
- Symlinks and NTFS junctions (rejected with `ReparsePointRejected` on read/write; skipped with warning event during directory scan).

### `SyncLedger` & 3-Way Classification (`ledger.rs`)

```rust
pub const SYNC_LEDGER_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VaultRelPath(String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub sha256: String,         // lowercase 64-char hex of canonical LF bytes (or raw UTF-8 for themes)
    pub size_bytes: u64,
    pub mtime_unix_ms: i64,     // fast-path stat hint only; never used as conflict truth
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_rev: Option<u64>,// Phase 2 server monotonic object revision; None in Phase 1
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncLedger {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_cursor: Option<String>, // Phase 2 server delta cursor; None in Phase 1
    pub entries: BTreeMap<VaultRelPath, LedgerEntry>,
}
```

**3-way classifier (`classify_change`):**
Given `base` (ledger SHA-256, `Option<&str>`), `local` (current editor/WAL SHA-256, `Option<&str>`), and `incoming` (vault disk or Phase 2 remote SHA-256, `Option<&str>`):

| `local` vs `base` | `incoming` vs `base` | Outcome |
|---|---|---|
| Equal | Equal | `NoOp` (includes self-write echo suppression) |
| Changed | Equal | `PushLocal` (write to vault / push to remote, update `base = local`) |
| Equal | Changed | `ApplyIncoming` (reload tab / settings / themes, update `base = incoming`) |
| Changed | Changed (`local == incoming`) | `Converged` (identical edit on both sides; update `base = local`) |
| Changed | Changed (`local != incoming`) | `Conflict` (preserve both sides per conflict rules below) |

### `SyncProvider` Seam (`provider.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncProviderKind {
    LocalOnly,
    FolderByo,
    Hosted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteChange {
    pub path: VaultRelPath,
    pub kind: RemoteChangeKind, // Upsert { bytes: Vec<u8>, sha256: String, remote_rev: Option<u64> } | Delete { remote_rev: Option<u64> }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalChange {
    pub path: VaultRelPath,
    pub base_sha256: Option<String>,
    pub base_remote_rev: Option<u64>,
    pub kind: LocalChangeKind,  // Upsert { bytes: Vec<u8>, sha256: String } | Delete
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullBatch {
    pub changes: Vec<RemoteChange>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushItemOutcome {
    Accepted { path: VaultRelPath, sha256: Option<String>, remote_rev: Option<u64> },
    Conflict { path: VaultRelPath, server_change: RemoteChange },
}

pub trait SyncProvider: Send + Sync {
    fn kind(&self) -> SyncProviderKind;
    fn pull_changes(&self, cursor: Option<&str>, ledger: &SyncLedger) -> Result<PullBatch, SyncError>;
    fn push_changes(&self, changes: &[LocalChange], ledger: &SyncLedger) -> Result<Vec<PushItemOutcome>, SyncError>;
    fn is_available(&self) -> bool;
}
```

- **Phase 1 `FolderSyncProvider`:**
  - `pull_changes`: scans `<vault_dir>` using `(mtime_unix_ms, size_bytes)` fast-path against `SyncLedger`; reads & SHA-256 hashes only files whose stat metadata changed (or new/missing paths), skipping ignored paths and symlinks.
  - `push_changes`: verifies disk hash still matches `base_sha256` before atomic replace via `VaultStorage`; if disk changed between scan and write, returns `PushItemOutcome::Conflict { server_change }` so `SyncEngine` handles the conflict uniformly with Phase 2!
- **Phase 2 `HostedSyncProvider` (specified in `SPEC-hosted-sync.md`):**
  - Implements the identical `SyncProvider` trait against the hosted sync HTTP API, mapping HTTP `409 Conflict` responses into `PushItemOutcome::Conflict`.

### Conflict Resolution & Merge Rules (`merge.rs`)

1. **Markdown notes (`*.md`):**
   - **Never silently overwrite either version.**
   - Conflict filename format: `<stem>.conflict-<device_id>-<YYYYMMDD-HHMMSS>.md` (appending `-2`, `-3`, … on collision, sanitized via `sanitize_note_filename`).
   - **Inactive tab / startup / offline-WAL recovery / Phase 2 pull conflict:** Write the local diverged bytes to `<stem>.conflict-<device_id>-<YYYYMMDD-HHMMSS>.md`, apply the incoming canonical bytes to `<stem>.md`, register the conflict file as a tab immediately after the original tab in `tabs.json`, and emit `SyncEvent::ConflictCreated`. This prevents infinite overwrite ping-pong between machines.
   - **Active tab with in-progress typing (mid-keystroke collision):** Never yank text or move the caret out from under the user. Preserve the incoming external bytes at `<stem>.conflict-external-<YYYYMMDD-HHMMSS>.md`, keep the user's live buffer untouched so their next debounced save writes `<stem>.md`, register the conflict tab next to the active tab, and emit `SyncEvent::ConflictCreated`.
   - **External sync-tool conflict files** (e.g., `Notes (MacBook's conflicted copy 2027-01-01).md` created by Dropbox/OneDrive): automatically discovered as new top-level `*.md` files and surfaced as tabs without modification.
2. **Tab registry (`.scratchpad/tabs.json`):**
   - Never generate a user-facing `tabs.json.conflict` file.
   - Perform deterministic **set-union merge** keyed by `VaultTabEntry.id`:
     - Start from incoming tab order for tabs whose `.md` file exists.
     - Append local-only tabs whose `.md` file still exists on disk.
     - Discover and append any untracked top-level `*.md` files on disk (sorted deterministically).
     - Preserve `pinned: true` if pinned on either side during concurrent merge; take incoming `title`/`file` if renamed externally.
3. **Portable settings (`.scratchpad/settings.json`):**
   - Incoming valid settings win and pass through `PortableSettings::sanitized()`; invalid/corrupt incoming JSON is quarantined in `<app_data_dir>/backups/` and does not overwrite working local settings.
4. **Custom themes (`.scratchpad/themes/*`):**
   - Reload custom theme catalog in `scratchpad-app` whenever any `.scratchpad/themes/*` entry changes; true content conflict preserves local edit as `<slug>.conflict-<device_id>-<YYYYMMDD-HHMMSS>.<ext>`.
5. **External deletion of a note:**
   - If deleted externally and the local tab has **no** unsaved edits: save a recovery snapshot in `<app_data_dir>/backups/deleted/<stem>.<ts>.md`, close the tab cleanly, and emit `SyncEvent::TabRemovedExternally`.
   - If deleted externally while the local tab **has** unsaved edits: preserve the local version in `<vault_dir>` (re-writing `<stem>.md` or conflict copy) and emit `SyncEvent::ConflictCreated` so local work is never lost.

### Threading, Debouncing & Performance Contract (`sync_service.rs`)
- **Zero UI-thread I/O:** `SyncService` runs on a single dedicated background worker thread (idle when no events occur — zero busy-polling loops!).
- **Debounce & coalescing:** Filesystem watcher events coalesce over a `300ms` sliding window (`max_wait = 1000ms`) before running `reconcile()`.
- **Reconciliation triggers:**
  1. Vault startup / vault switch
  2. Debounced OS filesystem watcher event
  3. Popup show/focus (`show_and_focus`, rate-limited to at most once per `2s` unless dirty)
  4. OS sleep/wake resume
  5. Explicit user "Sync now" action (consumed by `sync-ui` and Phase 2)
- **Fast-path open/type/close:**
  - Opening the popup never waits for `reconcile()` to finish; the editor renders immediately from memory/local state, and any incoming changes apply asynchronously when `SyncEvent` arrives on the GPUI foreground loop.
  - Typing continues using `SharedAppState::commit_tab_ordered` + local WAL durability; `SyncService` observes dirty commits asynchronously and flushes/pushes in the background (even after the popup hides to tray/menu bar).
- **Channel contract (`async_channel`):**
  - `SyncCommand`: `NotifyLocalCommit { tab_id, save_gen }`, `ReconcileNow`, `SwitchVault { dir, mode }`, `FlushBeforeQuit { deadline }`, `Shutdown`.
  - `SyncEvent`: `StatusChanged(SyncStatus)`, `TabReloaded { tab_id, markdown, title, file }`, `TabsReconciled { tabs }`, `TabRemovedExternally { tab_id }`, `ConflictCreated { original_tab_id, conflict_tab_id, conflict_file }`, `SettingsReloaded(PortableSettings)`, `ThemesReloaded`, `SyncWarning(String)`.

## Testing Strategy

- **Pure state-machine unit tests (`crates/scratchpad-storage/src/sync/`):**
  - Exhaustive truth-table tests for `classify_change` (all 5 outcomes, including delete-vs-edit and convergent identical edits).
  - Self-write echo suppression (write → immediate scan → `NoOp`).
  - `tabs.json` union-merge tests (concurrent add on A & B, rename on B + add on A, delete on B, untracked `.md` adoption).
  - Conflict-copy naming collisions, mid-typing active-tab conflict preservation, and external-delete-with-unsaved-edits protection.
- **Simulated two-machine sync harness (`crates/scratchpad-storage/tests/sync_simulation.rs`):**
  - Two independent `VaultStorage` + `SyncEngine` instances (`device_a`, `device_b`) sharing a simulated cloud folder (with delayed file copy, partial/locked writes, and offline partitions):
    - Sequential edit A → sync → B sees exact note within 1 reconcile cycle.
    - Simultaneous offline edits on A and B → both machines converge with zero data loss and exactly one conflict copy.
    - External Dropbox/Git conflict file dropped into folder → adopted cleanly as a tab.
    - Custom theme & portable settings edited on A → synced and reloaded on B without altering B's window bounds.
  - Mock `HostedSyncProvider` implementing `SyncProvider` (including `409 Conflict` injection + paginated `has_more` cursor pulls) proving the Phase 2 seam works end-to-end with the exact same `SyncEngine` logic.
- **Platform watcher tests (`crates/scratchpad-platform/tests/`):**
  - Windows (`ReadDirectoryChangesW`) and macOS (`FSEvents`) integration tests verifying create/modify/rename/delete detection inside a temp vault and suppression of `.scratchpad/.tmp/` noise.
- **Idle CPU & latency verification:**
  - Verify `--bench-latency` startup, keystroke, and idle CPU/memory budgets stay within v0.9.1 limits with `VaultWatcher` active.

## Boundaries

- **Always:**
  - Keep `scratchpad-core` and `scratchpad-storage` 100% network-free (`.\scripts\check-network-isolation.ps1` must pass).
  - Never block the GPUI UI thread on filesystem scans, SHA-256 hashing, or provider calls.
  - Never silently overwrite diverged note bytes on either side.
  - Keep `SyncLedger` and deleted-note recovery copies strictly inside `<app_data_dir>` (never inside `<vault_dir>`).
  - Audit both `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` watcher code manually before pushing.
- **Ask first:**
  - Adding any third-party crate beyond approved `sha2` and `notify`.
  - Introducing any background polling timer that wakes the process while idle on battery.
  - Changing conflict filename format after Phase 1 ships.
- **Never:**
  - Emit network traffic in Phase 1 (`LocalOnly` or `FolderByo`).
  - Log document text, filenames, or user paths in panic hooks or error logs.
  - Trust wall-clock `mtime` alone to decide conflict winners (use SHA-256 content hashes).

## Success Criteria

1. Editing a `.md` file externally (simulating Dropbox/Git/VS Code) while Scratchpad is open updates the corresponding clean tab in memory within `<= 1s` with zero caret disruption in other tabs and zero self-write reload loops.
2. Concurrent offline edits on simulated Machine A and Machine B converge cleanly with zero lost bytes and a deterministic conflict copy registered in the tab strip.
3. Active-tab mid-typing external modification preserves the user's live keystrokes without jumping the caret and saves the external version as a conflict copy.
4. Concurrent `tabs.json` edits on two machines union-merge cleanly without creating `tabs.json.conflict` files or losing tabs.
5. Portable settings and custom themes changed on Machine A reload on Machine B without modifying Machine B's local window bounds or `active_tab_id`.
6. A mock `HostedSyncProvider` (with cursor pagination and `409 Conflict` responses) passes the exact same two-machine convergence suite through `SyncProvider` without modifying `SyncEngine`.
7. Idle CPU overhead with `VaultWatcher` running is negligible (event-driven, zero polling loop) and `--bench-latency` remains within existing budgets.
8. `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, and `.\scripts\check-network-isolation.ps1` all pass.

## Out of Scope (Deferred)

- **Settings UI for picking/moving vaults, status pill polish, and conflict resolution banners:** Covered in `SPEC-sync-ui.md` (next module in Phase 1).
- **Hosted sync HTTP transport, accounts, auth, billing, and server implementation:** Covered in `SPEC-hosted-sync.md` (Phase 2).
- **Line-level 3-way auto-merge or CRDT character-level merging:** Explicitly out of scope per intent (conflict copies keep sync predictable and lossless).
- **Built-in Git commit/push/pull automation:** Deferred to V2 (Phase 1 makes the vault 100% Git-friendly so users run their own Git workflow cleanly).

## Open Questions

None — all resolved:
1. **Filesystem watcher:** Approved — use the mature `notify` crate isolated behind `VaultWatcher` in `scratchpad-platform` (zero network dependencies).
2. **External deletion of an unmodified open tab:** Approved — close the tab cleanly and save a recoverable snapshot in `<app_data_dir>/backups/deleted/`.
