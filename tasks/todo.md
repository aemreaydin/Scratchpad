# Task Checklist: `sync-engine` (Phase 1 — Multi-Device Sync)

Source plan: [tasks/plan.md](./plan.md)
Source spec: [spec/SPEC-sync-engine.md](../spec/SPEC-sync-engine.md)

## Task 1: Implement `VaultRelPath`, `SyncLedger` persistence, and 3-way change classifier

**Description:** Create the foundational sync data model in `crates/scratchpad-storage/src/sync/ledger.rs`: canonical forward-slash `VaultRelPath` (allowing only top-level `*.md`, `.scratchpad/tabs.json`, `.scratchpad/settings.json`, and `.scratchpad/themes/*`, with explicit ignore rules for `.tmp/`, `.git/`, OS junk, and temp files), atomic `<app_data_dir>/sync/ledger.json` persistence, and the pure 3-way `classify_change` function.

**Acceptance criteria:**
- [x] `VaultRelPath` validates all portable vault paths, rejects traversal/nested notes/ignored junk (`.scratchpad/.tmp/`, `.git/`, `.DS_Store`, `.dropbox*`, `*.tmp`, `~*`), and normalizes cleanly across OSes.
- [x] `SyncLedger` (`SYNC_LEDGER_VERSION = 1`) loads, sanitizes, and atomically persists to `<app_data_dir>/sync/ledger.json` (never inside `<vault_dir>`).
- [x] Exhaustive unit tests cover all 5 `classify_change` outcomes (`NoOp`, `PushLocal`, `ApplyIncoming`, `Converged`, `Conflict`), including delete-vs-edit and self-write suppression.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** None

**Files likely touched:**
- `crates/scratchpad-storage/src/sync/ledger.rs`
- `crates/scratchpad-storage/src/sync/mod.rs`
- `crates/scratchpad-storage/src/lib.rs`

**Estimated scope:** Small (3 files)

---

## Task 2: Define `SyncProvider` trait and implement conflict-copy & `tabs.json` union-merge rules

**Description:** Define the provider contract (`SyncProvider`, `SyncProviderKind`, `LocalChange`, `RemoteChange`, `PullBatch`, `PushItemOutcome`, `SyncStatus`, `SyncError`) shared by Phase 1 BYO and Phase 2 Hosted Sync, plus pure merge/conflict helpers in `merge.rs`: lossless conflict filenames (`<stem>.conflict-<device>-<ts>.md` and `<stem>.conflict-external-<ts>.md`), deterministic set-union merge for `VaultManifest` (`tabs.json`), sanitized `PortableSettings` reload, and custom theme conflict naming.

**Acceptance criteria:**
- [x] `SyncProvider` contract supports both Phase 1 local folder sync and Phase 2 cursor-based delta pulls (`has_more`, `next_cursor`) + optimistic-concurrency `Conflict` push outcomes.
- [x] `merge_vault_manifests` performs deterministic set-union merge by immutable `id`, preserves `pinned: true` on concurrent merge, adopts untracked `*.md` files, and honors deletions only when the `.md` file is absent.
- [x] Unit tests verify conflict filename sanitization/collision suffixing, `tabs.json` concurrent add/rename/delete merges, and corrupt incoming `settings.json` quarantine without breaking valid local settings.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Guards pass: `.\scripts\check-network-isolation.ps1`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** Task 1

**Files likely touched:**
- `crates/scratchpad-storage/src/sync/provider.rs`
- `crates/scratchpad-storage/src/sync/merge.rs`
- `crates/scratchpad-storage/src/sync/mod.rs`

**Estimated scope:** Small (3 files)

---

## Checkpoint: After Tasks 1–2
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes
- [x] `cargo test -p scratchpad-storage --locked` passes
- [x] `.\scripts\check-network-isolation.ps1` passes

---

## Task 3: Implement `FolderSyncProvider`, `SyncEngine` reconciliation loop, and `VaultStorage` reload hooks

**Description:** Implement Phase 1 `FolderSyncProvider` (network-free `(mtime, size)` fast-path scanner → SHA-256 on changed files, cloud-placeholder-safe symlink rejection, base-hash CAS push returning `PushItemOutcome::Conflict` on concurrent disk edit), build `SyncEngine::reconcile` (pull → 3-way classify → conflict copies / `tabs.json` union-merge / deleted-note local backup in `<app_data_dir>/backups/deleted/` → push → ledger commit → `SyncEvent` emission), and add clean reload/conflict hooks on `VaultStorage`.

**Acceptance criteria:**
- [x] `FolderSyncProvider` suppresses self-write echoes via `SyncLedger` SHA-256 hashes and skips SHA-256 hashing on files with unchanged `(mtime, size)`.
- [x] `SyncEngine::reconcile` handles clean remote updates, inactive/startup conflicts (local saved as conflict copy, canonical incoming applied), active dirty mid-typing conflicts (incoming saved as `conflict-external`, active buffer preserved), and external deletes (recoverable backup in `<app_data_dir>/backups/deleted/` when unmodified; local preserved when dirty).
- [x] `VaultStorage` exposes reconciliation helpers cleanly without breaking existing `StorageBackend` callers or tests.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** Task 1, Task 2

**Files likely touched:**
- `crates/scratchpad-storage/src/sync/folder.rs`
- `crates/scratchpad-storage/src/sync/mod.rs`
- `crates/scratchpad-storage/src/vault.rs`
- `crates/scratchpad-storage/src/fs_ops.rs`
- `crates/scratchpad-storage/src/win_fs.rs`

**Estimated scope:** Medium (5 files)

---

