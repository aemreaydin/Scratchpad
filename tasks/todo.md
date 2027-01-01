# Task Checklist: `vault-storage` (Phase 1 — Multi-Device Sync)

Source plan: [tasks/plan.md](./plan.md)
Source spec: [spec/SPEC-vault-storage.md](../spec/SPEC-vault-storage.md)

## Task 1: Add `sha2` dependency and cloud-placeholder-safe `FsOps` primitives

**Description:** Add `sha2` to the workspace and `scratchpad-storage`, and extend `FsOps` / `Win32Fs` / `PosixFs` so `<vault_dir>` accepts Windows Cloud Filter reparse tags (`IO_REPARSE_TAG_CLOUD*`) while continuing to reject symlinks and NTFS junctions (`ReparsePointRejected`), and without setting `FILE_ATTRIBUTE_NOT_CONTENT_INDEXED` on user vault folders.

**Acceptance criteria:**
- [x] `sha2` compiles cleanly in `scratchpad-storage` with zero network/HTTP/TLS transitive crates (`check-network-isolation.ps1` green).
- [x] Windows reparse-tag helper classifies `IO_REPARSE_TAG_SYMLINK` and `IO_REPARSE_TAG_MOUNT_POINT` as rejected symlinks/junctions while permitting `IO_REPARSE_TAG_CLOUD*` placeholders.
- [x] `FsOps` distinguishes local app-data directory creation (unindexed) from user vault directory creation (leaves OS indexing attributes untouched).

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Guards pass: `.\scripts\check-network-isolation.ps1`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** None

**Files likely touched:**
- `Cargo.toml`
- `crates/scratchpad-storage/Cargo.toml`
- `crates/scratchpad-storage/src/fs_ops.rs`
- `crates/scratchpad-storage/src/win_fs.rs`

**Estimated scope:** Medium (4 files)

---

## Task 2: Implement portable/local schema types, SHA-256 helpers, and cross-OS filename sanitizer

**Description:** Create the pure data model for the two-root vault architecture (`VaultTabEntry`, `VaultManifest`, `PortableSettings`, `LocalState`, `SYSTEM_FONT_SENTINEL`, `VaultSwitchMode`), SHA-256 canonical LF content-hash helper, and cross-OS `sanitize_note_filename` with case-insensitive collision resolution and `proptest` coverage.

**Acceptance criteria:**
- [x] `PortableSettings` and `LocalState` round-trip through deterministic 2-space pretty JSON, clamp/sanitize invalid values, and normalize OS default fonts (`"Segoe UI Variable Text"`, `".SystemUIFont"`) to `"system"`.
- [x] `sanitize_note_filename` rejects path traversal, reserved Windows device names, control/bidi/invalid chars, trailing dots/spaces, `.scratchpad` collisions, caps length at 120 UTF-8 bytes, and resolves case-insensitive collisions deterministically.
- [x] `proptest` verifies arbitrary tab titles and UTF-8 bodies produce valid flat `.md` filenames and deterministic lowercase 64-hex SHA-256 hashes.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** Task 1

**Files likely touched:**
- `crates/scratchpad-storage/src/vault_model.rs`
- `crates/scratchpad-storage/src/lib.rs`

**Estimated scope:** Small (2 files)

---

## Checkpoint: After Tasks 1–2
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes
- [x] `cargo test -p scratchpad-storage --locked` passes
- [x] `.\scripts\check-network-isolation.ps1` passes

---

## Task 3: Implement `VaultStorage` pure-Markdown store, local WAL durability, and `StorageBackend`

**Description:** Implement `VaultStorage` managing `<app_data_dir>` (`.lock`, `local-state.json`, `wal/<tab_id>.wal` with base SHA-256 tracking, `backups/`) and `<vault_dir>` (pure UTF-8 LF `.md` files with zero JSON front-matter, `.scratchpad/{tabs.json,settings.json,.gitignore,.tmp/}`). Implement `StorageBackend` including tab rename → atomic `.md` file rename (preserving immutable `id`), zero-byte empty `.md` support, and `SharingViolation` retry resilience.

**Acceptance criteria:**
- [x] Fresh `VaultStorage::open` creates pure UTF-8 `.md` notes and `.scratchpad/{tabs.json,settings.json,.gitignore}` inside `<vault_dir>` with zero `.wal`, `.bak.*`, or `.lock` files ever written there.
- [x] `commit_tab` writes durably to local `<app_data_dir>/wal/` with base SHA-256, flushes atomically via `.scratchpad/.tmp/` → replace, truncates WAL strictly after replace succeeds, and tolerates transient `SharingViolation` locks.
- [x] `rename_tab` atomically renames the `.md` file to the sanitized title (falling back to `<id>.md` when untitled) while keeping `VaultTabEntry.id` immutable; zero-byte `.md` files open cleanly as empty notes.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --locked`
- [x] Fault injection passes: `cargo test -p scratchpad-storage --test fault_injection --locked`
- [x] Build/lint succeeds: `cargo clippy --workspace --all-targets --locked -- -D warnings`

**Dependencies:** Task 1, Task 2

**Files likely touched:**
- `crates/scratchpad-storage/src/vault.rs`
- `crates/scratchpad-storage/src/lib.rs`
- `crates/scratchpad-storage/tests/fault_injection.rs`

**Estimated scope:** Medium (3 files)

---

## Task 4: Implement crash-safe idempotent v1 → vault migration with `backup.done` guard

**Description:** Build automatic one-time migration from v1 root storage (`manifest.md`, `meta.md`, `tab-*.md`, `tab-*.wal`, `themes/`) into the two-root vault layout, replaying any uncheckpointed v1 WAL frames, stripping v1 JSON front-matter envelopes, copying custom themes into `.scratchpad/themes/`, using atomic `local-state.json` as the linearization point, and pruning legacy files only after both `backup.done` and `local-state.json` exist.

**Acceptance criteria:**
- [x] Opening `crates/scratchpad-storage/tests/fixtures/v1` migrates all tabs, uncheckpointed WAL text, titles, portable settings (`"system"` font), custom themes, and local window/update state losslessly with an immutable `backup-v1-to-vault-*` backup.
- [x] Simulated crashes injected before `backup.done`, mid-note materialization, before `local-state.json`, and after `local-state.json` before prune all recover cleanly on reopen with zero data loss or duplicate tabs.
- [x] All existing `compat_v1.rs` tests remain green.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --test compat_v1 --test crash_harness --locked`
- [x] Full crate tests pass: `cargo test -p scratchpad-storage --locked`

