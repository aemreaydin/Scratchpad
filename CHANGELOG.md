# Changelog

All notable changes to Scratchpad are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [0.10.0] - 2027-01-01

### Added
- **Two-root plain-Markdown vault storage (`VaultStorage`) & lossless v1 migration:** stores notes as plain `.md` files with portable `.scratchpad/{tabs.json,settings.json,themes/}` separated from machine-local WAL/backups/window state, preserves immutable tab IDs on rename, and supports Windows Cloud Filter reparse tags while still rejecting symlinks and junctions.
- **Sync engine & live vault watcher (`sync-engine`):** 3-way SHA-256 reconciliation (`SyncProvider` / `FolderSyncProvider`), collision-free conflict copy creation (`*.conflict-*.md`) instead of silent overwrites, `tabs.json` set-union merging, `notify`-backed debounced folder watching with self-write echo suppression, and live reload of tabs, portable settings, and custom themes without stealing focus.
- **Sync settings & conflict UI (`sync-ui`):** new Settings → **Sync** section with native folder picker (**Move Notes to Folder…** with non-empty folder protection and merge/open choices, **Open Existing Folder…**, **Reveal Folder**, **Reset to Default**, **Sync Now**, conflict and folder-unavailable alerts), contextual conflict copy banner (**Open Original**, **Delete Conflict Copy** with backup, **Dismiss**), and subtle clickable micro-footer status badge (`Synced`, `Syncing…`, `N conflicts`, `Sync paused`, hidden in local-only mode).

### Fixed
- **Theme polarity switch color clobber:** separated `gpui-component` mode polarity switch from custom palette application in `Theme::sync_component_theme` so switching from a light theme (e.g. `paper`) back to a dark theme (e.g. `ayu_dark`) preserves exact theme colors.

## [0.9.1] - 2026-12-31

### Fixed
- **Markdown serialization round-trip edge cases:** emitted `***` horizontal rules after invalid `LinkRefDef` and `HtmlBlock` paragraph fallbacks (preventing Setext H2 reparse) and escaped unescaped `|` in paragraph fallbacks immediately following GFM tables.

## [0.9.0] - 2026-12-27

### Added
- **Full CommonMark, GFM, and Extended Markdown parity:** GFM tables with column alignment and pipe-safe serialization, inline and display LaTeX math (`$...$` / `$$...$$`) with native math layout and rendering, GFM callouts/alerts (`> [!NOTE]` / `TIP` / `IMPORTANT` / `WARNING` / `CAUTION`), nested blockquotes, Setext headings, reference-style links (`[text][ref]` / `[ref]: url`), inline images, emoji shortcodes (`:shortcode:`), hard line breaks, multi-paragraph footnote continuations, and raw HTML blocks/inlines.

### Fixed
- **Markdown serialization round-trip edge cases:** absorbed adjacent depth-1 blockquotes in callout runs, escaped bullet-list thematic-break/table-delimiter bodies after leading whitespace, and matched invalid `LinkRefDef` fallback dollar escaping to `Paragraph` rules.
- Resolved Linux clippy `needless_bool` warning in platform symlink check.

## [0.8.1] - 2026-12-24

### Added
- **Layered E2E test suite & CI guards:** headless full-stack Tier 1 suite (`crates/scratchpad-app/tests/e2e/`), `proptest` idempotency/undo/multi-tab checks, live compiled-binary `e2e_driver` suite (`--features driver`), automated keymap/section/update-state coverage guards, and unified `scripts/run-e2e.{ps1,sh}` entrypoints.

### Fixed
- **Security & storage hardening:** rejected backslashes and bidi/zero-width format chars in external URLs, tightened `is_allowed_update_url` (`/releases` boundary and `..` rejection), bounded snapshot/file reads (`MAX_DOC_BYTES`), checked directory reparse points before creation, skipped reparse-point backups, PID-suffixed quarantine names, capped/sanitized `TabManifest` and custom theme labels, freed `HGLOBAL` on Windows clipboard errors, and kept `InlineMarks::CODE` intact during range link application.
- **Reliability & accessibility:** per-tab/per-op save generation ordering, `status_gen`-guarded status pill timers, gated editor-mutating actions while popovers are open, avoided adjacent link prefill inside inline code, restricted update handoff restore to `Updated`/`InstallFailed`, and added missing AccessKit roles, labels, and High Contrast `2 px` borders.
- Widened the storage urgent-flush CI timing budget to avoid Windows runner flakes.

