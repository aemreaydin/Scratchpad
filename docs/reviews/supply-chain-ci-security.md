# Supply-Chain & CI Security Review — Release Pipeline

**Worktree:** `C:\Users\aeayd\Projects\Scratchpad\.worktrees\release-pipeline`  
**Base commit:** `fc4e283` (plus uncommitted release-pipeline working tree changes)  
**Scope:** `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `scripts/sign-windows.ps1`, `scripts/verify-release-versions.ps1`, `scripts/check-schema-changelog.ps1`, `scripts/prepare-release.ps1`, `scripts/verify-installer-lifecycle.ps1`, `packaging/windows/scratchpad.iss`, `crates/scratchpad-app/build.rs`, `crates/scratchpad-app/src/main.rs`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `docs/release-pipeline.md`.  
**Verification method:** Direct file inspection (no assumptions from docs) and external action commit/behavior verification via public documentation references.

---

## Executive Summary

The pipeline establishes strong baseline hygiene: top-level `permissions: {}` with minimal job-level grants, `persist-credentials: false` on every checkout, zero `${{ }}` expressions interpolated inside `run:` scripts, 40-char hex SHA pinning on all 12 `uses:` entries, tracked `Cargo.lock` limited strictly to `crates.io`, `--locked` on release builds and CI tests, safe C-string escaping in `build.rs`, sparse checkout for the signing job, and attestation executed *after* signing and `SHA256SUMS.txt` regeneration.

Four **High** findings require remediation before trusting the pipeline with a production signing credential:
1. `sign-and-publish` gates secret access on a mutable `build-and-verify` job output (`is_tag_publish`) rather than GitHub-controlled event/ref context (`SC-01`).
2. `orhun/git-cliff-action` downloads an unpinned `latest` binary inside `build-and-verify` *after* build/hash/verify, with write access to `dist/*` before artifact upload (`SC-02`).
3. Authenticode signing only covers the outer setup installer; inner `scratchpad.exe` (both installed and portable ZIP) and `unins000.exe` remain unsigned even when signing secrets are provisioned (`SC-03`).
4. `scripts/sign-windows.ps1` fails open (`exit 0`) when signing secrets are absent, allowing a tagged production release to ship silently unsigned (`SC-04`).

One notable strategic constraint affects provisioning: since June 1, 2023, publicly trusted OV/EV code-signing certificates must store private keys on hardware/cloud HSMs (no exportable `.pfx`), making `WINDOWS_CERT_PFX_BASE64` unusable for newly issued public certs (`SC-05`). Additionally, since 2024, EV certificates no longer grant instant SmartScreen bypass.

---

## Audit Dimension Matrix

| # | Dimension | Status | Summary | Highest Severity |
|---|---|---|---|---|
| 1 | Permissions, `persist-credentials`, triggers, script injection | Strong w/ gap | `permissions: {}` top-level, least-privilege jobs, `persist-credentials: false` on all 3 checkouts, zero `${{ }}` in `run:`. Job-output gate and `GITHUB_OUTPUT` validation need hardening. | High (`SC-01`) |
| 2 | Third-party action SHA pinning & dynamic downloads | Partial | All 12 `uses:` entries are 40-char lowercase hex SHAs. `orhun/git-cliff-action` downloads unpinned `latest` binary at runtime; `dtolnay/rust-toolchain` + `rust-toolchain.toml` float `stable`. | High (`SC-02`) |
| 3 | Dependency lock, `build.rs`, `SOURCE_DATE_EPOCH`, `SCRATCHPAD_GIT_SHA` | Partial | `Cargo.lock` tracked and crates.io-only; `release.yml` uses `--locked`; `ci.yml` Clippy omits `--locked`. No `SOURCE_DATE_EPOCH` / `/Brepro` / path remapping. `SCRATCHPAD_GIT_SHA` validated 40-hex but overrides `HEAD` unchecked. | Medium (`SC-06`, `SC-07`, `SC-08`) |
| 4 | Artifact provenance, signing/attestation ordering, `SHA256SUMS.txt`, PDB | Partial | Ordering is correct (sign -> rehash `SHA256SUMS.txt` -> attest all 4 files -> draft release). No `SHA256SUMS.txt` re-check after download; silent unsigned pass-through; v2 attestation action; no `gh attestation verify` docs. | High (`SC-04`) |
| 5 | Secret scoping & inner vs outer signing | Gap | Secrets are step-scoped to `sign-and-publish` (`environment: release`) and absent from PRs/dry-runs, but gated by spoofable job output. Inner `scratchpad.exe`, portable ZIP `scratchpad.exe`, and `unins000.exe` stay unsigned. | High (`SC-01`, `SC-03`) |
| 6 | Unsigned SmartScreen behavior & cert provisioning | Doc gap | Unsigned downloads trigger SmartScreen "Unknown publisher" + browser warnings; WDAC/Smart App Control hard-block. Docs omit post-2023 no-PFX rule, post-2024 EV reputation parity, and portable ZIP impact. | Medium (`SC-05`) |

---

## Action SHA Pinning Inventory

All 12 `uses:` references match `^[0-9a-f]{40}$`:

| File & Line | Action | Pinned SHA | Comment | Risk / Notes |
|---|---|---|---|---|
| `.github/workflows/ci.yml:24` | `actions/checkout` | `11bd71901bbe5b1630ceea73d27597364c9af683` | `v4.2.2` | `persist-credentials: false` set. |
| `.github/workflows/ci.yml:30` | `dtolnay/rust-toolchain` | `e3de266d830a87de7ef0d2a8fd0427848d6e58f1` | `stable` | Action SHA pinned, but toolchain version floats (`channel = "stable"`). Ensure SHA is on upstream `master` to avoid GC. |
| `.github/workflows/ci.yml:35` | `Swatinem/rust-cache` | `9d47c6ad4b02e050fd481d890b2ea34778fd09d6` | `v2.7.8` | Acceptable for CI. |
| `.github/workflows/release.yml:37` | `actions/checkout` | `11bd71901bbe5b1630ceea73d27597364c9af683` | `v4.2.2` | `persist-credentials: false` set. |
| `.github/workflows/release.yml:82` | `dtolnay/rust-toolchain` | `e3de266d830a87de7ef0d2a8fd0427848d6e58f1` | `stable` | Floating `stable`; also installs unused `rustfmt, clippy` (`release.yml:84`). |
| `.github/workflows/release.yml:87` | `Swatinem/rust-cache` | `9d47c6ad4b02e050fd481d890b2ea34778fd09d6` | `v2.7.8` | Restores cached `target/` during release builds (`SC-10`). |
| `.github/workflows/release.yml:199` | `orhun/git-cliff-action` | `5948f44d10840fe2942302442a825512938ca72e` | `v4.4.0` | **Dynamic binary download:** `install.sh` fetches `latest` `git-cliff` release from GitHub API without pinned `version:` input (`SC-02`). |
| `.github/workflows/release.yml:207` | `actions/upload-artifact` | `ea165f8d65b6e75b540449e92b4886f43607fa02` | `v4.6.2` | `retention-days: 14`, `if-no-files-found: error`. |
| `.github/workflows/release.yml:226` | `actions/checkout` | `11bd71901bbe5b1630ceea73d27597364c9af683` | `v4.2.2` | `persist-credentials: false`, sparse-checkout of `scripts/sign-windows.ps1` only. |
| `.github/workflows/release.yml:233` | `actions/download-artifact` | `95815c38cf2ff2164869cbab79da8d1f422bc89e` | `v4.2.1` | No `SHA256SUMS.txt` check after download (`SC-09`). |
| `.github/workflows/release.yml:257` | `actions/attest-build-provenance` | `e8998f949152b193b063cb0ec769d69d929409be` | `v2.4.0` | Older v2 line; evaluate migrating to current `actions/attest` / v3+ (`SC-13`). |
| `.github/workflows/release.yml:266` | `softprops/action-gh-release` | `c95fe1489396fe8a9eb87c0abf8aa5b2ef267fda` | `v2.2.1` | Creates draft release only (`draft: true`). |

No `.github/dependabot.yml` (or Renovate config) exists in `.github/`.

---

## Findings

### High Severity

#### `SC-01` — `sign-and-publish` gates secret access on a mutable `build-and-verify` job output
- **Location:** `.github/workflows/release.yml:217` (and `release.yml:67-73`, `docs/release-pipeline.md:43`)
- **Evidence:**
  ```yaml
  sign-and-publish:
    needs: build-and-verify
    if: needs.build-and-verify.outputs.is_tag_publish == 'true'
    environment: release
  ```
- **Risk:** `build-and-verify` executes arbitrary third-party code (`cargo build` invokes crates.io `build.rs` scripts and proc-macros; `orhun/git-cliff-action` downloads and runs a remote binary). Any code running in `build-and-verify` can append `is_tag_publish=true` to `$env:GITHUB_OUTPUT`. During a `workflow_dispatch` dry-run on a branch, that lets a compromised build step bypass the intended tag-push restriction and trigger `sign-and-publish` (exposing `environment: release` secrets unless separately blocked by GitHub Environment tag deployment rules). `docs/release-pipeline.md:43` states secrets are bound exclusively on tag pushes, which is not enforced by the workflow YAML itself.
- **Remediation:** Gate `sign-and-publish` on GitHub-controlled event/ref context in addition to the job output, and enforce a `v*` tag deployment policy + required reviewers on the `release` GitHub Environment:
  ```yaml
  if: >-
    github.event_name == 'push' &&
    startsWith(github.ref, 'refs/tags/v') &&
    needs.build-and-verify.outputs.is_tag_publish == 'true'
  ```

#### `SC-02` — `orhun/git-cliff-action` dynamically downloads an unpinned `latest` binary after build/hash/verify
- **Location:** `.github/workflows/release.yml:198-204`
- **Evidence:**
  ```yaml
  - name: Generate release notes with git-cliff
    uses: orhun/git-cliff-action@5948f44d10840fe2942302442a825512938ca72e # v4.4.0
    with:
      config: cliff.toml
      args: ${{ steps.meta.outputs.is_tag_publish == 'true' && '--current --strip header' || '--unreleased --strip header' }}
    env:
      OUTPUT: dist/RELEASE_NOTES.md
  ```
- **Risk:** Although the action repository commit is pinned, `with.version` is omitted. `orhun/git-cliff-action`'s `install.sh` dynamically queries GitHub's API for `orhun/git-cliff/releases/latest`, extracts the prebuilt Windows binary, and runs it in the same job holding the finished `dist/*` release artifacts right before `actions/upload-artifact` (`release.yml:207`). Any checksum check in `install.sh` compares against a digest returned by the same API response — it does not pin against a known-good hash committed in this repo. A compromised `orhun/git-cliff` release executes arbitrary code after `verify-release-versions.ps1` and `verify-installer-lifecycle.ps1` have already passed, allowing silent tampering with `dist/*.exe`, `dist/*.zip`, `dist/SHA256SUMS.txt`, or `$GITHUB_OUTPUT`.
- **Remediation:**
  1. Preferred: replace `orhun/git-cliff-action` with a direct download of an explicitly pinned `git-cliff` release version verified against a hardcoded SHA-256 stored in the workflow (or isolate changelog generation into a separate job with no write access to `dist/*` binaries).
  2. Minimum: pass an explicit `version: <X.Y.Z>` input, move changelog generation before artifact verification, and keep `RELEASE_NOTES.md` isolated in a separate output directory/artifact from signed binaries.

#### `SC-03` — Inner `scratchpad.exe`, portable ZIP binary, and `unins000.exe` remain unsigned
- **Location:** `.github/workflows/release.yml:124-152`, `.github/workflows/release.yml:245-246`, `packaging/windows/scratchpad.iss:35-82`
- **Evidence:**
  ```powershell
  # release.yml:245-246
  $installer = "dist\Scratchpad-$($env:APP_VER)-windows-x86_64-setup.exe"
  .\scripts\sign-windows.ps1 -Path $installer
  ```
  Neither `target\release\scratchpad.exe` (packaged into both the installer at `release.yml:129` and portable ZIP at `release.yml:145`) nor Inno Setup's generated `unins000.exe` (`scratchpad.iss` has no `SignTool=` or `SignedUninstaller=yes`) is passed to `sign-windows.ps1`.
- **Risk:** Even after signing secrets are provisioned:
  - Portable ZIP users get **zero** Authenticode protection; Explorer propagates Mark-of-the-Web (`Zone.Identifier`) onto the extracted `scratchpad.exe`, triggering SmartScreen "Unknown publisher".
  - Installed `%LOCALAPPDATA%\Programs\Scratchpad\scratchpad.exe` has no publisher signature, breaking WDAC/AppLocker/Smart App Control allow-listing by publisher, AV/EDR trust scoring, and Task Manager / Startup identity verification.
  - `unins000.exe` is unsigned and may be blocked or flagged in managed environments.
- **Remediation:** Sign `scratchpad.exe` *before* running `ISCC` and building the portable ZIP (or sign inside `sign-and-publish` and re-zip/re-build installer from the signed exe — if keeping secrets strictly out of `build-and-verify`, move `ISCC` + portable-ZIP creation + lifecycle verification into `sign-and-publish` after signing `scratchpad.exe`), and configure Inno Setup `SignTool=` + `SignedUninstaller=yes` so `unins000.exe` and `setup.exe` are both signed. Re-run a post-sign smoke check (`signtool verify /pa /all` on setup exe, uninstaller, and extracted `scratchpad.exe`).

#### `SC-04` — `scripts/sign-windows.ps1` fails open (`exit 0`) on tagged production releases
- **Location:** `scripts/sign-windows.ps1:22-26`, `.github/workflows/release.yml:246`
- **Evidence:**
  ```powershell
  if ([string]::IsNullOrWhiteSpace($certB64) -or [string]::IsNullOrWhiteSpace($certPassword)) {
      Write-Host "UNSIGNED: Authenticode signing secrets not configured; leaving $Path unsigned." -ForegroundColor Yellow
      exit 0
  }
  ```
- **Risk:** Once a production signing certificate is provisioned, any accidental secret deletion, rename, expiry/typo in the `release` environment, or workflow refactor silently produces an **unsigned** production draft release with a green CI check.
- **Remediation:** Add a `-RequireSigning` switch to `scripts/sign-windows.ps1` (exit non-zero if credentials are missing when set). Once signing is provisioned, enable it in `sign-and-publish` via a repository/environment variable (e.g., `vars.REQUIRE_SIGNING == 'true'`) so tagged releases fail closed while pre-provisioning builds stay green.

---

### Medium Severity

#### `SC-05` — PFX signing model conflicts with CA/B Forum hardware-key mandate and outdated SmartScreen docs
- **Location:** `scripts/sign-windows.ps1:19-44`, `.github/workflows/release.yml:242-243`, `docs/release-pipeline.md:38-43`
- **Evidence:** The pipeline expects `WINDOWS_CERT_PFX_BASE64` and `WINDOWS_CERT_PASSWORD` written to a temporary `.pfx` file and passed to `signtool /f`.
- **Risk:** Since **June 1, 2023**, CA/B Forum baseline requirements prohibit public CAs from issuing exportable `.pfx` files for OV or EV code-signing certificates; keys must reside in FIPS 140-2 Level 2+ hardware tokens or cloud HSMs. Newly purchased OV/EV certificates therefore **cannot** populate `WINDOWS_CERT_PFX_BASE64`. Additionally, `docs/release-pipeline.md` omits Smart App Control/WDAC hard-blocks, portable ZIP MotW behavior, and post-2024 SmartScreen reputation rules.
- **Remediation:** Update `docs/release-pipeline.md` and plan signing around one of the supported CI models:
  - **Azure Trusted Signing** (uses `id-token: write` OIDC federation — no static PFX/password secrets; check geographic/entity eligibility).
  - **Cloud HSM-backed OV/EV cert** (e.g., DigiCert KeyLocker, SSL.com eSigner) using KSP/API integration.
  - **SignPath Foundation** (free OSS code signing for qualifying `MIT OR Apache-2.0` projects).

#### `SC-06` — Floating Rust `stable` toolchain breaks reproducibility
- **Location:** `rust-toolchain.toml:2`, `.github/workflows/ci.yml:30`, `.github/workflows/release.yml:82`
- **Evidence:** `rust-toolchain.toml` specifies `channel = "stable"` (not a specific version such as `1.xx.0`), and neither workflow supplies `with.toolchain`.
- **Risk:** Every build silently pulls the newest `stable` compiler and stdlib at runtime via `rustup`. A compromised or buggy compiler/Clippy release breaks reproducibility across reruns of the same release tag and can introduce unreviewed toolchain regressions.
- **Remediation:** Pin an exact Rust version in `rust-toolchain.toml` (e.g., `channel = "1.86.0"`, updated intentionally via PR / Dependabot/Renovate). Remove redundant `components: rustfmt, clippy` from `ci.yml:32` and `release.yml:84` once `rust-toolchain.toml` is authoritative.

#### `SC-07` — `cargo clippy` omits `--locked`; no dependency vulnerability auditing or Dependabot
- **Location:** `.github/workflows/ci.yml:41` (vs `ci.yml:44`), `.github/` directory
- **Evidence:**
  ```yaml
  - name: Run Clippy
    run: cargo clippy --workspace --all-targets -- -D warnings
  - name: Run workspace tests
    run: cargo test --workspace --locked
  ```
- **Risk:** Running Clippy without `--locked` *before* `cargo test --workspace --locked` can resolve/rewrite `Cargo.lock` if `Cargo.toml` and `Cargo.lock` drift, masking a broken lockfile from the subsequent `--locked` test step. Additionally, no `cargo-audit` / `cargo-deny` check or `.github/dependabot.yml` exists to catch vulnerable crates, yanked deps, or stale action SHAs.
- **Remediation:** Add `--locked` to `cargo clippy` (`ci.yml:41`). Add `.github/dependabot.yml` for `github-actions` and `cargo`, and consider `cargo-audit` / `cargo-deny` in CI. In `scripts/prepare-release.ps1:49`, verify `git diff Cargo.lock` only bumps workspace package versions rather than unintentionally updating transitive dependencies.

#### `SC-08` — Non-reproducible builds and unremapped build paths in PDBs
- **Location:** `.github/workflows/release.yml:90-92`, `release.yml:148`, `Cargo.toml:32-37`, `crates/scratchpad-app/build.rs`
- **Evidence:** No occurrences of `SOURCE_DATE_EPOCH`, `/Brepro`, `--remap-path-prefix`, or deterministic ZIP timestamps exist anywhere in the repository. `Cargo.toml:36-37` configures `strip = "symbols"` and `debug = "full"`.
- **Risk:** Two clean builds of the same commit and `Cargo.lock` yield different SHA-256 digests for `scratchpad.exe`, `scratchpad.pdb`, `setup.exe`, and `portable.zip` (`Compress-Archive` embeds current mtimes; MSVC linker embeds build timestamps unless `/Brepro` is passed). PDBs also embed absolute runner source/registry paths (`D:\a\...`). For an open-source app (`MIT OR Apache-2.0`), this hinders independent third-party rebuild verification.
- **Remediation:** Set `SOURCE_DATE_EPOCH` from `git log -1 --format=%ct`, pass `--remap-path-prefix` in `RUSTFLAGS` and `/Brepro` (or `-Clink-arg=/Brepro`) for deterministic PE timestamps, and normalize ZIP entry timestamps when building `portable.zip`. Note that `build.rs` does not read `SOURCE_DATE_EPOCH` today — if adding timestamped metadata later, consume it explicitly.

#### `SC-09` — Incomplete validation across the `build-and-verify` -> `sign-and-publish` boundary
- **Location:** `.github/workflows/release.yml:47-50`, `release.yml:67`, `release.yml:232-246`, `release.yml:259-278`, `scripts/verify-release-versions.ps1:43`
- **Evidence:**
  1. `release.yml:47` extracts version via `'(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"'`. In .NET regex, `[^"]+` matches `\r` and `\n`, so a malformed/crafted `Cargo.toml` could inject arbitrary lines into `$env:GITHUB_OUTPUT` at `release.yml:67`. (`verify-release-versions.ps1` does not run until line 183.)
  2. `sign-and-publish` downloads `release-bundle` (`release.yml:233`) and passes `needs.build-and-verify.outputs.version` straight into file paths and `sign-windows.ps1 -Path` (`release.yml:245-246`) without verifying `SHA256SUMS.txt` after download or re-validating `APP_VER` (strict SemVer) and `APP_TAG == "v$APP_VER" == $env:GITHUB_REF_NAME`.
  3. SemVer regex differs between `scripts/prepare-release.ps1:9` (restricts prereleases to `alpha|beta|rc`) and `scripts/verify-release-versions.ps1:43` (allows any identifier).
- **Remediation:** Validate `$ver` against strict single-line SemVer immediately after `release.yml:50` before writing `GITHUB_OUTPUT`. Inside `sign-and-publish`, re-validate `APP_VER` and `APP_TAG` against `github.ref_name`, and verify every file listed in `dist/SHA256SUMS.txt` immediately after `download-artifact` before signing.

#### `SC-10` — Release build restores writable Cargo cache
- **Location:** `.github/workflows/release.yml:86-87`
- **Evidence:** `Swatinem/rust-cache` runs with default settings (restores and saves `target/` and registry cache) in `build-and-verify`.
- **Risk:** Compromised cache entries from prior runs on the default branch (GitHub Actions cache fallback) or stale compiled artifacts in `target/` can influence release binaries.
- **Remediation:** Remove `Swatinem/rust-cache` from `release.yml` (clean cold build on release tags only; keep caching in `ci.yml`) or restrict to registry-only caching (`cache-targets: false`, `lookup-only: true`).

---

### Low Severity

#### `SC-11` — `scripts/sign-windows.ps1` and `build.rs` tool-discovery and CLI secret hygiene
- **Location:** `scripts/sign-windows.ps1:10`, `28-34`, `44`, `49`; `crates/scratchpad-app/build.rs:212-227`
- **Evidence & Risks:**
  - `sign-windows.ps1:44` passes `/p $certPassword` on the `signtool.exe` command line (visible to local process enumeration / auditing; low risk on ephemeral GitHub-hosted runners, higher on self-hosted runners). Eliminated by moving to Azure Trusted Signing / HSM cert-store `/sha1` signing.
  - `sign-windows.ps1:10` defaults `TimestampUrl` to plaintext `http://timestamp.digicert.com`. RFC 3161 responses are CMS-signed so integrity is preserved, but switching to `https://timestamp.digicert.com` (with fallback server option) avoids plaintext metadata exposure.
  - `sign-windows.ps1:28-34` and `build.rs:212-217` check `PATH` for `signtool.exe` / `rc.exe` before checking the canonical `C:\Program Files (x86)\Windows Kits\10\bin\` directory (minor PATH-hijack/reproducibility risk).
  - `sign-windows.ps1:32` uses lexicographic `Sort-Object FullName` on SDK version directories (e.g., `10.0.9...` sorts after `10.0.22...`). Prefer `[version]` sorting.
  - `sign-windows.ps1:49` runs `signtool verify /pa /all` without verifying an expected signer thumbprint/subject or checking upcoming certificate expiry.
  - `sign-windows.ps1:55-58` deletes `$tempPfx` in `finally` (skipped on hard runner crash; acceptable on ephemeral runners).
- **Remediation:** Prefer canonical Windows Kits path with `[version]` sort, add optional `-ExpectedThumbprint` check, switch timestamp URL to HTTPS, and log the resolved `rc.exe` / `signtool.exe` full path and version.

#### `SC-12` — `SCRATCHPAD_GIT_SHA` overrides `git rev-parse HEAD` unchecked; no `dirty=false` gate
- **Location:** `crates/scratchpad-app/build.rs:53-70`, `scripts/verify-release-versions.ps1:69-136`
- **Evidence:** `build.rs:53-57` validates `SCRATCHPAD_GIT_SHA` / `GITHUB_SHA` as exactly 40 ASCII hex chars (good), and gives `SCRATCHPAD_GIT_SHA` precedence over `GITHUB_SHA` and `git rev-parse HEAD`. `release.yml:91` sets `SCRATCHPAD_GIT_SHA` from `git rev-parse HEAD` (`release.yml:53`), so CI is currently consistent. However, `build.rs` never checks equality with `HEAD` if a stray env var is present locally, and `verify-release-versions.ps1` does not fail if `dirty=true` appears in PE `Comments` or `--version`.
- **Remediation:** In `verify-release-versions.ps1`, fail on `dirty=true` when `-Tag` is specified (release mode). Optionally warn/error in `build.rs` if `SCRATCHPAD_GIT_SHA` diverges from `HEAD` when `.git` is available.

#### `SC-13` — Attestation version, detached checksum signing, and PDB archival notes
- **Location:** `.github/workflows/release.yml:151`, `256-263`, `273`, `277`; `docs/release-pipeline.md:35`
- **Evidence & Notes:**
  - `actions/attest-build-provenance` is pinned to `v2.4.0` (older v2 line). Plan upgrade to current `actions/attest` / latest major release.
  - Attestation happens in `sign-and-publish` after `download-artifact`; `build-and-verify` does not emit a separate pre-signing attestation. This is acceptable for SLSA Build L2, but does not cryptographically link pre-sign vs post-sign bytes across the job boundary.
  - `dist/SHA256SUMS.txt` has no detached PGP/Cosign signature — GitHub artifact attestation covers `dist/SHA256SUMS.txt` directly, so document `gh attestation verify` in `docs/release-pipeline.md` and release notes so users do not rely solely on `SHA256SUMS.txt` hosted alongside the binaries.
  - `dist/RELEASE_NOTES.md` is not attested or included in `SHA256SUMS.txt` (expected for Markdown release body, worth noting).
  - **PDB archival:** Publishing `scratchpad-<ver>-windows-x86_64.pdb` publicly (`release.yml:277`) is reasonable for an `MIT OR Apache-2.0` app and enables crash symbolication. Signing the outer `setup.exe` does not alter `scratchpad.exe`'s RSDS debug GUID/age, so PDB matching remains valid. Once inner `scratchpad.exe` signing is added (`SC-03`), verify the RSDS GUID still matches the published PDB (Authenticode signing updates PE checksum/security directory, not CodeView debug records). Monitor PDB file size with `debug = "full"` against GitHub's 2 GiB release-asset limit.

#### `SC-14` — Minor workflow & documentation hygiene
- **Location:** `.github/workflows/release.yml:5-6`, `57-65`, `84`; `.github/workflows/ci.yml:32`
- **Evidence:**
  - `release.yml:5-6` triggers on any `v*` tag (fails fast in `meta` if it doesn't match `Cargo.toml`, so safe, though noisy for non-version `v*` tags).
  - `release.yml:57-65`: `workflow_dispatch` with `dry_run: false` silently behaves as a dry-run (`$isTag` is `false`). Add an explicit failure/warning so operators are not surprised.
  - `release.yml:84` installs `rustfmt, clippy` even though `release.yml` never runs them.
  - `orhun/git-cliff-action` receives no `GITHUB_TOKEN` (`release.yml:199-204`); good for least-privilege, though unauthenticated API calls risk 403 rate limits on shared GitHub-hosted runner IPs (eliminated by `SC-02`'s direct pinned binary download).
  - `dtolnay/rust-toolchain` SHA `e3de266d830a87de7ef0d2a8fd0427848d6e58f1` must reside on upstream `master` history or GitHub may garbage-collect the commit.

---

## Unsigned Windows Defender SmartScreen Behavior & Signing Options

### Exact behavior for unsigned builds today
1. **Mark-of-the-Web (MotW):** Browsers and download clients attach NTFS ADS `Zone.Identifier` (`ZoneId=3`) to downloaded `Scratchpad-<ver>-windows-x86_64-setup.exe` and `Scratchpad-<ver>-windows-x86_64-portable.zip`.
2. **Browser warning:** Edge and Chrome may flag newly uploaded unsigned executables/archives as *"isn't commonly downloaded"* / *"may be dangerous"*, requiring **Keep -> Show more -> Keep anyway**.
3. **SmartScreen dialog:** Launching the setup exe displays the blue **"Windows protected your PC"** interstitial (*"Microsoft Defender SmartScreen prevented an unrecognized app from starting."*). Only **"Don't run"** is initially visible. Users must click **"More info"** (which displays `App:` and `Publisher: Unknown publisher`) -> **"Run anyway"**.
4. **Portable ZIP propagation:** Extracting `Scratchpad-*-portable.zip` via Windows Explorer preserves `Zone.Identifier` on `scratchpad.exe`, triggering the same SmartScreen interstitial on first launch.
5. **UAC interaction:** Because `packaging/windows/scratchpad.iss:52` sets `PrivilegesRequired=lowest`, users do **not** get a separate UAC elevation prompt (only SmartScreen).
6. **Managed / locked-down devices:** Windows Smart App Control (Enforcement mode on clean Windows 11 installs), WDAC, and AppLocker **hard-block** unsigned binaries with no "Run anyway" override.

### Signing option implications (OV vs EV vs Azure Trusted Signing vs SignPath)

| Option | Private Key Storage | Compatible w/ current `PFX` script? | SmartScreen Reputation | Notes |
|---|---|---|---|---|
| **OV cert (new)** | Hardware / cloud HSM required (no `.pfx` export since June 2023) | **No** | Builds reputation gradually over downloads | Needs cloud HSM KSP/API integration in CI. |
| **EV cert (new)** | Hardware / cloud HSM required (no `.pfx` export since June 2023) | **No** | Builds reputation gradually (**no longer instant bypass** since 2024) | Higher cost for limited SmartScreen advantage over OV/Trusted Signing. |
| **Azure Trusted Signing** | Managed cloud HSM, OIDC (`id-token: write`) | Needs action/plugin swap | Builds reputation cleanly in Microsoft ecosystem | No PFX/password secrets; verify regional/entity eligibility. |
| **SignPath Foundation** | Managed cloud HSM | Needs integration swap | Same OV/org reputation rules | Free option for qualifying open-source (`MIT OR Apache-2.0`) projects. |

---

## Artifact Signing & Provenance Flow

Current order in `.github/workflows/release.yml`:

```mermaid
flowchart LR
  A["build-and-verify:<br/>cargo build --release --locked"] --> B["ISCC builds<br/>setup.exe (unsigned)"]
  A --> C["Compress-Archive<br/>portable.zip (unsigned exe)"]
  A --> D["Copy scratchpad.pdb"]
  B --> E["SHA256SUMS.txt<br/>+ verify versions + lifecycle test"]
  C --> E
  D --> E
  E --> F["git-cliff-action<br/>(unpinned latest in same job!)"]
  F --> G["upload-artifact<br/>release-bundle"]
  G --> H["sign-and-publish:<br/>download-artifact (no hash check)"]
  H --> I["sign-windows.ps1<br/>setup.exe ONLY (fail-open)"]
  I --> J["Recompute SHA256SUMS.txt"]
  J --> K["attest-build-provenance v2.4.0<br/>(all 4 final assets)"]
  K --> L["softprops/action-gh-release<br/>draft: true"]
```

**Recommended ordering fix:** Move `git-cliff` out of the artifact-building job (`SC-02`), sign `scratchpad.exe` *before* `ISCC` (with `SignedUninstaller=yes`) and `portable.zip` creation (`SC-03`), verify `SHA256SUMS.txt` on download (`SC-09`), fail closed once secrets exist (`SC-04`), re-run `signtool verify /pa /all` + smoke test, recompute `SHA256SUMS.txt`, attest all 4 final assets, and publish draft release.

---

## Positive Controls Verified

- Top-level `permissions: {}` in both `ci.yml:10` and `release.yml:15`, with minimal job-level scopes (`contents: read` for build/CI; `contents: write`, `id-token: write`, `attestations: write` only in `sign-and-publish`).
- `persist-credentials: false` on all 3 `actions/checkout` steps (`ci.yml:27`, `release.yml:40`, `release.yml:228`).
- Zero `${{ }}` expressions interpolated inside any `run:` script block across both workflows (all passed via `env:`).
- `sign-and-publish` uses `sparse-checkout` limited strictly to `scripts/sign-windows.ps1` (`release.yml:229-230`).
- `Cargo.lock` is git-tracked and contains only `registry+https://github.com/rust-lang/crates.io-index` sources.
- `crates/scratchpad-app/build.rs` uses argv-based `Command::new` (no shell) and `escape_c_string` (`build.rs:148-159`) strips ASCII control characters and escapes `\`/`"` before writing `version_macros.h`.
- `SHA256SUMS.txt` is recomputed *after* signing and *before* `actions/attest-build-provenance`, and no step mutates the 4 attested assets between attestation and draft release creation.
- `release.yml:270` creates a **draft** release (`draft: true`), keeping a human approval gate before public publication.
- `scripts/verify-release-versions.ps1` runs `--version` directly via `ProcessStartInfo` with `UseShellExecute = $false` and a 10s timeout.

---

## Repository Settings Outside Source Control (Verify Manually)

1. **`release` GitHub Environment:** Confirm deployment branch/tag policy restricts deployments strictly to `v*` tags and configure required reviewers before provisioning signing credentials.
2. **Tag rulesets / branch protection:** Protect `v*` tags from force-push/deletion and require passing CI checks + PR review on `main`/`master`.
3. **Actions permissions:** Set repository Actions policy to allow only verified/pinned actions and disable approving PR runs from first-time external contributors without review.
4. **Release artifact visibility:** Confirm whether `scratchpad-<ver>-windows-x86_64.pdb` and `release-bundle` (14-day retention) meet your public disclosure expectations.