## Task 4: Build two-machine folder-sync and mock `HostedSyncProvider` simulation test suite

**Description:** Write `crates/scratchpad-storage/tests/sync_simulation.rs` simulating two independent machines (`device_a`, `device_b`) sharing a cloud folder (and a second suite using an in-memory mock `HostedSyncProvider` with cursor pagination and `409 Conflict` injection) to prove Phase 1 and Phase 2 share 100% convergence behavior through `SyncEngine`.

**Acceptance criteria:**
- [x] Two-machine folder-sync tests verify sequential sync, concurrent offline edits converging with exactly one conflict copy and zero lost bytes, mid-typing active-tab conflict protection, Dropbox native conflicted copy adoption, concurrent `tabs.json` union-merge, external deletes (clean vs. dirty), and portable settings/theme sync without touching Machine B's local window state.
- [x] Mock `HostedSyncProvider` test verifies paginated `has_more` cursor pulls and `409 Conflict` push handling through the exact same `SyncEngine` without modifying any engine code.
- [x] Self-write suppression test proves writing a tab followed by immediate reconcile produces zero `TabReloaded` events.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --test sync_simulation --locked`
- [x] Full crate tests pass: `cargo test -p scratchpad-storage --locked`

**Dependencies:** Task 3

**Files likely touched:**
- `crates/scratchpad-storage/tests/sync_simulation.rs`

**Estimated scope:** Small (1 file)

---

## Checkpoint: After Tasks 3–4
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes
- [x] `cargo test -p scratchpad-storage --locked` passes (including `sync_simulation`)
- [x] `.\scripts\check-network-isolation.ps1` passes

---

## Task 5: Implement `notify`-backed debounced `VaultWatcher` and background `SyncService` worker

**Description:** Wire `notify = "9"` (reusing `9.0.1` already in `Cargo.lock`) into `scratchpad-app` behind a clean `VaultWatcher` wrapper with `300ms` sliding / `1000ms` max debounce ignoring `.scratchpad/.tmp/` and non-vault noise, and implement the dedicated background `SyncService` thread handling `SyncCommand` (`NotifyLocalCommit`, `ReconcileNow`, `SwitchVault`, `FlushBeforeQuit`, `Shutdown`) and emitting `SyncEvent` over `async_channel`.

**Acceptance criteria:**
- [x] `VaultWatcher` detects create/modify/rename/delete in `<vault_dir>` and `<vault_dir>/.scratchpad/`, coalesces rapid bursts over `300ms`, ignores `.scratchpad/.tmp/`, and uses zero polling loops when idle.
- [x] `SyncService` runs all scanning, hashing, and reconciliation off the UI thread and updates `VaultWatcher` target cleanly on `SwitchVault`.
- [x] Integration tests verify external file edits emit `SyncEvent::TabReloaded` within `< 1s` and `.\scripts\check-network-isolation.ps1` remains green.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-app --lib --locked`
- [x] Guards pass: `.\scripts\check-network-isolation.ps1`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** Task 3

**Files likely touched:**
- `Cargo.toml`
- `crates/scratchpad-app/Cargo.toml`
- `crates/scratchpad-app/src/sync_watcher.rs`
- `crates/scratchpad-app/src/sync_service.rs`
- `crates/scratchpad-app/src/lib.rs`

**Estimated scope:** Medium (5 files)

---

## Task 6: Wire live tab/settings/theme reload, focus reconciliation, and active-tab dirty guard into `scratchpad-app`

**Description:** Add safe tab-reload/reconcile methods on `scratchpad-core::WorkspaceState` (replacing a clean tab's `SlotDocument` with caret/selection clamping, inserting conflict tabs next to their original, removing externally deleted tabs), connect `SyncService` in `main.rs` and `ScratchpadView` (`view/mod.rs`) with rate-limited (`2s`) focus reconciliation, live reload of tabs/portable settings/custom themes without stealing focus, and headless E2E tests.

**Acceptance criteria:**
- [x] External edits to a clean `.md` note reload live in `ScratchpadView` without stealing OS focus or jumping the caret in another tab; edits to `.scratchpad/settings.json` and `.scratchpad/themes/*` apply live without altering local window bounds.
- [x] Active-tab mid-typing dirty state is reported to `SyncService` so concurrent external edits never overwrite in-progress typing.
- [x] Headless E2E tests cover live reload, conflict tab insertion, external deletion, and `--bench-latency` confirms zero startup/idle CPU regression.

**Verification:**
- [x] Tests pass: `cargo test --workspace --locked`
- [x] Guards pass: `.\scripts\check-network-isolation.ps1` and `.\scripts\check-schema-changelog.ps1`
- [x] E2E passes: `cargo test -p scratchpad-app --features driver --test e2e_driver --locked`
- [x] Latency harness passes: `cargo run --release --bin scratchpad -- --bench-latency`
- [x] Manual check: Audit `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` branches for parity/warnings

**Dependencies:** Task 5

**Files likely touched:**
- `crates/scratchpad-core/src/workspace.rs`
- `crates/scratchpad-app/src/main.rs`
- `crates/scratchpad-app/src/view/mod.rs`
- `crates/scratchpad-app/tests/e2e/workflows.rs`

**Estimated scope:** Medium (4 files)

---

## Checkpoint: Complete (`sync-engine`)
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` and `--features driver` pass
- [x] `cargo test --workspace --locked` passes
- [x] `.\scripts\check-network-isolation.ps1` and `.\scripts\check-schema-changelog.ps1` pass
- [x] `e2e_driver` and `--bench-latency` pass with zero idle CPU regression
- [x] Ready for human review before moving to `sync-ui` planning
