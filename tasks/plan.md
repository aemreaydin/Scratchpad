# Implementation Plan: `sync-ui` (Phase 1, Step 3)

**Spec:** [spec/SPEC-sync-ui.md](../spec/SPEC-sync-ui.md)
**Capability Map:** [spec/capability-map-sync.md](../spec/capability-map-sync.md)
**Depends on:** `vault-storage` (`6cb38d2`), `sync-engine` (`abba5da`)

## Architecture Summary

Expose Phase 1 multi-device BYO folder sync, conflict resolution, and subtle micro-footer status inside Scratchpad's UI without altering single-machine `LocalOnly` speed or chrome, while keeping UI code free of direct filesystem/network I/O and reserving a code-only `HostedSyncUiController` slot for Phase 2.

```text
scratchpad-platform
  └── reveal_path_in_file_manager(&Path) -> bool
        ├── windows: ShellExecuteW("explore", path)
        ├── macos:   NSWorkspace::sharedWorkspace().openURL(fileURLWithPath)
        └── other:   false

scratchpad-storage
  └── VaultStorage
        ├── VaultSwitchMode::MergeIntoExisting (non-destructive merge; never overwrites target .md)
        ├── target_folder_has_existing_content(&Path) -> bool
        └── delete_tab_with_backup(tab_id) -> removes tab + .md + saves to <app_data_dir>/backups/deleted/

scratchpad-app
  ├── sync_service.rs
  │     ├── SyncUiSnapshot, ConflictSummary, TargetFolderConflict, SyncUiController, HostedSyncUiController
  │     ├── LiveSyncUiController (bridges SettingsView & ScratchpadView to SyncServiceHandle + SharedAppState)
  │     └── SyncService tracks last_synced_unix, latest SyncStatus, and unresolved_conflicts
  ├── settings_view.rs
  │     ├── SettingsSection::Sync (inserted between Appearance and ShortcutsPrivacy; slug "sync")
  │     ├── Workspace Folder group: path + badge, Move Notes to Folder…, inline non-empty target confirm
  │     │   ("Open existing folder instead" / "Merge into folder"), Open Existing Folder…, Reveal Folder,
  │     │   Reset to Default (with copy-back vs leave-in-place choice)
  │     ├── Sync Status group: mode, last synced relative time, Sync Now, conflict Alert (+ Open),
  │     │   FolderUnavailable Alert
  │     └── Optional Option<Arc<dyn HostedSyncUiController>> slot (renders nothing in Phase 1)
  ├── view/{mod.rs, render.rs}
  │     ├── Conflict tracking on ScratchpadView (unresolved_conflicts, dismissed_conflict_tabs)
  │     ├── Contextual Conflict Copy Banner above editor (only when active tab is a conflict copy):
  │     │   Open Original, Delete Conflict Copy (backed up), Dismiss
  │     └── Subtle clickable micro-footer badge (hidden in LocalOnly):
  │         Idle -> "Synced", Syncing -> "Syncing…", ConflictCount(n) -> "1 conflict"/"N conflicts",
  │         FolderUnavailable/Error -> "Sync paused"
  └── main.rs
        ├── Wire LiveSyncUiController into SharedAppState + open_or_focus_settings_window
        ├── Live reload of popup tabs/settings/themes + open settings_window on vault switch & SyncEvent
        ├── Open conflict tab callback from Settings -> Sync alert into popup window
        └── Native folder picker via gpui_kit's App::prompt_for_paths(PathPromptOptions)
```

## Key Design Decisions

