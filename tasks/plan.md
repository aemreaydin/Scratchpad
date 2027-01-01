# Implementation Plan: `sync-engine` (Phase 1 — Multi-Device Sync)

Source spec: [spec/SPEC-sync-engine.md](../spec/SPEC-sync-engine.md)

## Overview
Build the unified synchronization core and `SyncProvider` seam in `scratchpad-storage` plus the event-driven `notify` vault watcher and background `SyncService` in `scratchpad-app`. This ships live BYO folder sync (Dropbox, Git, OneDrive, iCloud Drive, Syncthing) with deterministic SHA-256 3-way conflict detection, lossless conflict copies, `tabs.json` union-merge, and live tab/settings/theme reload — while providing the exact `SyncProvider` contract that Phase 2's `HostedSyncProvider` plugs into without changing reconciliation logic.

## Architecture Decisions
- **100% network-free sync core in `scratchpad-storage`:** `VaultRelPath`, `SyncLedger`, `SyncProvider`, `FolderSyncProvider`, conflict-copy naming, `tabs.json` union-merge, and `SyncEngine` live in `crates/scratchpad-storage/src/sync/`, preserving zero network dependencies across `scratchpad-core` and `scratchpad-storage`.
- **Isolate `notify` (already `9.0.1` in `Cargo.lock`) in `scratchpad-app`:** Reusing `notify = "9"` directly in `scratchpad-app` avoids pulling `mio` into `scratchpad-platform` on Linux, requires zero lockfile downloads, and keeps `scripts/check-network-isolation.ps1` passing without relaxing any crate allowlists.
- **3-way SHA-256 classification over wall-clock timestamps:** `SyncLedger` (`<app_data_dir>/sync/ledger.json`) stores `(sha256, size_bytes, mtime_unix_ms, remote_rev, deleted)`. `mtime + size` is strictly a fast-path stat hint; all conflict decisions and self-write echo suppression use SHA-256 content hashes.
- **Never interrupt active typing:** Background/offline conflicts write local diverged bytes to `<stem>.conflict-<device_id>-<YYYYMMDD-HHMMSS>.md` and adopt the canonical incoming `<stem>.md` (preventing infinite two-machine overwrite loops); rare mid-typing collisions on the active dirty tab save the incoming external version to `<stem>.conflict-external-<YYYYMMDD-HHMMSS>.md` so the user's live keystrokes and caret are never interrupted.
- **Zero-UI-thread I/O:** All watching, debouncing (`300ms` sliding / `1000ms` max), hashing, and reconciliation execute on a dedicated idle-sleeping background worker communicating with `ScratchpadView` over `async_channel`.

## Task List

### Phase 1: Ledger, Provider Seam & Merge Rules
- [x] Task 1: Implement `VaultRelPath`, `SyncLedger` persistence, and 3-way change classifier
- [x] Task 2: Define `SyncProvider` trait and implement conflict-copy & `tabs.json` union-merge rules

### Checkpoint: Core Sync Contracts
- [x] `cargo test -p scratchpad-storage --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `.\scripts\check-network-isolation.ps1` pass

### Phase 2: `FolderSyncProvider`, `SyncEngine` & Simulation Suite
- [x] Task 3: Implement `FolderSyncProvider`, `SyncEngine` reconciliation loop, and `VaultStorage` reload hooks
- [x] Task 4: Build two-machine folder-sync and mock `HostedSyncProvider` simulation test suite

### Checkpoint: Sync Engine Verified
- [x] All `scratchpad-storage` tests (including `sync_simulation`) pass with zero warnings and zero network deps

### Phase 3: Event-Driven Watcher & Live App Integration
- [x] Task 5: Implement `notify`-backed debounced `VaultWatcher` and background `SyncService` worker
- [x] Task 6: Wire live tab/settings/theme reload, focus reconciliation, and active-tab dirty guard into `scratchpad-app`

### Checkpoint: Complete (`sync-engine`)
- [x] Full workspace test, lint, E2E, guards, cross-OS audit, and `--bench-latency` (verifying `0.00 ms` idle CPU) pass
- [x] Ready for human review before `sync-ui` planning

## Risks and Mitigations
| Risk | Impact | Mitigation |
|---|---|---|
| Self-write watcher echoes trigger spurious tab reloads or caret jumps | High | `SyncLedger` records written SHA-256 before releasing write guard; watcher scan sees `disk_sha256 == ledger_sha256` → `NoOp` |
| Mid-typing external edit clobbers user keystrokes | High | Active dirty tab guard saves incoming disk bytes as `<stem>.conflict-external-<ts>.md` and leaves live editor buffer untouched |
| Dropbox/OneDrive multi-file sync burst triggers rapid repeated scans | Med | `300ms` sliding debounce (`1000ms` max wait) + `(mtime, size)` stat fast-path skips SHA-256 on unchanged files |
| `notify` backend behaves differently across Windows (`ReadDirectoryChangesW`) and macOS (`FSEvents`) | Med | Event-driven watcher paired with lightweight `(mtime, size)` reconciliation on startup, popup focus (rate-limited `2s`), and wake |
| Concurrent `tabs.json` edits on two machines drop a tab | High | Deterministic set-union merge keyed by immutable `id` + untracked `*.md` disk adoption guarantees zero lost tabs |

## Open Questions
None — all open questions were resolved in [spec/SPEC-sync-engine.md](../spec/SPEC-sync-engine.md).