**Dependencies:** Task 3

**Files likely touched:**
- `crates/scratchpad-storage/src/migration.rs`
- `crates/scratchpad-storage/src/vault.rs`
- `crates/scratchpad-storage/tests/compat_v1.rs`
- `crates/scratchpad-storage/tests/crash_harness.rs`

**Estimated scope:** Medium (4 files)

---

## Task 5: Implement vault discovery, corrupt-manifest recovery, and `MoveExisting` / `OpenExisting` switching

**Description:** Add corrupt `.scratchpad/tabs.json` quarantine + recovery from `<app_data_dir>/backups/` or top-level `*.md` scanning, safe adoption of externally created plain UTF-8 `.md` files, and `VaultStorage::switch_vault(target_dir, VaultSwitchMode)` supporting `MoveExisting` (Machine A move, refusing silent overwrites) and `OpenExisting` (Machine B attach preserving remote vault files and local window state).

**Acceptance criteria:**
- [x] Corrupt or missing `.scratchpad/tabs.json` is quarantined in `<app_data_dir>/backups/` and rebuilt from backups or discovered top-level `*.md` files without losing any note.
- [x] `MoveExisting` copies vault files atomically to an empty target folder, updates `local-state.json`, and refuses to silently overwrite conflicting `.md` files in a non-empty target.
- [x] `OpenExisting` attaches to an already-populated vault folder, loading remote notes, tab order, portable settings, and themes without overwriting any vault file or clobbering Machine B's local window/update preferences.

**Verification:**
- [x] Tests pass: `cargo test -p scratchpad-storage --test vault_switch --locked`
- [x] Full crate tests pass: `cargo test -p scratchpad-storage --locked`

**Dependencies:** Task 3, Task 4

**Files likely touched:**
- `crates/scratchpad-storage/src/vault.rs`
- `crates/scratchpad-storage/tests/vault_switch.rs`

**Estimated scope:** Small (2 files)

---

## Checkpoint: After Tasks 3–5
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes
- [x] `cargo test -p scratchpad-storage --locked` passes (including `compat_v1`, `fault_injection`, `crash_harness`, `vault_switch`)
- [x] `.\scripts\check-network-isolation.ps1` passes

---

## Task 6: Wire `VaultStorage`, vault-scoped custom themes, `"system"` font resolution, and schema/changelog checks in `scratchpad-app`

**Description:** Switch `scratchpad-app` startup (`main.rs`) to open `VaultStorage` (respecting `--data-dir`), replace `theme_catalog`'s fixed `OnceLock` custom-theme loader with a reloadable vault-aware loader reading `<vault_dir>/.scratchpad/themes/` (using cloud-placeholder-safe symlink validation), resolve `SYSTEM_FONT_SENTINEL` (`"system"`) to the host OS default font in Settings and rendering, and document any schema changes in `CHANGELOG.md` if required by `check-schema-changelog.ps1`.

**Acceptance criteria:**
- [x] App launches cleanly on both fresh and migrated v1 profiles via `VaultStorage`, with `--data-dir` isolation preserved for E2E and driver tests.
- [x] Custom themes placed in `<vault_dir>/.scratchpad/themes/` load at startup and reload cleanly when the vault path changes, while rejecting symlinks/junctions and allowing Windows Cloud Filter placeholders.
- [x] `"system"` font resolves to the native OS UI font in both editor rendering and Settings display (`"System UI"`), and all workspace tests, E2E suites, and latency budgets pass.

**Verification:**
- [x] Tests pass: `cargo test --workspace --locked`
- [x] Guards pass: `.\scripts\check-network-isolation.ps1` and `.\scripts\check-schema-changelog.ps1`
- [x] E2E passes: `.\scripts\run-e2e.ps1 -Live`
- [x] Latency harness passes: `cargo run --release --bin scratchpad -- --bench-latency`
- [x] Manual check: Audit `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` branches for warnings/parity

**Dependencies:** Task 5

**Files likely touched:**
- `crates/scratchpad-app/src/main.rs`
- `crates/scratchpad-app/src/theme_catalog.rs`
- `crates/scratchpad-app/src/settings_view.rs`
- `crates/scratchpad-app/src/view/mod.rs`
- `CHANGELOG.md`

**Estimated scope:** Medium (5 files)

---

## Checkpoint: Complete (`vault-storage`)
- [x] `cargo fmt --check` passes
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes
- [x] `cargo test --workspace --locked` passes
- [x] `.\scripts\check-network-isolation.ps1` and `.\scripts\check-schema-changelog.ps1` pass
- [x] `.\scripts\run-e2e.ps1 -Live` and `cargo run --release --bin scratchpad -- --bench-latency` pass
- [x] Ready for human review before moving to `sync-engine` planning
