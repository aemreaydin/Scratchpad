# Scratchpad Engineering Workflows, Security Invariants & Test Harnesses

Primary-source reference for contributors and coding agents working in `Scratchpad`. Every command, invariant, and harness below is traced directly to the repository's source files and workflows.

---

## 1. Crate Architecture & Dependency Boundaries

| Crate | Allowed Dependencies | Owns |
|---|---|---|
| `crates/scratchpad-core` ([Cargo.toml](../crates/scratchpad-core/Cargo.toml)) | `serde`, `unicode-segmentation` (`proptest` dev-only). Zero OS, UI, or I/O crates. | Flat block model (`model.rs`), canonical LF CommonMark/GFM parser/serializer (`markdown.rs`), WYSIWYG `SlotDocument` + 2-step undo live triggers (`editor.rs`), dynamic multi-tab `WorkspaceState` + `TabId` (`workspace.rs`). |
| `crates/scratchpad-storage` ([Cargo.toml](../crates/scratchpad-storage/Cargo.toml)) | `crc32c`, `rand`, `serde`, `serde_json`, `thiserror`; `windows` (`cfg(windows)`), `libc` (`cfg(unix)`). Zero `gpui`, `scratchpad-core`, or `scratchpad-platform`. | Binary WAL v1 (`SPWL`) + CRC32C snapshot v1 (`format.rs`), OS durability seams (`fs_ops.rs`, `win_fs.rs`), atomic checkpoints & backup rotation (`store.rs`), multi-tab manifest + settings + legacy `slot-1..5` migration (`workspace_store.rs`). |
| `crates/scratchpad-platform` ([Cargo.toml](../crates/scratchpad-platform/Cargo.toml)) | `async-channel`, `thiserror`; `windows` (`cfg(windows)`), `objc2*`/`block2`/`libc` (`cfg(target_os = "macos")`). Zero `gpui`, `scratchpad-core`, or `scratchpad-storage`. | OS-agnostic hotkey/geometry/URL guards (`lib.rs`), unified `scratchpad_platform::current` facade (`lib.rs:714-774`), native Win32 adapter (`windows/mod.rs`), native macOS AppKit/Carbon/ServiceManagement adapter (`macos/mod.rs`). |
| `crates/scratchpad-app` ([Cargo.toml](../crates/scratchpad-app/Cargo.toml)) | `gpui = "0.3.0"`, `gpui_platform = { version = "0.3.0", features = ["font-kit"] }`, `anyhow`, `async-channel`, `parking_lot`, `raw-window-handle`, `serde_json`, plus all 3 workspace crates. | Binary entry & 2-tier idle lifecycle (`main.rs`), WYSIWYG view & keybinds (`view.rs`), custom soft-wrap GPUI element (`editor_element.rs`), Settings & macOS Permissions UI (`settings_view.rs`), stateful syntax highlighter (`syntax.rs`), OKLCH/WCAG/APCA theme engine (`theme*.rs`), Windows PE VERSIONINFO + 28 bundled themes (`build.rs`). |

