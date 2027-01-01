# Tasks: `sync-ui` (Phase 1, Step 3)

**Plan:** [tasks/plan.md](./plan.md)
**Spec:** [spec/SPEC-sync-ui.md](../spec/SPEC-sync-ui.md)

- [x] **Task 1: Add safe folder reveal in `scratchpad-platform` and non-destructive merge/delete helpers in `scratchpad-storage`**
  - Implement `reveal_path_in_file_manager(&Path) -> bool` in `crates/scratchpad-platform/src/{lib.rs, windows/mod.rs, macos/mod.rs, portable_adapter.rs}` using native APIs (`ShellExecuteW` `"explore"` on Windows, `NSWorkspace::openURL` with `fileURLWithPath` on macOS) with directory validation and zero shell interpolation.
  - Add `VaultSwitchMode::MergeIntoExisting`, `VaultStorage::target_folder_has_existing_content(&Path) -> bool`, `VaultStorage::delete_tab_with_backup(&str) -> StorageResult<Option<PathBuf>>`, and `VaultStorage::list_conflict_tabs()` in `crates/scratchpad-storage/src/{vault.rs, vault_model.rs, lib.rs}`.
  - Unit tests: invalid/missing folder reveal returns `false`; `MergeIntoExisting` preserves existing target `.md` notes and merges local notes under unique names without overwriting; `delete_tab_with_backup` removes conflict tab & `.md` and writes backup under `<app_data_dir>/backups/deleted/`.
  - **Verify:** `cargo test -p scratchpad-platform -p scratchpad-storage --locked`

- [x] **Task 2: Define `SyncUiController` seam, `HostedSyncUiController` slot, and `LiveSyncUiController`**
  - Add `SyncUiSnapshot`, `ConflictSummary`, `SyncUiController`, and `HostedSyncUiController` (code-only Phase 2 extension trait) in `crates/scratchpad-app/src/sync_service.rs` (re-exported for `settings_view.rs` & E2E tests).
  - Track `last_synced_unix`, latest `SyncStatus`, and `unresolved_conflicts` inside `SyncService` / shared snapshot state updated on every reconcile & vault switch.
  - Implement `LiveSyncUiController` bridging `SettingsView` & `ScratchpadView` to `SyncServiceHandle`, `SharedAppState`, and `scratchpad_platform::reveal_path_in_file_manager` (non-blocking switch/reconcile).
  - Unit tests for `LiveSyncUiController` snapshot accuracy, conflict discovery, and non-empty target detection.
  - **Verify:** `cargo test -p scratchpad-app --lib --locked`

- [x] **Task 3: Implement `SettingsSection::Sync` in `SettingsView` and update E2E coverage manifest**
  - Add `SettingsSection::Sync` (slug `"sync"`, label `"Sync"`) between `Appearance` and `ShortcutsPrivacy` in `crates/scratchpad-app/src/settings_view.rs` and add `"Sync"` to `TRACKED_SETTINGS_SECTIONS` in `crates/scratchpad-app/tests/e2e/coverage_manifest.rs`.
  - Add `sync_controller: Arc<dyn SyncUiController>`, optional `hosted_sync_controller: Option<Arc<dyn HostedSyncUiController>>`, and `on_open_tab` callback to `SettingsView` (updating call sites in `main.rs` and `tests/e2e/main.rs`).
  - Build **Workspace Folder** group: truncated path + tooltip + `Default`/`Custom Folder` badge, **Move Notes to Folder…** (with inline non-empty folder confirmation: **Open existing folder instead** / **Merge into folder** / **Cancel**), **Open Existing Folder…**, **Reveal Folder**, and **Reset to Default** (shown only when custom vault, with inline choice to copy notes back or leave in place).
  - Build **Sync Status** group: mode text, relative last-synced timestamp, **Sync Now**, `AlertVariant::Warning` for unresolved conflicts with one-click **Open**, and `AlertVariant::Danger` for `FolderUnavailable`.
  - Render Phase 2 `HostedSyncUiController` group only when `Some(...)` (renders nothing in Phase 1).
  - Add `SettingsView::apply_external_settings_update` / `refresh_sync_snapshot` so live `SyncEvent::SettingsReloaded` / `ThemesReloaded` / `StatusChanged` update an open Settings window immediately.
  - **Verify:** `cargo test -p scratchpad-app --lib --locked`

- [x] **Task 4: Add contextual conflict banner, micro-footer sync badge, and full `main.rs` wiring**
  - Update `ScratchpadView` (`crates/scratchpad-app/src/view/mod.rs`) to track `sync_provider_kind`, `unresolved_conflicts`, and `dismissed_conflict_tabs`, plus actions: `open_conflict_original`, `delete_active_conflict_copy` (calls storage backup delete off UI thread + refreshes workspace), `dismiss_conflict_banner`, and `focus_tab_by_id`.
  - Render non-blocking `conflict-copy-banner` (`accesskit::Role::Alert`) above the editor canvas in `crates/scratchpad-app/src/view/render.rs` only when the active tab is a conflict copy (not dismissed): **Open Original**, **Delete Conflict Copy**, **Dismiss**.
  - Render clickable micro-footer sync badge (`footer-sync-badge`) in `scratchpad-footer` when `sync_provider_kind != LocalOnly`: `"Synced"` (`Idle` → opens `SettingsSection::Sync`), `"Syncing…"` (`Syncing`), `"1 conflict"` / `"N conflicts"` (`ConflictCount(n)` → jumps to first conflict tab), `"Sync paused"` (`FolderUnavailable` / `Error` → opens `SettingsSection::Sync`).
  - Wire `LiveSyncUiController`, native `cx.prompt_for_paths` folder picker, post-switch live popup+Settings reload (tabs + portable settings + custom themes without altering local window bounds/corner), `on_open_tab`, and `SyncEvent` forwarding to open `settings_window` in `crates/scratchpad-app/src/main.rs`.
  - **Verify:** `cargo test -p scratchpad-app --tests --locked`

- [x] **Task 5: Add Tier 1 E2E `sync_ui.rs`, verify 28-theme contrast, Tier 2 driver, and all release gates**
  - Create `crates/scratchpad-app/tests/e2e/sync_ui.rs` (wired into `tests/e2e/main.rs`) with mock `SyncUiController` covering: Settings → `Sync` navigation, `MoveExisting` empty & non-empty conflict confirmation (`OpenExisting` + `MergeIntoExisting`), `OpenExisting` Machine B attach preserving local bounds, `Reset to Default`, conflict banner (**Open Original**, **Delete Conflict Copy**, **Dismiss**) + footer pill transitions (`LocalOnly` hidden, `Synced`, `Syncing…`, `1 conflict`, `Sync paused`), `FolderUnavailable` typing responsiveness, and live settings/theme reload.
  - Verify semantic theme tokens pass 28-theme contrast tests & `ui-guard`.
  - Run full checks: `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo clippy -p scratchpad-app --features driver --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo test -p scratchpad-platform --test win32_platform --locked`, `cargo test -p scratchpad-app --features driver --test e2e_driver --locked`, `scripts/check-network-isolation.ps1`, `scripts/check-schema-changelog.ps1`, manual cross-OS `#[cfg]` audit, and release `--bench-latency`.