1. **Zero new crates for folder picking or revealing:** Use `gpui_kit`'s built-in async `cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(...) })` on live runs (stubbed deterministically via `SyncUiController::pick_folder` in Tier 1 headless E2E), and add a safe native `reveal_path_in_file_manager` in `scratchpad-platform` using `ShellExecuteW` / `NSWorkspace::openURL` with zero shell string interpolation.
2. **Non-destructive vault switching:** `MoveExisting` checks `target_folder_has_existing_content` before moving. If the folder already contains `.md` files or `.scratchpad/`, `SettingsView` shows an inline confirmation card letting the user pick **Open existing folder instead** (`OpenExisting`) or **Merge into folder** (`MergeIntoExisting`, which copies current notes under unique non-colliding filenames and union-merges `tabs.json` without overwriting any target `.md` file or `settings.json`).
3. **Zero UI thread blocking:** Vault switching (`MoveExisting` / `OpenExisting` / `MergeIntoExisting` / `Reset`) and `Sync Now` run off the GPUI render thread on `SyncService`'s worker / background executor; UI shows a busy state and refreshes popup + Settings cleanly once complete.
4. **Conflict discovery & resolution:** Derive `unresolved_conflicts` from manifest tabs whose filenames match `*.conflict-*.md` (cross-referenced with `original_tab_id` from `SyncEvent::ConflictCreated` or filename stem matching), so conflicts remain discoverable even after app restart until the user deletes the conflict copy.
5. **Coverage guard parity:** Add `"Sync"` to `TRACKED_SETTINGS_SECTIONS` in `crates/scratchpad-app/tests/e2e/coverage_manifest.rs` and add `"sync"` to `SettingsSection::from_slug` so `UpdateHandoffReceipt` and `coverage_guard_settings_sections_and_update_states` stay green.
6. **Strict `ui-guard` & 28-theme parity:** Use semantic `cx.theme()` tokens exclusively (no hardcoded hex/RGB values) for the conflict banner and footer sync pill; verify WCAG AA + APCA contrast across all 28 themes and `accesskit` roles/labels.
7. **Phase 2 code slot only:** Reserve `Option<Arc<dyn HostedSyncUiController>>` in `SettingsView` with zero visible "Coming soon" or marketing text in Phase 1.

## Phases & Verification Gates

- **Task 1 — Platform & Storage Primitives:** `reveal_path_in_file_manager` (`scratchpad-platform`) + `VaultSwitchMode::MergeIntoExisting`, `target_folder_has_existing_content`, `delete_tab_with_backup` (`scratchpad-storage`).
  - Verify: `cargo test -p scratchpad-platform -p scratchpad-storage --locked`
- **Task 2 — `SyncUiController` Seam & `LiveSyncUiController`:** Types (`SyncUiSnapshot`, `ConflictSummary`, `SyncUiController`, `HostedSyncUiController`), conflict/timestamp tracking in `SyncService`, and `LiveSyncUiController` in `crates/scratchpad-app/src/sync_service.rs`.
  - Verify: `cargo test -p scratchpad-app --lib --locked`
- **Task 3 — Settings `Sync` Section (`SettingsView`):** `SettingsSection::Sync`, Workspace Folder & Sync Status groups, non-empty folder inline confirmation, reset choice, conflict alert with Open button, `FolderUnavailable` alert, `HostedSyncUiController` slot, live settings refresh method, and `TRACKED_SETTINGS_SECTIONS` update.
  - Verify: `cargo test -p scratchpad-app --lib --locked`
- **Task 4 — Popup Conflict Banner, Micro-Footer Sync Badge & `main.rs` Wiring:** Contextual conflict banner (`Open Original`, `Delete Conflict Copy`, `Dismiss`), clickable micro-footer status pill (hidden in `LocalOnly`), live `settings_window` refresh on `SyncEvent::SettingsReloaded`/`ThemesReloaded`/vault switch, open-tab focus bridge, and `prompt_for_paths` integration.
  - Verify: `cargo test -p scratchpad-app --tests --locked`
- **Task 5 — Tier 1 Headless E2E, Contrast/A11y, Tier 2 Live Driver & Full Quality Gates:** Add `crates/scratchpad-app/tests/e2e/sync_ui.rs` covering all flows, verify 28-theme contrast + `ui-guard` + `check-network-isolation.ps1` + `check-schema-changelog.ps1` + `cargo fmt --check` + Clippy (default & `driver`, `-D warnings`) + Tier 2 `e2e_driver` + cross-OS `#[cfg]` audit + release `--bench-latency`.
