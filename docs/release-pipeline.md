# Release Pipeline Design & Operations

## Branch & Auto-Release Flow (`develop` → `master`)

- All day-to-day development happens on `develop`.
- Opening a PR from `develop` → `master` triggers `CI` (`ci.yml`), including `scripts/check-release-readiness.ps1` which blocks merge unless:
  1. `Cargo.toml` `[workspace.package] version` is valid SemVer and strictly greater than the highest existing `vX.Y.Z*` tag.
  2. `Cargo.lock` matches `Cargo.toml` for all 4 workspace crates.
  3. `Packager.toml` `version` matches `Cargo.toml`.
  4. `CHANGELOG.md` top section is `## [<version>]` (not `[Unreleased]`) and non-empty.
  5. Tag `v<version>` does not already exist locally or on `origin`.
  6. Storage schema version bumps (`WAL_VERSION`, `SNAPSHOT_VERSION`, `SETTINGS_SCHEMA_VERSION`, `MANIFEST_SCHEMA_VERSION`) have a migration note in the top `CHANGELOG.md` section.
- Every push/merge to `master` triggers `Release` (`release.yml`), which re-runs readiness checks, `cargo fmt --check`, `cargo clippy`, `cargo test --locked`, builds `--release --locked`, packages via `cargo-packager --release --formats nsis`, runs all 6 version checks (`-RequireClean`), runs the live install → upgrade → uninstall lifecycle harness, extracts release notes straight from the reviewed `CHANGELOG.md` section, attests provenance, creates an annotated `vX.Y.Z` tag at the exact commit, and **publishes** the GitHub Release (auto-marking prereleases when the tag contains `-`).
- No bot commits touch `master`, so `develop` and `master` stay cleanly aligned.

## Cross-Platform Packaging: `cargo-packager`

Packaging uses a single cross-platform [Packager.toml](../Packager.toml) driven by `cargo-packager` (`0.11.8`):

| Platform | Formats | Config | CI status |
|---|---|---|---|
| Windows | NSIS per-user installer (`currentUser`, no UAC) | `packaging/nsis/installer.nsi` | Active in `release.yml` |
| macOS | `.app` + `.dmg` | `[macos]`, `[dmg]`, `scripts/bundle-macos.sh` | Native macOS CI active (`check-macos` in `ci.yml`); local signed `.app` via `scripts/bundle-macos.sh` |
| Linux | `.deb` + `.AppImage` | `[linux]`, `[deb]`, `[appimage]` | Ready once `#[cfg(not(windows))]` adapters land |

`Packager.toml` keeps `version` as pure SemVer (`0.1.0`, no `+sha`) to satisfy NSIS numeric version checks. Exact commit SHA and build metadata live in `scratchpad.exe` PE `VERSIONINFO` and `--version`.

## Preparing a Release on `develop`

1. Commit changes on `develop` using Conventional Commits.
2. Bump version, `Cargo.lock`, `Packager.toml`, and `CHANGELOG.md`:
   ```powershell
   .\scripts\prepare-release.ps1 -Version 0.2.0 -Commit
   ```
   (Supports prereleases such as `0.2.0-rc.1`.)
3. Push `develop` and open a PR to `master`:
   ```powershell
   git push origin develop
   gh pr create --base master --head develop --title "Release v0.2.0"
   ```
4. Once `CI` is green, merge the PR — `release.yml` automatically tags `v0.2.0` and publishes the release.
5. Dry-run without tagging or publishing: `gh workflow run release.yml --ref develop -f dry_run=true`.

## Recommended GitHub Settings

- Branch protection on `master`: require PR before merging, require the `CI / Format, Clippy, Test & Release Gates` status check, block force pushes.
- `release` Environment: store signing secrets (`WINDOWS_CERT_PFX_BASE64`, `WINDOWS_CERT_PASSWORD`) and set repo variable `REQUIRE_SIGNING=true` once provisioned.

## Unsigned Builds & SmartScreen

Until signing secrets are configured in the `release` GitHub Environment:
- `scripts/sign-windows.ps1` logs an `UNSIGNED` notice and exits `0` (fails closed when `REQUIRE_SIGNING=true`).
- Windows Defender SmartScreen displays **"Windows protected your PC" / "Unknown publisher"** on first download. Users click **More info → Run anyway**.

## Storage Compatibility

- `crates/scratchpad-storage/tests/compat_v1.rs` replays checked-in synthetic v1 `SPWL` WAL, snapshot, settings, and manifest fixtures.
- `scripts/check-schema-changelog.ps1` fails CI if `WAL_VERSION`, `SNAPSHOT_VERSION`, `SETTINGS_SCHEMA_VERSION`, or `MANIFEST_SCHEMA_VERSION` changes without a migration note in the top `CHANGELOG.md` section.