## [0.8.0] - 2026-12-24

### Added
- **Extended Markdown syntax:** keystroke & bare-EOL checklists (`- [ ] `, `* [ ] `, `+ [ ] `, `[ ] `, `[] `, bullet→checkbox), angle-bracket URL/email autolinks (`<https://…>`, `<user@example.com>`) and 0–3-space code fences, `==highlight==`, `~subscript~`, and `^superscript^` with 3-pass paint order & 28-theme WCAG contrast tokens, definition lists (`: `), and atomic `[^id]` footnotes with `Cmd/Ctrl+Click` / `Cmd/Ctrl+Enter` jump and `Cmd/Ctrl+[` back-jump.
- **Smart Markdown paste & link UX:** formatted Markdown paste (`<= 512 KiB`) with safe mid-paragraph block splicing, URL-wrap paste over non-code selections, zero-alloc footer link hover preview, and pre-filled `Cmd/Ctrl+K` Link pill.

### Changed
- Modularized `markdown`, `editor`, `editor_element`, and `view` into focused submodules with zero public API changes.
- Surfaced explicit Link pill context/scheme error messages and `16 MB` tab-limit feedback across editing actions (`Enter`, `Shift+Enter`, `Paste`, `PasteRaw`, IME, `Tab`, inline mark toggles, and block toggles).

### Fixed
- Hardened inline scanners to strict linear time ($O(n)$) with bounded 65-byte footnote scans and a monotonic link URL breaker cursor.
- Enforced an `8192`-byte URL length cap (including angle-bracket email autolinks) with compile-time `scratchpad-core` / `scratchpad-platform` parity.
- Fixed exact `16 MB` `CheckedEdit` rollback, deferred undo ordering at `MAX_UNDO_ENTRIES = 256`, per-Space autolink preflight, `CodeBlock` footnote clearing, `[^id]:` paragraph round-trip escaping, and rejected collapsed-caret link insertion inside inline code.

## [0.7.0] - 2026-12-23

### Added
- **Ceramic Tri-Fold brand identity & cross-platform icon pack:** reproducible generator (`scripts/generate-icons.py`), 16-bit zero-banding app icons (`scratchpad.svg`, `scratchpad.icns`, multi-DPI `scratchpad.ico`), Linux Freedesktop `hicolor` app icons (`scalable` + `16–512 px` wired into `Packager.toml`), and refreshed `design/exports/` brand sheets + primary-source iconography research (`design/exports/logo-icon-research.md`).
- **Cross-platform system tray icons:**
  - **macOS:** embedded `@1x`/`@2x`/`@3x` `18×18pt` monochrome template PNGs (`NSImage.setTemplate(true)`) with unit test coverage (`macos_status_bar_template_icon_loads_multiscale_reps`).
  - **Windows 11:** theme-aware Fluent monochrome tray icons (Resource ID `2` white for dark taskbar, ID `3` obsidian for light taskbar, with fallback to ID `1` and live `WM_SETTINGCHANGE` refresh).
  - **Linux:** Freedesktop/GNOME/KDE auto-recoloring symbolic tray SVG (`scratchpad-tray-symbolic.svg`) plus pre-tinted dark/light PNGs (`16–44 px`).

## [0.6.0] - 2026-12-23

### Changed
- Grouped the main popup app bar `+` button beside the tab strip separated from Settings and the window drag handle by a 16 px group gap, aligned horizontal chrome insets onto shared 12 px / 20 px rails, and eliminated the 2 px-to-1 px bottom-border step under `TabBar::underline()`.
- Unified Appearance theme grid gutters (`4 px` inner / `12 px` outer), partitioned Keybinds into `Window`, `Tabs`, and `Editor` groups, consolidated Updates card state mapping into `UpdateCardModel`, and replaced nested bordered status/version pills with tonal chips.
- Widened cross-family list and blockquote transition margins (`≤ 0.36×` inner/outer), unified consecutive blockquote bars, and replaced the horizontal bar in checked checklist boxes with a rounded vector checkmark (`✓`).

