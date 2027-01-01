# Implementation Plan: `vault-storage` (Phase 1 — Multi-Device Sync)

Source spec: [spec/SPEC-vault-storage.md](../spec/SPEC-vault-storage.md)

## Overview
Split Scratchpad's single-directory v1 storage into a two-root architecture — a clean **portable vault** (`<vault_dir>/*.md` + `.scratchpad/{tabs.json,settings.json,themes/,.gitignore}`) safe for Dropbox/Git/OneDrive/iCloud/Syncthing and identical to the Phase 2 hosted-sync file set, paired with **machine-local state** (`<app_data_dir>/{.lock,local-state.json,wal/,backups/,sync/}`). Deliver this in 6 ordered, independently verifiable tasks with crash-safe idempotent v1 migration, Windows Cloud Filter reparse-tag support, and zero latency regression.

## Architecture Decisions
- **Two-root split preserves both speed and sync hygiene:** Keystroke-level WAL frames and rolling `.bak.*` snapshots stay in `<app_data_dir>/{wal,backups}/`, so typing remains sub-millisecond and crash-safe while `<vault_dir>` never contains `.wal`, `.bak.*`, `.lock`, or machine-local window/update state.
- **Same-volume atomic vault writes:** Staging files write into `<vault_dir>/.scratchpad/.tmp/` (excluded via `.scratchpad/.gitignore` and swept on open) before atomic replace into `<vault_dir>/<file>`, preserving single-volume atomic rename semantics on NTFS and APFS.
- **Windows Cloud Filter reparse-tag classification:** Inspect NTFS reparse tags via `FindFirstFileW` (`dwReserved0`) so OneDrive/iCloud/Dropbox Smart Sync placeholders (`IO_REPARSE_TAG_CLOUD*`) are permitted inside `<vault_dir>`, while symlinks (`IO_REPARSE_TAG_SYMLINK`) and junctions (`IO_REPARSE_TAG_MOUNT_POINT`) remain strictly rejected (`ReparsePointRejected`).
- **SHA-256 content hashes via `sha2`:** Each local WAL header/sidecar records the base SHA-256 of `<vault_dir>/<file>`, laying the exact content-hash foundation consumed by `sync-engine` and Phase 2 `hosted-sync`.
- **Portable vs. local settings boundary:** `PortableSettings` (`.scratchpad/settings.json`) normalizes OS default fonts to `"system"` (`SYSTEM_FONT_SENTINEL`); `active_tab_id`, `device_id`, `vault_dir`, window bounds/corner, `pinned`, `launch_at_login`, and update state stay in `<app_data_dir>/local-state.json`.
- **Stable `StorageBackend` seam:** Implement `StorageBackend` on `VaultStorage` so `scratchpad-app` switches cleanly without breaking headless/live E2E test doubles, and migrate `theme_catalog` from a fixed `OnceLock` on `<app_data_dir>/themes` to a reloadable vault-aware loader reading `<vault_dir>/.scratchpad/themes/`.

## Task List

### Phase 1: Platform & Data Model Foundation
- [x] Task 1: Add `sha2` dependency and cloud-placeholder-safe `FsOps` primitives
- [x] Task 2: Implement portable/local schema types, SHA-256 helpers, and cross-OS filename sanitizer

### Checkpoint: Foundation
- [x] `cargo test -p scratchpad-storage --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `.\scripts\check-network-isolation.ps1` pass

### Phase 2: Core Vault Engine, Migration & Switching
- [x] Task 3: Implement `VaultStorage` pure-Markdown store, local WAL durability, and `StorageBackend`
- [x] Task 4: Implement crash-safe idempotent v1 → vault migration with `backup.done` guard
- [x] Task 5: Implement vault discovery, corrupt-manifest recovery, and `MoveExisting` / `OpenExisting` switching

### Checkpoint: Storage Engine Complete
- [x] All `scratchpad-storage` unit, proptest, `compat_v1`, `fault_injection`, and `crash_harness` tests pass

### Phase 3: Application Integration & Verification
- [x] Task 6: Wire `VaultStorage`, vault-scoped custom themes, `"system"` font resolution, and schema/changelog checks in `scratchpad-app`

### Checkpoint: Complete (`vault-storage`)
- [x] Full workspace test, lint, E2E, network-isolation, schema-changelog, and `--bench-latency` checks pass
- [x] Manual cross-OS audit of `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` branches completed

## Risks and Mitigations
| Risk | Impact | Mitigation |
|---|---|---|
| OneDrive / iCloud / Dropbox Smart Sync folders rejected on Windows by `FILE_ATTRIBUTE_REPARSE_POINT` | High | Task 1 inspects NTFS reparse tag via `FindFirstFileW` (`dwReserved0`), allowing `IO_REPARSE_TAG_CLOUD*` while rejecting symlinks & junctions; unit + Windows tests cover both paths |
| Mid-migration crash loses or duplicates v1 user notes | High | Task 4 snapshots all v1 files + `backup.done` before writes, uses atomic `local-state.json` as linearization point, and only prunes root v1 files when both markers exist; fault-injection tests crash at every boundary |
| Case-insensitive filename collisions on Windows / macOS APFS when renaming tabs | Med | Task 2 enforces case-insensitive uniqueness with deterministic ` (2)` suffixing + `proptest` fuzzing over arbitrary Unicode/reserved names |
| Custom themes stuck on startup `OnceLock` path after vault move | Med | Task 6 replaces `OnceLock` custom theme cache with reloadable vault-dir catalog using cloud-placeholder-safe symlink guard |
| External sync client (`Dropbox`/`OneDrive`) transiently locks `.md` during atomic replace | Med | Task 3 retains `retry_io` backoff + keeps uncheckpointed edits durable in machine-local `<app_data_dir>/wal/` |

## Open Questions
None — all open questions were resolved in [spec/SPEC-vault-storage.md](../spec/SPEC-vault-storage.md).
