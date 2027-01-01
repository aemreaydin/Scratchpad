# Spec: `vault-storage` — V1

**Capability map:** [capability-map-sync.md](./capability-map-sync.md)
**Intent:** [multi-device-sync.md](../docs/intent/multi-device-sync.md)

## Objective

Replace Scratchpad's single-directory v1 storage layout (which mixes JSON-front-matter `.md` files, `.wal`, `.bak.*`, `.lock`, and machine-specific window/update state in one folder) with a clean two-root architecture:

1. **Portable Vault (`<vault_dir>`):** Plain, human-owned UTF-8 `.md` files (no JSON front-matter envelope) plus a minimal `.scratchpad/` metadata directory (`tabs.json`, `settings.json`, `themes/`). Safe to place directly inside Dropbox, Git, OneDrive, iCloud Drive, or Syncthing — and identical to the file set synced by Phase 2 Paid Hosted Sync.
2. **Machine-Local State (`<app_data_dir>`):** OS-native app data directory (`%LOCALAPPDATA%\Scratchpad` on Windows, `~/Library/Application Support/Scratchpad` on macOS) holding `.lock`, `local-state.json`, local crash-recovery WALs (`wal/`), local rolling backups (`backups/`), and sync-engine local state (`sync/`).

Preserve Scratchpad's instant local open/type/close speed, crash safety, symlink security, and lossless one-time migration for existing v1 users.

## Tech Stack

- Rust `stable` (edition 2024), workspace crates `scratchpad-storage` and `scratchpad-app`
- Existing workspace dependencies (`serde`, `serde_json`, `crc32c`, `thiserror`, `rand`, `windows`, `libc`, `tempfile`, `proptest`) plus `sha2` (pure Rust SHA-256, approved for local WAL base-hashes, `sync-engine` ledger, and Phase 2 delta sync)
- Zero network I/O (`scratchpad-storage` remains 100% network-free)

## Commands

- Format: `cargo fmt --check`
- Lint: `cargo clippy --workspace --all-targets --locked -- -D warnings`
- Storage Tests: `cargo test -p scratchpad-storage --locked`
- Full Workspace Tests: `cargo test --workspace --locked`
- Network Isolation Guard: `.\scripts\check-network-isolation.ps1`
- Schema Changelog Guard: `.\scripts\check-schema-changelog.ps1`
- Latency/Memory Harness: `cargo run --release --bin scratchpad -- --bench-latency`

## Project Structure & On-Disk Layout

### Machine-Local Directory (`<app_data_dir>`)
Resolved by `default_storage_dir()` (or `--data-dir` CLI override, which scopes local state for tests/drivers):

```text
<app_data_dir>/
├── .lock                          # Exclusive local instance/storage lock (never synced)
├── local-state.json               # Machine-local settings, vault_dir pointer, device_id, window/update state
├── vault/                         # Default portable vault location when user hasn't picked a custom folder
├── wal/                           # Machine-local crash-recovery WALs (<tab_id>.wal)
├── backups/                       # Local rolling backups (.bak.1..3) + pre-migration snapshots
│   └── backup-v1-to-vault-<ts>/   # Immutable backup of v1 files with backup.done marker
└── sync/                          # Reserved for sync-engine local ledger/cursors (never synced)
```

### Portable Vault Directory (`<vault_dir>`)
Either `<app_data_dir>/vault` by default, or any user-selected folder (e.g., `~/Dropbox/Scratchpad`, `~/OneDrive/Scratchpad`, a Git repo):

```text
<vault_dir>/
├── <note-1>.md                    # Pure UTF-8 LF Markdown (no JSON front-matter envelope)
├── <note-2>.md
└── .scratchpad/
    ├── .gitignore                 # Ignores .tmp/ for Git users
    ├── .tmp/                      # Ephemeral same-volume staging files for atomic replace (swept on open)
    ├── tabs.json                  # Portable ordered tab registry (schema v2)
    ├── settings.json              # Portable editor/appearance settings (schema v3)
    └── themes/                    # User custom Ghostty / VS Code JSON themes
```

### Crate & File Ownership
- `crates/scratchpad-storage/src/vault.rs` — `VaultStorage`, `VaultManifest`, `PortableSettings`, `LocalState`, filename sanitization, atomic vault I/O
- `crates/scratchpad-storage/src/migration.rs` — crash-safe idempotent v1 (`tab-*.md` + `manifest.md` + `meta.md` + `themes/`) → v2 portable vault migration
- `crates/scratchpad-storage/src/fs_ops.rs` & `win_fs.rs` — `FsOps` extensions for cloud-placeholder-safe symlink checks and same-volume atomic write fallback
- `crates/scratchpad-storage/src/workspace_store.rs` — keep `StorageBackend` trait stable (or extend cleanly without breaking `scratchpad-app` callers) + legacy v1 compatibility readers
- `crates/scratchpad-app/src/theme_catalog.rs` — load/reload custom themes from `<vault_dir>/.scratchpad/themes/` instead of fixed `OnceLock` on `<app_data_dir>/themes`
- `crates/scratchpad-storage/tests/` — migration, crash-recovery, fault-injection, cloud-reparse-tag, and proptest filename suites

