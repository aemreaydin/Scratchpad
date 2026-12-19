# Release Pipeline Design & Operations

## Cross-Platform Packaging: `cargo-packager`

Packaging uses a single cross-platform [Packager.toml](../Packager.toml) driven by `cargo-packager` (`0.11.8`):

| Platform | Formats | Config | CI status |
|---|---|---|---|
| Windows | NSIS per-user installer (`currentUser`, no UAC) | `packaging/nsis/installer.nsi` | Active in `release.yml` |
| macOS | `.app` + `.dmg` | `[macos]`, `[dmg]` | Ready once `#[cfg(not(windows))]` adapters land |
| Linux | `.deb` + `.AppImage` | `[linux]`, `[deb]`, `[appimage]` | Ready once `#[cfg(not(windows))]` adapters land |

`Packager.toml` keeps `version` as pure SemVer (`0.1.0`, no `+sha`) to satisfy NSIS numeric version checks. Exact commit SHA and build metadata live in `scratchpad.exe` PE `VERSIONINFO` and `--version`.

The custom NSIS template (`packaging/nsis/installer.nsi`) replaces `cargo-packager`'s default hard-kill `KillProcess` with graceful `WM_APP_QUIT` + `--quit` shutdown, preserves the user's `HKCU\...\Run\Scratchpad` toggle across upgrades, removes it on uninstall, and protects `%LOCALAPPDATA%\Scratchpad` (including a reparse-point check on `/PURGEDATA=1`).

## Single Source of Truth (6 Surfaces)

1. `Cargo.toml` `[workspace.package] version`
2. PE `VERSIONINFO` (`FileVersion`, `ProductVersion`, `FileDescription`, `ProductName`, `Comments`) compiled from `crates/scratchpad-app/assets/scratchpad.rc` via `build.rs`
3. CLI `scratchpad.exe --version` (`-V`)
4. `Packager.toml` `version` + built NSIS installer PE `VERSIONINFO`
5. `CHANGELOG.md` top released section
6. Git tag `vX.Y.Z` (or `vX.Y.Z-alpha.N`, `vX.Y.Z-beta.N`, `vX.Y.Z-rc.N`)

`scripts/verify-release-versions.ps1` fails the release if any surface diverges.

## Release Procedure

1. Ensure working tree is clean on `main`/`master` and commits follow Conventional Commits.
2. Run:
   ```powershell
   .\scripts\prepare-release.ps1 -Version 0.2.0 -Commit -Tag
   ```
   (Updates `Cargo.toml`, `Cargo.lock`, `Packager.toml`, and `CHANGELOG.md`; supports prereleases such as `0.2.0-rc.1`.)
3. Push atomically:
   ```powershell
   git push --atomic origin HEAD v0.2.0
   ```
4. GitHub Actions `.github/workflows/release.yml` builds `--release --locked`, packages via `cargo-packager --release --formats nsis`, runs version/schema/installer-lifecycle checks, generates `SHA256SUMS.txt`, archives `scratchpad-<version>-windows-x86_64.pdb`, attests build provenance, and creates a **draft** GitHub Release.
5. Dry-run without mutating `main` or publishing: trigger `workflow_dispatch` with `dry_run=true`.

## Unsigned Builds & SmartScreen

Until signing secrets are configured in the `release` GitHub Environment:
- `scripts/sign-windows.ps1` logs an `UNSIGNED` notice and exits `0` (set repo variable `REQUIRE_SIGNING=true` to fail closed once provisioned).
- Windows Defender SmartScreen displays **"Windows protected your PC" / "Unknown publisher"** on first download. Users click **More info → Run anyway**.
- Signing secrets are bound exclusively to the `release` environment on real `v*` tag pushes (never exposed to PRs or `workflow_dispatch` dry-runs).

## Storage Compatibility

- `crates/scratchpad-storage/tests/compat_v1.rs` replays checked-in synthetic v1 `SPWL` WAL, snapshot, settings, and manifest fixtures.
- `scripts/check-schema-changelog.ps1` fails CI if `WAL_VERSION`, `SNAPSHOT_VERSION`, `SETTINGS_SCHEMA_VERSION`, or `MANIFEST_SCHEMA_VERSION` changes without a migration note in the top `CHANGELOG.md` section.
