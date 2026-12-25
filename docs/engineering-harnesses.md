# Engineering Harnesses & Security Reference

On-demand reference for Scratchpad's custom test harnesses, CI gates, and security/durability entry points. For day-to-day rules and commands, see [CLAUDE.md](../CLAUDE.md) and the scoped platform `CLAUDE.md` files.

## Custom Verification Harnesses

Standard unit and property tests run under `cargo test --workspace --locked`. Harnesses with non-obvious mechanics or separate entry points:

| Harness | Entry Point | Purpose & Non-Obvious Behavior |
|---|---|---|
| Live GUI/font/latency benchmark | `cargo run --release --bin scratchpad -- --bench-latency` ([main.rs](../crates/scratchpad-app/src/main.rs)) | Bypasses single-instance lock & hotkey service; asserts `all_font_names().len() > 0` (catches missing `font-kit`) and reports cold launch, warm toggle p50/p99, working set, and 2s idle CPU. |
| Storage v1 binary compatibility | [compat_v1.rs](../crates/scratchpad-storage/tests/compat_v1.rs) | Replays checked-in binary fixtures under `crates/scratchpad-storage/tests/fixtures/v1/` (marked `binary` in `.gitattributes`) including uncheckpointed `SPWL` WAL recovery. |
| Storage fault-injection seam | [fault_injection.rs](../crates/scratchpad-storage/tests/fault_injection.rs) | Wraps `FsOps`/`WalHandle` via `SpyFs`/`SpyWal` (Win32 error codes on Windows, POSIX `EBUSY`/`ENOSPC`/`EIO` on Unix) to test torn WAL frames, rename-before-truncate ordering, sharing retries, AV locker races, and migration rollback. |
| Windows hard-kill crash harness | [crash_harness.rs](../crates/scratchpad-storage/tests/crash_harness.rs) | Windows-only; spawns self-re-exec `#[ignore]` workers (`__crash_worker`, `__migration_crash_worker`), reads binary `SACK` acks over stderr, and hard-kills via `TerminateProcess(0xDEAD)` to verify zero acknowledged data loss. |
| Windows NSIS lifecycle harness | [verify-installer-lifecycle.ps1](../scripts/verify-installer-lifecycle.ps1) | End-to-end silent install (`/S /DESKTOP=1`) → running in-place upgrade (checks sentinel data, PE version, `Run` key preservation) → silent uninstall (`/S _?=$InstallDir`). |
| Tier 1 headless E2E & drift guard | [crates/scratchpad-app/tests/e2e/](../crates/scratchpad-app/tests/e2e/main.rs) | Full-stack `#[gpui_kit::test]` driving real `ScratchpadView`, two-window `SettingsView`, `WysiwygEditorElement` layout/hit-testing, `TestInput` IME, `proptest` idempotency/undo/multi-tab checks, adversarial linear-time DoS budgets, binary `--version`/`-V` checks, hermetic `WindowController` URL/clipboard capture, and source-parsed drift guards for keymap actions, `SettingsSection`, and `UpdateState`. |
| Tier 2 live compiled-binary GUI E2E | [e2e_driver.rs](../crates/scratchpad-app/tests/e2e_driver.rs) | `required-features = ["driver"]`; spawns `CARGO_BIN_EXE_scratchpad` with `--data-dir <TempDir>` and `GPUI_KIT_DRIVER=stdin` (debug+`driver` isolation skips `SingleInstanceGuard`, `HotkeyService`, auto-update network, focus steal, blur-hide, and idle teardown). Verifies typing, popovers, Link-pill security rejection, multi-tab create/rename, Settings window, clean `quit`, cold restart persistence, and failure screenshot capture to `target/e2e-artifacts/` (macOS/Linux offscreen renderer; Windows has no offscreen renderer in `gpui-kit`). |
| Unified E2E runner | [run-e2e.sh](../scripts/run-e2e.sh) / [run-e2e.ps1](../scripts/run-e2e.ps1) | Runs formatting, `ui-guard`, `check-network-isolation`, Clippy (default + `--features driver`), Tier 1 + workspace tests, optional `--live`/`-Live`, and optional `--bench`/`-Bench`. |

## CI & Schema Gates ([.github/workflows/ci.yml](../.github/workflows/ci.yml))

- **Schema changelog guard:** [check-schema-changelog.ps1](../scripts/check-schema-changelog.ps1) compares `WAL_VERSION`/`SNAPSHOT_VERSION` ([format.rs](../crates/scratchpad-storage/src/format.rs)) and `SETTINGS_SCHEMA_VERSION`/`MANIFEST_SCHEMA_VERSION` ([workspace_store.rs](../crates/scratchpad-storage/src/workspace_store.rs)) against `BaseRef` (or [schema-versions.baseline.json](../scripts/schema-versions.baseline.json)) and fails unless the top `CHANGELOG.md` section names the constant and documents migration.
- **Six-surface version check:** [verify-release-versions.ps1](../scripts/verify-release-versions.ps1) validates zero drift across `Cargo.toml`, `scratchpad.exe` PE `VERSIONINFO`, `scratchpad --version`, `Packager.toml` + NSIS installer PE, `CHANGELOG.md`, and git tag `v<ver>`.
- **Release readiness (PRs to `master`):** [check-release-readiness.ps1](../scripts/check-release-readiness.ps1) enforces valid strictly increasing SemVer, `Cargo.lock` sync across all 4 crates, `Packager.toml` match, non-empty top `## [<ver>]` changelog section, unused `v<ver>` tag, and schema changelog guard.

## Security & Durability Source Anchors

- **Privacy panic hook:** `install_privacy_panic_hook()` in [main.rs](../crates/scratchpad-app/src/main.rs) (logs `<file>:<line>:<col>` only).
- **External URL allowlist:** `is_allowed_external_url()` in [scratchpad-platform/src/lib.rs](../crates/scratchpad-platform/src/lib.rs) (`https://`, `http://`, `mailto:`, zero control chars/NUL), enforced in editor links, Win32 `ShellExecuteW`, and macOS `NSWorkspace::openURL`.
- **Identifier & reparse-point guards:** `TabId::is_safe` ([workspace.rs](../crates/scratchpad-core/src/workspace.rs)), `is_safe_tab_id` & `is_valid_theme_id` ([workspace_store.rs](../crates/scratchpad-storage/src/workspace_store.rs)), `ReparsePointRejected` ([store.rs](../crates/scratchpad-storage/src/store.rs)), custom theme loader `<= 256 KiB` + symlink check ([theme_catalog.rs](../crates/scratchpad-app/src/theme_catalog.rs)), and NSIS `/PURGEDATA=1` reparse check ([installer.nsi](../packaging/nsis/installer.nsi)).
- **WAL & checkpoint format:** `SPWL` dual-CRC32C frames + `MAX_DOC_BYTES = 16 MiB` ([format.rs](../crates/scratchpad-storage/src/format.rs)); atomic replace + `.bak.1..3` rotation + quarantine (`*.corrupt.*`) ([store.rs](../crates/scratchpad-storage/src/store.rs)).
- **Supply chain ([release.yml](../.github/workflows/release.yml)):** Top-level `permissions: {}`, 40-char pinned action SHAs, `SHA256SUMS.txt` verification between build and publish jobs, Authenticode signing ([sign-windows.ps1](../scripts/sign-windows.ps1)), and `actions/attest-build-provenance`.
