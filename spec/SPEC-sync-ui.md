# Spec: `sync-ui` — V1

**Capability map:** [capability-map-sync.md](./capability-map-sync.md)
**Intent:** [multi-device-sync.md](../docs/intent/multi-device-sync.md)
**Depends on:** [SPEC-vault-storage.md](./SPEC-vault-storage.md), [SPEC-sync-engine.md](./SPEC-sync-engine.md)

## Objective

Expose Phase 1 multi-device folder sync and conflict handling in Scratchpad's UI without compromising the minimal, instant "type and close" writing surface — and provide a clean UI extension slot for Phase 2's Paid Hosted Sync account/sign-in flow.

Specifically:
1. Add a **Sync** section to `SettingsView` where users can inspect their active vault folder, move their current notes into a synced folder (Dropbox, OneDrive, iCloud Drive, Git repo), connect a second machine to an already-populated folder (`OpenExisting`), reveal the folder in Explorer/Finder, or reset to the default vault path.
2. Surface a non-intrusive conflict banner inside `ScratchpadView` whenever a conflict copy exists, letting users jump between the original note and conflict copy, keep one, or dismiss without digging through the filesystem.
3. Surface a subtle persistent `Synced` badge in the `22px` micro-footer whenever sync is active (custom folder or Phase 2 hosted sync), transitioning to `Syncing…`, `N conflicts`, or `Sync paused` when attention is needed (hidden in pure single-machine local default mode).
4. Abstract all OS folder picker / reveal / sync actions behind a `SyncUiController` trait (mirroring `UpdateController` and `SystemIntegrationController`) so every state and flow is fully testable in Tier 1 headless E2E and Tier 2 live driver tests.

## Tech Stack

- Rust `stable` (edition 2024), `scratchpad-app` (`gpui-kit` `1.0.0`), `scratchpad-platform` (folder reveal helper), `scratchpad-storage`
- Existing workspace dependencies only — zero new crates

## Commands

- Format: `cargo fmt --check`
- Lint: `cargo clippy --workspace --all-targets --locked -- -D warnings`
- Full Tests: `cargo test --workspace --locked`
- E2E Suite (Windows): `.\scripts\run-e2e.ps1 -Live`
- E2E Suite (macOS/Linux): `./scripts/run-e2e.sh --live`
- Latency/Memory Harness: `cargo run --release --bin scratchpad -- --bench-latency`

## Project Structure

```text
crates/scratchpad-app/src/
├── settings_view.rs          # Add SettingsSection::Sync + SyncUiController trait + Vault Folder & Sync Status groups + Phase 2 account slot
├── view/
│   ├── mod.rs                # Consume SyncEvent channel (TabReloaded, TabsReconciled, ConflictCreated, SettingsReloaded, ThemesReloaded, StatusChanged)
│   └── render.rs             # Non-blocking conflict banner on conflict tabs + quiet micro-footer sync/warning badge
├── sync_service.rs           # LiveSyncUiController implementation bridging SettingsView & ScratchpadView to SyncService
crates/scratchpad-platform/src/
├── lib.rs                    # reveal_path_in_file_manager(&Path) -> bool
├── windows/mod.rs            # ShellExecuteW / explorer.exe reveal (safe argument passing, no shell injection)
└── macos/mod.rs              # NSWorkspace activateFileViewerSelectingURLs / openURL
crates/scratchpad-app/tests/
└── e2e/sync_ui.rs            # Deterministic Tier 1 headless E2E tests using mock SyncUiController
```

## UI Design, Contracts & Code Style

