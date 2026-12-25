# Scratchpad

Local-first Markdown scratchpad (Rust `stable` / edition `2024`, GPUI `0.3.0`, Windows + macOS).

## Verification Loop

```bash
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- **Live GUI/font/latency harness:** `cargo run --release --bin scratchpad -- --bench-latency` (not run by `cargo test`; verifies `font_count > 0` and latency/memory/idle budgets).
- **E2E verification:** `.\scripts\run-e2e.ps1 -Live` (Windows) or `./scripts/run-e2e.sh --live` (macOS/Linux) runs static guards, Clippy (default + `--features driver`), Tier 1 headless E2E (`crates/scratchpad-app/tests/e2e/`), and Tier 2 live driver E2E (`crates/scratchpad-app/tests/e2e_driver.rs`).
- **Cross-OS blind spot:** `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` branches (plus `win32_platform`, `crash_harness`, and `macos_platform` tests) only compile on their host OS, while CI enforces `-D warnings` on both. Audit platform-gated blocks manually before pushing.

## Crate Boundaries

- `scratchpad-core`: pure editor/Markdown/tab model — zero OS, UI, or I/O dependencies.
- `scratchpad-storage`: WAL/snapshot persistence — zero `gpui`, `scratchpad-core`, or `scratchpad-platform`.
- `scratchpad-platform`: OS adapters (`src/macos/`, `src/windows/`) behind `scratchpad_platform::current` — zero `gpui`, `scratchpad-core`, or `scratchpad-storage`.
- `scratchpad-app`: GPUI UI & `build.rs` (depends on `gpui-kit`, not `gpui` / `gpui_platform` directly).

## Non-Negotiable Invariants

- **Zero telemetry & network isolation:** Keep `scratchpad-core` and `scratchpad-storage` 100% network-free and keep third-party HTTP/TLS crates out of the workspace. The sole permitted outbound network path is opt-in update checking/download isolated in `scratchpad-platform::update` via native OS HTTPS (`WinHTTP` on Windows, ephemeral `NSURLSession` on macOS) with zero telemetry, no persistent install ID, no startup/background traffic unless `auto_check_updates = true`, and mandatory detached manifest signature verification.
- **Privacy panic hook:** Keep `install_privacy_panic_hook()` first after `init_process()`; log only `<file>:<line>:<col>`, never payloads, document text, keystrokes, or clipboard data.
- **External URLs:** Validate every URL with `is_allowed_external_url` (`https://`, `http://`, `mailto:` only; no NUL or control chars).
- **ID & symlink safety:** Sanitize tab/theme IDs via `TabId::is_safe` / `is_safe_tab_id` / `is_valid_theme_id` (blocking `META`, `MANIFEST`, Windows device names) and reject symlinks/reparse points (`ReparsePointRejected`).
- **WAL checkpoint ordering:** Flush temp snapshot → rotate `.bak.1..3` → atomic replace primary → flush → truncate WAL strictly after primary replace succeeds. Quarantine corrupt primaries (`*.corrupt.*`) rather than deleting them.

## Branch, Schema & Release Workflow

- **Branches:** Commit to `develop` with Conventional Commits; before pushing to `develop`, ask the user about versioning and which version bump is needed (`patch`, `minor`, `major`, prerelease, or none). Merge `develop` → `master` via PR (pushes to `master` auto-build, sign, attest, tag, and publish a GitHub Release).
- **Schema guard:** Do not bump `WAL_VERSION`, `SNAPSHOT_VERSION`, `SETTINGS_SCHEMA_VERSION`, or `MANIFEST_SCHEMA_VERSION` without naming the constant and documenting migration in the top `CHANGELOG.md` section (`scripts/check-schema-changelog.ps1`).
- **Releases:** Sync `Cargo.toml`, `Cargo.lock`, `Packager.toml` (pure SemVer, no `+sha`), and `CHANGELOG.md` via `.\scripts\prepare-release.ps1 -Version X.Y.Z`.

## Scoped Rules & Reference

- `crates/scratchpad-platform/src/macos/CLAUDE.md` — macOS AppKit/Carbon/`SMAppService`, `WindowKind::Normal` popup, TCC, `F_FULLFSYNC`.
- `crates/scratchpad-platform/src/windows/CLAUDE.md` — Win32 DLL hardening, tray host window, `WM_APP_QUIT`, `win_fs.rs`.
- `packaging/macos/CLAUDE.md` — `Info.plist`, `scripts/bundle-macos.sh`, stable signing for TCC/BTM.
- `packaging/nsis/CLAUDE.md` — NSIS lifecycle, downgrade/reparse guards, Authenticode signing.
- `docs/engineering-harnesses.md` — full source-cited harness & security reference (load only when debugging or adding harnesses).
- `docs/release-pipeline.md` — release pipeline and GitHub Actions runbook.