### Fixed
- Raised WCAG `1.4.11` control contrast (`≥ 3:1` across all 28 themes) on unchecked `Switch` tracks, checked/unchecked `Switch` thumbs, `#updates-progress-bar`, and unselected Appearance theme radio cards, plus WCAG `1.4.3` contrast on the macOS `Ready` status chip.
- Kept the active popup window focus ring lit when inline popovers or descendant controls hold focus, and matched High Contrast `2 px` border width on `#popover-*`.
- Enforced a single primary CTA peak per action zone on macOS Permissions and Updates, demoted `"Cancel"` to `.outline()`, and removed duplicate release links and dead secondary action handling.

## [0.5.0] - 2026-12-22

### Added
- Atomic post-update handoff receipt, Windows tray notification, state preservation (active tab, cursor, selection, scroll, pinned window, settings), and stale staging cleanup across upgrades (`9d5ff1a`).
- Shared release gate module (`scripts/lib/release-common.psm1`) and CLI (`scripts/release-ops.ps1`) consolidating version, SemVer, `Info.plist`, `CHANGELOG.md`, `SHA256SUMS.txt`, UI token guard, and `TRUSTED_MANIFEST_KEYS` verification.
- Extracted `scratchpad-storage::paths` for platform-native data directory resolution and added regression tests for `indent()` redo preservation, Turkish `İ` casefold search, and unsafe Markdown link rejection.

### Changed
- Un-gated pure `scratchpad-platform::update` modules across all targets, removing the drifted Linux stub in `update_service.rs` and `#[cfg]` forks in `main.rs` / `settings_view.rs`, and unified shared update backend helpers (`sanitize_etag`, `is_rate_limit_response`, `ensure_safe_dir_with`, `remove_file_best_effort_with`).
- Consolidated `scratchpad-storage` locking (preserving `AlreadyLocked { pid }`), backup recovery, reserved device names, title normalization, and lazy `flush_all_urgent` store opening.
- Hardened `check-network-isolation.ps1` across all workspace crates (including `build` deps, `build.rs`, and `tests/`), fail-closed `--offline`, PFX thumbprint checks in `sign-windows.ps1`, `TRUSTED_MANIFEST_KEYS` verification in `manifest-signing.ps1`, `--locked` and `REQUIRE_SIGNING` guards in `bundle-macos.sh`, and cached `cargo-packager` with draft-first attestation ordering in `release.yml`.

### Fixed
- Prevented `indent()` at `MAX_LIST_INDENT` from pushing a no-op undo snapshot and clearing redo history.
- Fixed multi-character Unicode casefold matching (e.g. Turkish `İ`) in `find_matches`.
- Enforced `is_safe_url` (scheme plus control/NUL char rejection) in `parse_link_at` and made `PointerGestureMachine` double-click fields private behind clamping setters.

## [0.4.1] - 2026-12-21

### Added
- Automated ad-hoc signed macOS Apple Silicon (`arm64`) `.dmg` release packaging (`Scratchpad-0.4.1-macos-arm64.dmg`) with `SHA256SUMS`, provenance attestation, and signed `update-manifest.json` (`mac_os_dmg` / `aarch64`) entries.

## [0.4.0] - 2026-12-21

### Added
- Signed, zero-telemetry update subsystem in `scratchpad-platform::update` using native OS HTTPS (`WinHTTP` on Windows, ephemeral `NSURLSession` on macOS) and OS-native ECDSA P-256 + SHA-256 manifest verification (`BCrypt` / `Security.framework`) with Authenticode (`WinVerifyTrust`) and macOS `SecStaticCode` verification helpers.
- `Updates` section in Settings with an explicit state machine, install-mode detection (NSIS, portable, `.app` bundle, dev), keyboard/screen-reader navigation, and safe browser fallback for portable/macOS/dev builds.
- CI guards rejecting network crates in `scratchpad-core` / `scratchpad-storage` and enforcing signed `update-manifest.json` + `update-manifest.json.sig` emission/self-verification in `release.yml`.