## Data Model, Contracts & Code Style

### Portable vs. Machine-Local Split

```rust
pub const VAULT_MANIFEST_VERSION: u32 = 2;
pub const PORTABLE_SETTINGS_VERSION: u32 = 3;
pub const LOCAL_STATE_VERSION: u32 = 1;
pub const SYSTEM_FONT_SENTINEL: &str = "system";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultTabEntry {
    /// Stable immutable tab identity (e.g. `"tab-1"` or UUID/slug) used across renames & sync.
    pub id: String,
    /// Relative filename inside `<vault_dir>` (e.g. `"Meeting Notes.md"` or `"tab-1.md"`).
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultManifest {
    pub version: u32,
    pub next_tab_seq: u64,
    pub tabs: Vec<VaultTabEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PortableSettings {
    pub version: u32,
    /// `"system"` resolves to the OS default UI font on each platform; explicit font names sync verbatim.
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    pub content_max_width: f32,
    pub theme_id: ThemeId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LocalState {
    pub version: u32,
    /// Random machine-local ID (8 lowercase hex chars) for conflict filenames & Phase 2 device registration.
    pub device_id: String,
    /// Custom user-chosen vault path; `None` uses `<app_data_dir>/vault`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    pub pinned: bool,
    pub window_corner: WindowCorner,
    pub window_width: f32,
    pub window_height: f32,
    pub manual_window_pos: Option<SavedWindowPos>,
    pub launch_at_login: bool,
    pub auto_check_updates: bool,
    pub prerelease_updates: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_update_check_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_update_etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_manifest_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_manifest_timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_handoff: Option<UpdateHandoffReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update_notice_version: Option<String>,
}
```

### Vault File & Filename Rules
- **Pure Markdown:** Every note file in `<vault_dir>` is canonical LF (`\n`) UTF-8 Markdown with **zero** Scratchpad JSON front-matter envelope (`MAX_DOC_BYTES = 16 MiB`).
- **Deterministic JSON:** `.scratchpad/tabs.json` and `.scratchpad/settings.json` are pretty-printed with 2-space indentation, trailing newline, and stable field order so Git diffs are readable and clean.
- **Tab rename → filename sync:** Renaming a tab atomically renames its `.md` file inside `<vault_dir>` to `<sanitized_title>.md` (falling back to `<id>.md` when untitled), while keeping `VaultTabEntry.id` immutable in `.scratchpad/tabs.json` so `sync-engine` and Phase 2 delta sync track identity across renames.
- **Cross-OS filename safety (`sanitize_note_filename`):**
  - Flat filename inside `<vault_dir>` only — forbids `/`, `\`, `..`, NUL, control/bidi/zero-width chars, Windows reserved chars (`< > : " | ? *`), leading/trailing dots or spaces, Windows reserved device stems (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`), and `.scratchpad` collisions.
  - Max 120 UTF-8 bytes including `.md` suffix; case-insensitive uniqueness enforced within `<vault_dir>` (for Windows/macOS APFS case-insensitivity), appending ` (2)`, ` (3)`, etc. on collision.
- **Cross-OS font portability:** On migration, existing OS-default `font_family` values (`"Segoe UI Variable Text"` or `".SystemUIFont"`) normalize to `SYSTEM_FONT_SENTINEL` (`"system"`), which resolves back to the current OS default at render time.

### Durability & Performance Contract (Preserving "Type and Close")
- **Keystroke durability without vault pollution:** Every `commit_tab` appends a framed WAL record to `<app_data_dir>/wal/<tab_id>.wal` (local disk, sub-millisecond) and updates the in-memory snapshot.
- **Vault materialization:** Dirty notes flush to `<vault_dir>/<file>` via atomic temp-write in `<vault_dir>/.scratchpad/.tmp/` → atomic replace → local backup rotation in `<app_data_dir>/backups/` → truncate local WAL **strictly after** primary vault replace succeeds.
- **Urgent flush on hide/quit:** `flush_all_urgent` guarantees every dirty note is durably written to `<vault_dir>/<file>` (or retained in `<app_data_dir>/wal/` if the vault volume is temporarily unavailable/unmounted, replaying cleanly on next open).
- **Local WAL vs. External Edit Safety:** Each local WAL header/sidecar records the SHA-256 content hash (`sha2`) of `<vault_dir>/<file>` at the moment the local WAL started, so `sync-engine` can tell on crash recovery whether the vault file changed externally while Scratchpad was closed.

