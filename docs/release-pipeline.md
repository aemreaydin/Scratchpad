# Release Pipeline Operations

## Branch & Auto-Release Flow (`develop` → `master`)

- Do day-to-day work on `develop` using Conventional Commits ([cliff.toml](../cliff.toml)).
- Opening a PR from `develop` → `master` runs `CI` ([ci.yml](../.github/workflows/ci.yml)), including `scripts/check-release-readiness.ps1` (strictly greater SemVer, `Cargo.lock`/`Packager.toml`/`CHANGELOG.md` sync, unused `v<ver>` tag, and schema changelog guard).
- Merging to `master` triggers [release.yml](../.github/workflows/release.yml): re-runs readiness + lint + tests, builds `--release --locked`, packages Windows NSIS via `cargo-packager` (`0.11.8`), verifies all 6 version surfaces (`-RequireClean`), runs the live install → upgrade → uninstall lifecycle harness, signs artifacts, generates `SHA256SUMS.txt` + build provenance attestation, creates annotated tag `vX.Y.Z`, and publishes the GitHub Release (auto-marking prereleases containing `-`).

## Cross-Platform Packaging ([Packager.toml](../Packager.toml))

| Platform | Formats | Config | Status |
|---|---|---|---|
| Windows | NSIS per-user installer (no UAC) | `packaging/nsis/installer.nsi` | Active in `release.yml` |
| macOS | `.app` + `.dmg` | `[macos]`, `[dmg]`, `scripts/bundle-macos.sh` | CI in `ci.yml`; local signed `.app` via `scripts/bundle-macos.sh` |
| Linux | `.deb` + `.AppImage` | `[linux]`, `[deb]`, `[appimage]` | Config ready once Linux adapter lands |

## Preparing a Release on `develop`

1. Bump version, `Cargo.lock`, `Packager.toml`, and `CHANGELOG.md` (supports prereleases like `0.2.0-rc.1`):
   ```powershell
   .\scripts\prepare-release.ps1 -Version 0.2.0 -Commit
   ```
2. Push `develop` and open a PR to `master`:
   ```powershell
   git push origin develop
   gh pr create --base master --head develop --title "Release v0.2.0"
   ```
3. Merge once CI is green — `release.yml` automatically tags and publishes.
4. Dry-run without tagging or publishing: `gh workflow run release.yml --ref develop -f dry_run=true`.

## GitHub Settings & Signing

- **Branch protection (`master`):** Require PRs, require `CI / Format, Clippy, Test & Release Gates` (and optionally `macOS Format, Clippy & Test`), block force pushes.
- **`release` Environment:** Store `WINDOWS_CERT_PFX_BASE64` and `WINDOWS_CERT_PASSWORD`; set repo variable `REQUIRE_SIGNING=true` to fail closed.
- **Unsigned Windows builds:** Until signing secrets are provisioned, `scripts/sign-windows.ps1` logs `UNSIGNED` and exits `0`; SmartScreen shows *"Windows protected your PC"* (**More info → Run anyway**).