### Changed
- Migrated UI to `gpui-kit 1.0.0` with updated Settings layout and semantic theme tokens.
- Bumped `SETTINGS_SCHEMA_VERSION` from `1` to `2` to persist update preferences and anti-rollback high-water marks (`auto_check_updates`, `prerelease_updates`, `skipped_update_version`, `last_update_check_unix`, `last_update_etag`, `last_seen_manifest_seq`, `last_seen_manifest_timestamp`). Seamless forward migration: `#[serde(default)]` populates defaults for v1 metadata files with `auto_check_updates = false` and `prerelease_updates = false`; older v1 readers ignore unknown fields safely.

## [0.3.0] - 2026-12-20

### Added
- Unified pointer and selection gesture state machine (`crates/scratchpad-core/src/pointer.rs`) with explicit hit-region classification (`EditorHitRegion`), cursor mapping (`EditorCursor`), multi-click word/line selection, Shift+click extension, edge auto-scrolling, and `CancelReason::Blur` cancellation.
- Cross-platform OS double-click metrics (`double_click_metrics_for_dpi`) via `scratchpad_platform::current` on Windows (`GetDoubleClickTime` / `GetSystemMetricsForDpi`) and macOS (`NSEvent::doubleClickInterval` + DPI-scaled `4pt` tolerance), with DPI-scaling tests on both platforms.
- Expanded pointer gesture and Unicode word-boundary property tests (`proptest_editor.rs`) and Win32 resize-cancel tests (`win32_platform.rs`).

### Fixed
- Used platform-appropriate link modifier (`Cmd` on macOS, `Ctrl` on Windows) for both link hover cursor hitboxes and click activation via `link_modifier_held`.
- Cleared IME marked text on selection range changes and checklist toggles, and canceled Win32 size-move state cleanly on `WM_CAPTURECHANGED`, `WM_CANCELMODE`, and `WM_KILLFOCUS`.
- Preserved macOS `coord_scale`, launch blur-suppression grace window, and `capture_any_mouse_down` pinned-window focus activation alongside pointer gesture cancellation.

## [0.2.0] - 2026-12-20

### Added
- Native macOS support (`crates/scratchpad-platform/src/macos/`) with menu bar `NSStatusItem` template icon, Carbon global shortcut (`⌃⌥Space`, zero Input Monitoring permission), Unix socket single-instance IPC, native `SMAppService` Login Items with LaunchAgent fallback, Accessibility permission prompt & live Permissions UI, `.icns` icon, `Info.plist`, and signed `.app` bundling script (`scripts/bundle-macos.sh`).
- Crash-safe macOS storage in `~/Library/Application Support/Scratchpad` with `0o700`/`0o600` permissions, `F_FULLFSYNC`, parent-directory `fsync`, and `flock` single-writer exclusivity.
- macOS CI job (`check-macos`) in `.github/workflows/ci.yml` and scoped `CLAUDE.md` + `docs/engineering-harnesses.md` agent docs.

### Fixed
- Enabled `gpui_platform` `font-kit` feature so macOS renders system fonts cleanly instead of falling back to `NoopTextSystem`.
- Kept Scratchpad visible on initial launch, matched native `NSWindow` rounded corner radius (`_cornerRadius`), and switched macOS popup to `WindowKind::Normal` with click activation and a clickable `Pinned ×` badge so pinned unfocused windows reliably regain focus.
- Derived tab titles strictly from Markdown headings (otherwise `Untitled`), added placeholders for empty headings, reset full-document deletes to `Paragraph`, and allowed `# ` / `## ` / `### ` re-triggers on headings.

## [0.1.0] - 2026-12-19

### Added
- Initial Windows-first GPUI WYSIWYG Markdown scratchpad with dynamic tabs, soft wrapping, draggable heading tabs, corner placement, and unrestricted popup resizing.
- Crash-safe local persistence in `%LOCALAPPDATA%\Scratchpad` using `SPWL` WAL v1, snapshot v1, settings schema v1, and manifest schema v1.
- System tray presence, custom icon, global hotkey (`Ctrl+Alt+Space`), launch-at-login (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Scratchpad`), and Settings UI.
- Automated Windows release pipeline with single-source versioning, PE `VERSIONINFO`, Inno Setup per-user installer, portable zip, PDB archival, `SHA256SUMS.txt`, provenance attestation, and storage compatibility guards.