### `SyncUiController` Seam (`settings_view.rs`)

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncUiSnapshot {
    pub vault_dir: PathBuf,
    pub is_custom_vault: bool,
    pub provider_kind: SyncProviderKind,
    pub status: SyncStatus, // Idle | Syncing | FolderUnavailable { reason } | ConflictCount(usize) | Error(String)
    pub last_synced_unix: Option<i64>,
    pub unresolved_conflicts: Vec<ConflictSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictSummary {
    pub conflict_tab_id: String,
    pub original_tab_id: Option<String>,
    pub conflict_file: String,
}

pub trait SyncUiController: Send + Sync {
    fn snapshot(&self) -> SyncUiSnapshot;
    fn pick_folder(&self) -> Option<PathBuf>; // Native OS folder dialog in live app; deterministic stub in tests
    fn switch_vault(&self, target: PathBuf, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String>;
    fn reset_to_default_vault(&self, mode: VaultSwitchMode) -> Result<SyncUiSnapshot, String>;
    fn trigger_reconcile(&self);
    fn reveal_vault_folder(&self) -> bool;
}
```

### Settings `Sync` Section (`SettingsSection::Sync`)
Placed cleanly in the existing `gpui_kit::component::setting::Settings` sidebar (between `Appearance` and `ShortcutsPrivacy`, or right after `General`):

1. **Workspace Folder (`SettingGroup`):**
   - Displays current vault folder path (truncated cleanly with full-path tooltip, accessible label, never logged on panic) and a compact badge (`Default` vs. `Custom Folder`).
   - Primary actions using `gpui_kit` `Button`:
     - **Move Notes to Folder…** (`VaultSwitchMode::MoveExisting`): opens native folder picker; if target folder already contains `.md` files or `.scratchpad/`, shows an inline confirmation choice ("Open existing folder instead" vs. "Merge into folder" — never silently overwrites).
     - **Open Existing Folder…** (`VaultSwitchMode::OpenExisting`): designed explicitly for **Machine B** setup (e.g., pointing a fresh Windows/macOS install at an existing `Dropbox/Scratchpad` or Git folder without overwriting remote notes with an empty `tab-1.md`).
     - **Reveal Folder**: opens `<vault_dir>` in Windows Explorer / macOS Finder.
     - **Reset to Default** (shown only when `is_custom_vault == true`): returns to `<app_data_dir>/vault` with choice to copy notes back or leave them in place.
2. **Sync Status (`SettingGroup`):**
   - Current mode (`Local folder` / `Custom folder (Dropbox, Git, etc.)`), last reconciled time, and a **Sync Now** button.
   - If `unresolved_conflicts` is non-empty: renders an `Alert` (`AlertVariant::Warning`) listing conflict copies with one-click **Open** button (focuses the conflict tab in the main popup).
   - If `FolderUnavailable`: renders an `Alert` (`AlertVariant::Danger`) explaining that the chosen folder is currently unreachable (e.g., unmounted drive / paused cloud mount) and confirming local edits remain safely durable in the local WAL until the folder returns.
3. **Phase 2 Hosted Sync Slot (code-level extension point):**
   - `SettingsView` reserves an optional `Option<Arc<dyn HostedSyncUiController>>` slot inside `SettingsSection::Sync` so Phase 2 drops in the "Scratchpad Sync Account" group (Sign in / Plan / Synced devices / Sign out) without restructuring Settings navigation or layout.

### Popup Main View (`ScratchpadView` in `view/render.rs`)
- **Minimal chrome when idle:** When sync is not configured (`LocalOnly`), the popup looks identical to v0.9.1. When sync is active (`FolderByo` or `Hosted`), only the subtle `Synced` footer badge is shown while idle.
- **Conflict Copy Banner (contextual, non-blocking):**
  - Rendered above the editor body (same compact visual grammar as `setup-attention-banner`) **only** when the currently active tab is a conflict copy (`*.conflict-*.md` or registered in `unresolved_conflicts`).
  - Copy: *"Conflict copy from offline edit — review and merge into `<original>`."*
  - Actions: **Open Original** (switches tab), **Delete Conflict Copy** (after user finishes copying lines — removes conflict tab + backs up to `backups/deleted/`), **Dismiss**.
- **Micro-Footer (`22px` `scratchpad-footer`):**
  - Hidden when `provider_kind == LocalOnly`.
  - When sync is active (`FolderByo` or `Hosted`), displays a subtle clickable status badge:
    - `Idle` → `"Synced"` (click opens `SettingsSection::Sync`)
    - `Syncing` → `"Syncing…"` (brief, non-distracting)
    - `ConflictCount(n)` → `"1 conflict"` / `"N conflicts"` (click jumps straight to the first conflict tab)
    - `FolderUnavailable` / `Error` → `"Sync paused"` (click opens `SettingsSection::Sync`)
- **Live Reload UX (`view/mod.rs`):**
  - `SyncEvent::TabReloaded`: updates `SlotDocument` in place, clamps caret/selection safely, triggers repaint without stealing OS focus.
  - `SyncEvent::SettingsReloaded`: applies updated `PortableSettings` (theme, font size/weight/family via `"system"` resolution, content max width) immediately across both popup and open Settings window without touching local window geometry or corner.
  - `SyncEvent::ThemesReloaded`: refreshes the custom theme catalog from `<vault_dir>/.scratchpad/themes/` and re-resolves active `ThemeId`.

### Accessibility & Theme Parity
- Every new button, alert, banner, and footer pill MUST carry explicit `accesskit` roles/labels, keyboard navigation (`Tab`/`Enter`/`Escape`), and satisfy WCAG/APCA contrast invariants across all 28 bundled themes (including `high_contrast`) and `reduced_motion`.
- Respect `UpdateHandoffReceipt` (`settings_section: Some("sync")`) cleanly.

## Testing Strategy

- **Tier 1 headless E2E (`crates/scratchpad-app/tests/e2e/sync_ui.rs`):**
  - Open Settings → navigate to `Sync` → `MoveExisting` flow updates displayed path and badge.
  - `OpenExisting` flow (Machine B attach) reloads remote tabs & portable settings without losing local window bounds.
  - Conflict creation triggers conflict banner on the conflict tab + footer conflict pill; clicking **Open Original** switches tabs; clicking **Delete Conflict Copy** removes the conflict tab and clears the pill.
  - `FolderUnavailable` state displays warning alert and `"Sync paused"` footer pill while keeping editor typing 100% responsive.
  - Settings reload + custom theme reload propagate live without restarting the app.
- **Theme & contrast regression tests (`crates/scratchpad-app/src/theme.rs`):**
  - Verify banner/pill tokens meet WCAG AA + APCA contrast across all 28 themes.
- **Tier 2 live driver E2E (`.\scripts\run-e2e.ps1 -Live` / `./scripts/run-e2e.sh --live`):**
  - Verify real popup + Settings window open/navigate/sync-reload under live GPUI driver.

## Boundaries

- **Always:**
  - Keep `ScratchpadView` and `SettingsView` UI code strictly free of direct filesystem/network I/O — go through `SyncUiController` / `SyncService` channels.
  - Keep `accesskit` semantics, keyboard shortcuts, and 28-theme contrast parity intact.
  - Pass folder reveal paths safely via native OS APIs (never shell string interpolation).
  - Run `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, and E2E verification.
- **Ask first:**
  - Adding any new UI dialog/modal primitives or third-party dialog crates (use `gpui_kit`'s native `prompt_for_paths` first).
  - Showing any marketing/upsell UI for Phase 2 Paid Sync before Phase 2 is built.
- **Never:**
  - Block the GPUI render/keystroke thread waiting on folder copy, migration, or sync reconciliation.
  - Silently overwrite an existing folder's `.md` notes when the user picks a non-empty target folder.
  - Expose raw filesystem paths or note contents in panic output.

## Success Criteria

1. A user on Machine A can open Settings → Sync → **Move Notes to Folder…**, pick a Dropbox/OneDrive/Git folder, and see their `.md` notes and `.scratchpad/` files moved cleanly with zero app restart required.
2. A user on Machine B can open Settings → Sync → **Open Existing Folder…**, pick that same synced folder, and immediately see Machine A's notes, tab order, portable settings, and custom themes while keeping Machine B's own window position/corner.
3. When an offline conflict occurs, the conflict copy opens in the tab bar with a clear contextual banner (**Open Original** / **Delete Conflict Copy**) and a clickable `"1 conflict"` footer pill.
4. When sync is active and idle, the micro-footer shows a subtle clickable `"Synced"` badge (hidden in pure `LocalOnly` mode).
5. If the chosen sync folder becomes temporarily unavailable, the user can keep typing/closing normally while seeing a clear non-blocking `"Sync paused"` indicator.
6. All Tier 1 headless E2E, Tier 2 live driver E2E, 28-theme contrast tests, Clippy `-D warnings`, and `--bench-latency` checks pass.

## Out of Scope (Deferred)

- **Hosted sync sign-in/signup/billing/device-list UI:** Implemented inside the reserved `HostedSyncUiController` slot in `SPEC-hosted-sync.md` (Phase 2).
- **Side-by-side inline diff viewer for conflicts:** Deferred to V2 (Phase 1 provides instant switching between original and conflict copy tabs, keeping the popup compact and simple).
- **Multi-vault quick switcher (switching between multiple vaults daily):** Deferred to V2 (Phase 1 supports one active vault folder per machine, changeable in Settings).

## Open Questions

None — all resolved:
1. **Phase 2 placeholder in Phase 1 Settings:** Approved — keep Phase 1 UI free of "Coming soon" text and reserve only the internal `HostedSyncUiController` code slot.
2. **Micro-footer indicator when idle:** Approved — show a subtle persistent `"Synced"` badge whenever sync is active (`FolderByo` / `Hosted`), hidden in `LocalOnly` mode.