### Toolchain & Build Invariants
- **Toolchain ([rust-toolchain.toml](../rust-toolchain.toml)):** `stable` channel (Rust edition `2024`, workspace resolver `2`) with `clippy` and `rustfmt`.
- **GPUI `font-kit` feature ([Cargo.toml:20-21](../Cargo.toml)):** `gpui_platform` must enable `font-kit`; without it, macOS builds compile with `NoopTextSystem` (`all_font_names().len() == 0`) and render zero text. Guarded at runtime by `--bench-latency` ([main.rs:1230-1235](../crates/scratchpad-app/src/main.rs)).
- **Xcode Metal Toolchain ([.github/workflows/ci.yml:88-92](../.github/workflows/ci.yml)):** `gpui_platform_apple` compiles Metal shaders at build time. Ensure `xcrun metal --version` works; otherwise run `xcodebuild -downloadComponent MetalToolchain`.
- **Release profile ([Cargo.toml:38-43](../Cargo.toml)):** `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `debug = "full"` (emits separate Windows PDB while stripping the binary).
- **Line endings ([.gitattributes](../.gitattributes)):** `*.sh` uses `LF`; `*.ps1` and `*.iss` use `CRLF`; binary fixtures (`crates/scratchpad-storage/tests/fixtures/**`, `*.wal`, `*.ico`) are marked `binary`.

---

## 2. Formatting, Linting & CI Gates

CI runs on pull requests to `master` and `develop` ([.github/workflows/ci.yml](../.github/workflows/ci.yml)):

| Check | Exact Command | Enforced On |
|---|---|---|
| Formatting | `cargo fmt --check` | Windows + macOS |
| Strict linting | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Windows + macOS |
| Workspace tests | `cargo test --workspace --locked` | Windows + macOS |
| Schema changelog guard | `.\scripts\check-schema-changelog.ps1 -BaseRef <sha>` | Windows CI (`ci.yml:45-54`) |
| Version sync (dev PR) | `.\scripts\verify-release-versions.ps1 -AllowUnreleased` | PRs to `develop` (`ci.yml:56-59`) |
| 7-gate release readiness | `.\scripts\check-release-readiness.ps1 -BaseRef <sha> -CheckRemoteTag` | PRs to `master` (`ci.yml:61-66`) |

### Cross-Platform Lint Gotcha
Platform-gated blocks (`#[cfg(windows)]` / `#[cfg(target_os = "macos")]`) are only compiled and checked by Clippy on that host OS. When editing a `#[cfg(windows)]` branch from macOS (or vice versa), audit return expressions (`clippy::needless_return`), unused imports, and `#[allow(...)]` scopes carefully—CI enforces `-D warnings` on both OSes.

### Storage Schema Version Guard ([scripts/check-schema-changelog.ps1](../scripts/check-schema-changelog.ps1))
Four constants are tracked against `BaseRef` (or [scripts/schema-versions.baseline.json](../scripts/schema-versions.baseline.json), currently all `1`):
- `WAL_VERSION`, `SNAPSHOT_VERSION` ([crates/scratchpad-storage/src/format.rs](../crates/scratchpad-storage/src/format.rs))
- `SETTINGS_SCHEMA_VERSION`, `MANIFEST_SCHEMA_VERSION` ([crates/scratchpad-storage/src/workspace_store.rs](../crates/scratchpad-storage/src/workspace_store.rs))

Changing any of these constants fails CI unless the **top** `## [...]` section of [CHANGELOG.md](../CHANGELOG.md) explicitly names the constant and documents migration (`migrat`, case-insensitive).

---

## 3. Branching, Packaging & Release Workflows

- **Branch model ([docs/release-pipeline.md](release-pipeline.md)):** Develop on `develop` using Conventional Commits ([cliff.toml](../cliff.toml): `feat`, `fix`, `perf`, `security`, `refactor`, `docs`, `build`, `ci`, `test`, `chore`). Merge `develop` → `master` via PR. Every push to `master` triggers [.github/workflows/release.yml](../.github/workflows/release.yml) to build, verify, sign, attest, tag, and publish a GitHub Release automatically.
- **Six synchronized version surfaces ([scripts/verify-release-versions.ps1](../scripts/verify-release-versions.ps1)):**
  1. `Cargo.toml` `[workspace.package]` pure SemVer (no `+sha`; NSIS requires numeric major.minor.patch).
  2. `scratchpad.exe` PE `VERSIONINFO` (`FileVersion`, `ProductVersion`, `ProductName == "Scratchpad"`, `FILEVERSION == <core>.0`, `commit=<sha>`).
  3. CLI `scratchpad --version` (`^scratchpad <ver>\+` + `commit <sha>`).
  4. `Packager.toml` version + `packaging/nsis/installer.nsi` + built installer PE headers.
  5. `CHANGELOG.md` top `## [<ver>]` section (not `[Unreleased]`, non-empty).
  6. Git tag `v<ver>` (strictly greater than highest prior `vX.Y.Z*` tag).
- **Preparing a release:** Run `.\scripts\prepare-release.ps1 -Version X.Y.Z` (updates `Cargo.toml`, `Packager.toml`, `Cargo.lock`, generates `CHANGELOG.md` via `git-cliff`, and runs schema + version verification).
- **macOS local bundling & signing ([scripts/bundle-macos.sh](../scripts/bundle-macos.sh)):**
  - `./scripts/bundle-macos.sh release` (or `debug`) builds `dist/Scratchpad.app` with `Contents/MacOS/Scratchpad` (`CFBundleExecutable = Scratchpad` in [packaging/macos/Info.plist](../packaging/macos/Info.plist)) and `LSUIElement = true`.
  - Auto-selects `"Developer ID Application:"`, then `"Apple Development:"`, falling back to ad-hoc `"-"` only when no signing identity exists (override via `MACOS_SIGN_IDENTITY`). Signing with a real certificate anchors macOS TCC Accessibility to `identifier "com.scratchpad.app"` + cert instead of a per-build ad-hoc `cdhash`, and provides a Team ID so `backgroundtaskmanagementd` honors `AssociatedBundleIdentifiers`.
  - Verify bundle integrity with `codesign --verify --deep --strict dist/Scratchpad.app`.

---

## 4. Security, Privacy & Durability Invariants

### Privacy & Attack-Surface Boundaries
- **Zero telemetry / zero network I/O:** Keep network and HTTP client crates out of `Cargo.toml`. All user data remains local (`%LOCALAPPDATA%\Scratchpad` on Windows, `~/Library/Application Support/Scratchpad` on macOS).
- **Privacy panic hook ([crates/scratchpad-app/src/main.rs:125-134](../crates/scratchpad-app/src/main.rs)):** Installed immediately after `init_process()`. Prints only `Scratchpad panic at <file>:<line>:<col>`—never panic payloads, document text, keystrokes, or clipboard content.
- **External URL allowlist ([crates/scratchpad-platform/src/lib.rs:705-712](../crates/scratchpad-platform/src/lib.rs)):** `is_allowed_external_url` permits only `https://`, `http://`, and `mailto:` with zero NUL or ASCII control characters. Enforced in editor link creation ([editor.rs:1927](../crates/scratchpad-core/src/editor.rs)), Win32 `ShellExecuteW` ([windows/mod.rs:1462-1482](../crates/scratchpad-platform/src/windows/mod.rs)), and macOS `NSWorkspace::openURL` ([macos/mod.rs:1887-1896](../crates/scratchpad-platform/src/macos/mod.rs)).
- **Clipboard hygiene:** Windows `write_clipboard_text` volatile-zeroizes its temporary UTF-16 buffer ([windows/mod.rs:1427-1429](../crates/scratchpad-platform/src/windows/mod.rs)) and sets Windows clipboard-history exclusion formats when `exclude_from_history` is true; macOS attaches `org.nspasteboard.TransientType` and `org.nspasteboard.ConcealedType` ([macos/mod.rs:1864-1885](../crates/scratchpad-platform/src/macos/mod.rs)).
- **Identifier & path sanitization:**
  - `TabId::is_safe` ([workspace.rs:18-57](../crates/scratchpad-core/src/workspace.rs)) and `is_safe_tab_id` ([workspace_store.rs:37-81](../crates/scratchpad-storage/src/workspace_store.rs)): `1..=64` ASCII `[A-Za-z0-9_-]`, blocks `META`, `MANIFEST`, and Windows device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`).
  - `is_valid_theme_id` ([workspace_store.rs:95-103](../crates/scratchpad-storage/src/workspace_store.rs)): optional `custom:` prefix + lowercase `[a-z0-9_:-]`; invalid IDs fall back to `"dark"`.
  - Reparse points / symlinks are rejected with `StorageError::ReparsePointRejected` on storage directories, `.md` snapshots, `.wal` files ([store.rs:100-159](../crates/scratchpad-storage/src/store.rs)), custom disk themes (`> 256 KiB` also rejected, [theme_catalog.rs:1006-1080](../crates/scratchpad-app/src/theme_catalog.rs)), and NSIS `/PURGEDATA=1` uninstall ([packaging/nsis/installer.nsi:301-313](../packaging/nsis/installer.nsi)).

### Crash-Safe Storage Durability
- **Dual-CRC WAL (`SPWL` v1, [format.rs:161-266](../crates/scratchpad-storage/src/format.rs)):** `header_crc32c` + `record_crc32c`, `MAX_DOC_BYTES = 16 MiB`, strictly monotonic `seq`. Corrupt or torn WAL tails stop replay cleanly and truncate after verification.
- **Strict checkpoint ordering ([store.rs:265-273, 404-457](../crates/scratchpad-storage/src/store.rs)):** Write `CREATE_NEW` temp file → durable flush → rotate `.bak.1..3` → atomic replace primary → durable flush → **truncate WAL strictly after primary replace succeeds**. Corrupt primaries are quarantined (`<stem>.corrupt.<ts>.md`), never silently deleted.
- **OS flush primitives:** Windows uses `\\?\` verbatim paths, `FlushFileBuffers`, open-handle NTFS `FileRenameInfoEx` (`POSIX_SEMANTICS | REPLACE_IF_EXISTS`) with `MoveFileExW` fallback, and `LockFileEx` ([win_fs.rs](../crates/scratchpad-storage/src/win_fs.rs)). macOS uses `0o700`/`0o600` modes, `fcntl(fd, F_FULLFSYNC)` + parent directory `fsync`, and `flock(LOCK_EX | LOCK_NB)` ([fs_ops.rs:62-207](../crates/scratchpad-storage/src/fs_ops.rs)).

### OS Hardening & Integration Guards
- **Reserved hotkeys ([crates/scratchpad-platform/src/lib.rs:40-100](../crates/scratchpad-platform/src/lib.rs)):** Blocks system shortcuts on Windows (`F12`, `Ctrl+Alt+Del`, `Ctrl+Shift+Esc`, `Alt+Tab/Esc`, `Win+{L,D,G,V,Tab,Space,Period}`, `Win+Shift+S`) and macOS (`⌘Space`, `⌃⌘Space`, `⌥⌘Space`, `⌘Tab`, `⌘Q/H/M`, `⌥⌘Esc`, `⌃⌘Q`, `⇧⌘3/4/5`). Default shortcut is `Ctrl+Alt+Space` / `⌃⌥Space` (Carbon `RegisterEventHotKey` on macOS requires zero Input Monitoring permission).
- **Windows DLL & installer hardening:** Static `/DEPENDENTLOADFLAG:0x800` ([build.rs:300](../crates/scratchpad-app/build.rs)) + runtime `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` first in `init_process_windows()` ([windows/mod.rs:108-114](../crates/scratchpad-platform/src/windows/mod.rs)). NSIS installer runs per-user (no UAC), blocks downgrades, gracefully quits running instances (`WM_APP_QUIT` + `--quit`), preserves `HKCU\...\Run` opt-out, and preserves user data unless `/PURGEDATA=1`.
- **Windows release supply chain ([.github/workflows/release.yml](../.github/workflows/release.yml)):** Least-privilege `permissions: {}` top-level, 40-char pinned action SHAs, `SHA256SUMS.txt` verification between build and publish jobs, Authenticode SHA-256 + RFC 3161 timestamp via [scripts/sign-windows.ps1](../scripts/sign-windows.ps1) (fail-closed with `REQUIRE_SIGNING=true`), and GitHub `attest-build-provenance`.
- **macOS window & lifecycle invariants:** Popup uses `WindowKind::Normal` (real `NSWindow`, not `NonactivatingPanel` `NSPanel`) with `NSFloatingWindowLevel` when pinned, `CanJoinAllSpaces | FullScreenAuxiliary`, and `capture_any_mouse_down` activation so clicking a pinned unfocused window reliably regains key focus ([main.rs:300-310](../crates/scratchpad-app/src/main.rs), [view.rs:1720-1735](../crates/scratchpad-app/src/view.rs)). Login items use native macOS 13+ `SMAppService.mainAppService` (dynamic `dlopen`) with `~/Library/LaunchAgents` fallback for unbundled dev binaries and `keyAELaunchedAsLogInItem` detection ([macos/mod.rs:1900-2076](../crates/scratchpad-platform/src/macos/mod.rs)).

---

## 5. Test & Verification Harnesses

| Harness | Location | What It Verifies | Command |
|---|---|---|---|
| Editor & tab proptest fuzzers | [crates/scratchpad-core/tests/proptest_editor.rs](../crates/scratchpad-core/tests/proptest_editor.rs) | 10,000 edit sequences (`assert_invariants`, lossless Markdown round-trip, UTF-16↔`Position` round-trip) + 2,000 dynamic tab state-machine sequences + heading/trigger/IME regressions. | `cargo test -p scratchpad-core --locked` |
| Storage v1 compatibility | [crates/scratchpad-storage/tests/compat_v1.rs](../crates/scratchpad-storage/tests/compat_v1.rs) | Replays checked-in binary v1 fixtures (`tests/fixtures/v1/*`) including uncheckpointed WAL recovery and forward checkpoint+reopen. | `cargo test -p scratchpad-storage --test compat_v1 --locked` |
| Storage fault-injection | [crates/scratchpad-storage/tests/fault_injection.rs](../crates/scratchpad-storage/tests/fault_injection.rs) | Cross-platform `SpyFs`/`SpyWal` tests: torn WAL at every byte offset, bogus `u32::MAX` frame length, strict rename-before-truncate ordering, sharing violation retries, non-retryable `ENOSPC`/`EIO` fail-fast, 1-bit flip quarantine + `.bak.1` recovery, 200-write AV locker race, migration failure rollback, zombie tab prevention. | `cargo test -p scratchpad-storage --test fault_injection --locked` |
| Windows hard-kill crash harness | [crates/scratchpad-storage/tests/crash_harness.rs](../crates/scratchpad-storage/tests/crash_harness.rs) | Windows-only: 100 `TerminateProcess(0xDEAD)` kills (tight/burst/checkpoint/AV-antagonist) + 12 migration kills; proves zero acknowledged data loss (`acked <= rec_seq <= acked + 1`) and zero leftover `.tmp`/`.corrupt.` files. | `cargo test -p scratchpad-storage --test crash_harness --locked` |
| Win32 platform harness | [crates/scratchpad-platform/tests/win32_platform.rs](../crates/scratchpad-platform/tests/win32_platform.rs) | Windows-only: real `RegisterHotKey`/`WM_HOTKEY`/`WM_APP_QUIT`, `Local\` mutex, mixed-DPI anchoring, 10× `TaskbarCreated` Explorer restarts + `HICON` leak guard, 512-case geometry proptest, live 8-edge `WM_NCHITTEST` resize subclass. | `cargo test -p scratchpad-platform --test win32_platform --locked` |
| macOS platform harness | [crates/scratchpad-platform/tests/macos_platform.rs](../crates/scratchpad-platform/tests/macos_platform.rs) | macOS-only: hotkey mapping/reserved guards, AppKit multi-monitor coordinate round-trip, LaunchAgent XML escaping, `flock` + Unix socket IPC quit, Mach memory/CPU & `SystemIntegrationReport`. | `cargo test -p scratchpad-platform --test macos_platform --locked` |
| Theme WCAG/APCA/CVD & syntax fuzzers | [crates/scratchpad-app/src/theme.rs](../crates/scratchpad-app/src/theme.rs), [syntax.rs](../crates/scratchpad-app/src/syntax.rs), [editor_element.rs](../crates/scratchpad-app/src/editor_element.rs) | Exact 28 bundled themes (4 built-in + 24 Ghostty), WCAG body `>= 12.0` / HC `>= 15.0` / syntax `>= 4.5`, APCA `|Lc| >= 45.0`, deuteranopia/protanopia OKLab `delta_e` separation, Ghostty/palette proptests, 2,048-case syntax lexer proptest, soft-wrap hit-test affinity. | `cargo test -p scratchpad-app --locked` |
| Live binary latency & font harness | [crates/scratchpad-app/src/main.rs:1203-1311](../crates/scratchpad-app/src/main.rs) | Real GUI window cold launch, `all_font_names().len() > 0` check, 20 warm toggle p50/p99 latency, hidden/headless working set, and 2s idle CPU. | `cargo run --release --bin scratchpad -- --bench-latency` |
| Windows NSIS lifecycle harness | [scripts/verify-installer-lifecycle.ps1](../scripts/verify-installer-lifecycle.ps1) | End-to-end silent install → running upgrade (verifying sentinel data, PE version, `Run` key preservation) → silent uninstall (verifying clean removal and user data preservation). | `.\scripts\verify-installer-lifecycle.ps1 -InstallerPath dist\Scratchpad-<ver>-windows-x86_64-setup.exe` |