### Windows Cloud Filter & Symlink Guard
- **Reject symlinks & junctions:** Reject POSIX symlinks (`symlink_metadata().is_symlink()`) and Windows `IO_REPARSE_TAG_SYMLINK` (`0xA000_000C`) / `IO_REPARSE_TAG_MOUNT_POINT` (`0xA000_0003`) on both `<app_data_dir>` and `<vault_dir>` and all files inside them (`StorageError::ReparsePointRejected`).
- **Permit Windows Cloud Filter placeholders:** Inspect the NTFS reparse tag via `FindFirstFileW` (`dwReserved0`) so OneDrive Files On-Demand, iCloud Drive for Windows, and Dropbox Smart Sync placeholders (`IO_REPARSE_TAG_CLOUD*`, `(tag & 0xFFFF_0FFF) == 0x9000_001A`) are **allowed** inside `<vault_dir>`.
- Do **not** apply `FILE_ATTRIBUTE_NOT_CONTENT_INDEXED` to `<vault_dir>` (only to `<app_data_dir>` and `.scratchpad/.tmp`).

### One-Time v1 → Vault Migration (`migration.rs`)
Triggered automatically on `open` when `<app_data_dir>` contains v1 `manifest.md` / `tab-*.md` / `meta.md` and `local-state.json` does not yet exist:
1. Snapshot all v1 files (`manifest.md`, `meta.md`, `tab-*.md`, `tab-*.wal`, `themes/*`) into `<app_data_dir>/backups/backup-v1-to-vault-<ts>/` and atomically write `backup.done`.
2. Replay each v1 tab (including any uncheckpointed v1 WAL frames) through `parse_snapshot` to extract pure UTF-8 Markdown bodies (stripping the v1 JSON front-matter envelope).
3. Materialize every note into `<app_data_dir>/vault/<file>`, write `.scratchpad/tabs.json` and `.scratchpad/settings.json`, and copy any custom themes from `<app_data_dir>/themes/` to `<app_data_dir>/vault/.scratchpad/themes/`.
4. **Linearization point:** Atomically write `<app_data_dir>/local-state.json` (splitting machine-local fields from v1 `meta.md`).
5. **Post-commit cleanup:** Only when both `backup.done` and `local-state.json` exist, prune legacy root `tab-*.md`, `tab-*.wal`, `tab-*.bak.*`, `manifest.*`, `meta.*`.
6. **Idempotency:** Crashing at any step before step 4 leaves v1 untouched and resumes cleanly on next launch without duplicating or losing any note.

### Vault Discovery & Corruption Recovery
- If `.scratchpad/tabs.json` is missing or corrupt, quarantine it (`tabs.json.corrupt.<ts>` in `<app_data_dir>/backups/`), recover from `<app_data_dir>/backups/` or rebuild tab entries by scanning all valid top-level `*.md` files in `<vault_dir>` (sorted deterministically).
- Any top-level `*.md` file added externally to `<vault_dir>` (e.g., created in VS Code or pulled via Git) is safely discoverable and adoptable by `VaultStorage` / `sync-engine` without data loss.
- **Zero-byte `.md` files are valid empty notes** (unlike v1 `parse_snapshot` which treated 0 bytes as `Corrupt`).

### Vault Switch / Move API (Consumed by `sync-ui` & `sync-engine`)
Expose a clean operation on `VaultStorage`:
- `open_vault(app_data_dir, vault_dir_override)`
- `move_vault(target_dir, mode: VaultSwitchMode)` where `VaultSwitchMode` is:
  - `MoveExisting`: copies current vault files to `target_dir` (refusing to overwrite conflicting existing `.md` files unless resolved), updates `local-state.json`, switches active vault atomically.
  - `OpenExisting`: switches `local-state.json` to an existing synced folder (e.g., connecting a second machine to an already-populated Dropbox/Git folder), adopting its `.scratchpad/tabs.json` / `*.md` files without overwriting them with Machine B's default empty `tab-1.md`.

## Testing Strategy

- **Unit tests (`crates/scratchpad-storage/src/vault.rs`, `migration.rs`):**
  - Portable vs. local settings split, clamping/sanitization, `SYSTEM_FONT_SENTINEL` round-trip.
  - Cross-OS filename sanitizer (Windows reserved names, invalid chars, trailing dots/spaces, case-insensitive collisions, UTF-8 byte cap, zero-byte empty `.md` note).
  - `MoveExisting` vs. `OpenExisting` vault switching (second-machine attach preserves remote notes).
- **Property tests (`proptest`):**
  - Arbitrary tab titles & UTF-8 note bodies round-trip through `sanitize_note_filename` + `VaultStorage` with zero path traversal and byte-for-byte LF preservation.
- **Crash & fault-injection tests (`crates/scratchpad-storage/tests/fault_injection.rs`, `crash_harness.rs`):**
  - Inject crashes at every step of v1→v2 migration (before `backup.done`, mid-note copy, before `local-state.json`, after `local-state.json` before prune) and verify zero data loss on reopen.
  - Inject vault-write `SharingViolation` / `LockTimeout` (simulating Dropbox/OneDrive briefly locking a `.md` file) and verify retry + local WAL durability.
  - Verify symlink/junction rejection vs. Windows Cloud Filter reparse-tag acceptance (unit test on tag classification + Windows integration test).
- **Backward compatibility (`crates/scratchpad-storage/tests/compat_v1.rs`):**
  - Keep v1 fixture tests passing and add end-to-end v1 fixture → `VaultStorage` migration test verifying exact text, tab order, titles, theme, and window geometry preservation.
- **Cross-OS CI audit:** Verify both `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` branches compile cleanly with `-D warnings`.

## Boundaries

- **Always:**
  - Keep `scratchpad-core` and `scratchpad-storage` 100% network-free.
  - Preserve `install_privacy_panic_hook()` (never log note contents, vault paths, or filenames in panics).
  - Follow `CLAUDE.md` schema changelog guard: any bump to `SETTINGS_SCHEMA_VERSION` / `MANIFEST_SCHEMA_VERSION` (or new schema constants) must be named and documented in the top `CHANGELOG.md` section.
  - Run `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo test --workspace --locked`.
  - Keep `.wal`, `.bak.*`, `.lock`, and machine-local UI state strictly outside `<vault_dir>`.
- **Ask first:**
  - Adding any third-party crate to `Cargo.toml` beyond approved `sha2`.
  - Changing the `StorageBackend` trait signature if it affects `scratchpad-app` E2E test doubles.
  - Deleting legacy v1 migration code or `compat_v1` fixtures.
- **Never:**
  - Write `.wal`, `.lock`, or machine-local window/update state inside `<vault_dir>`.
  - Overwrite an existing `.md` file silently when attaching a second machine (`OpenExisting`) or during migration.
  - Weaken symlink/junction rejection (`ReparsePointRejected`) when allowing Windows Cloud Filter reparse points.

## Success Criteria

1. Opening Scratchpad on a fresh profile creates `<app_data_dir>/local-state.json` and `<app_data_dir>/vault/` containing pure UTF-8 `.md` files (no `---\n{...}\n---` front-matter) and `.scratchpad/{tabs.json,settings.json,.gitignore}`.
2. Opening Scratchpad on an existing v1 profile (`crates/scratchpad-storage/tests/fixtures/v1`) migrates all tabs, titles, portable settings, custom themes, and machine-local window/update state losslessly with an immutable `backup-v1-to-vault-*` backup, surviving simulated crashes at every intermediate step.
3. Zero `.wal`, `.bak.*`, or `.lock` files ever appear inside `<vault_dir>`.
4. Zero-byte `.md` files and externally created plain UTF-8 `.md` files in `<vault_dir>` open cleanly without quarantine.
5. Windows Cloud Filter reparse points (`IO_REPARSE_TAG_CLOUD*`) are accepted inside `<vault_dir>`, while symlinks and NTFS junctions remain rejected with `ReparsePointRejected`.
6. Connecting a second machine via `OpenExisting` to a populated vault folder loads the vault's notes, tab order, portable settings, and custom themes without overwriting any file or clobbering the second machine's local window position/update preferences.
7. `--bench-latency` startup, keystroke, and idle memory budgets remain within existing bounds (no measurable regression vs. v0.9.1).
8. `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, and `.\scripts\check-network-isolation.ps1` all pass.

## Out of Scope (Deferred)

- **File watching, live reload on external edit, conflict-copy creation, and `SyncProvider` trait:** Covered in `SPEC-sync-engine.md` (next module in Phase 1).
- **Settings UI for picking/moving vault folder and conflict banners:** Covered in `SPEC-sync-ui.md` (Phase 1).
- **Paid hosted sync backend, auth, billing, and cloud `SyncProvider`:** Covered in `SPEC-hosted-sync.md` (Phase 2).
- **Nested subfolder / folder-tree sidebar inside the vault:** Deferred to V2 (flat root `.md` files keep Scratchpad simple and fast).
- **Custom YAML front-matter editor or Obsidian wikilink indexing:** Deferred to V2 (plain Markdown files only; user-authored YAML front-matter in notes is preserved verbatim as note text).

## Open Questions

None — all resolved:
1. **Tab rename → filename:** Approved — rename `.md` file to match sanitized title (fallback `<id>.md`), preserving immutable `id` in `.scratchpad/tabs.json`.
2. **Content hash crate:** Approved — add `sha2` (pure Rust SHA-256) now.
3. **`active_tab_id` locality:** Approved — keep `active_tab_id` machine-local in `local-state.json`.
