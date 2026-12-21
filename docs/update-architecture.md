# Update Architecture & Trust Transfer

## Invariant Amendment (`CLAUDE.md`)

- `scratchpad-core` and `scratchpad-storage` remain 100% network-free.
- Zero third-party HTTP/TLS/crypto crates are added to `Cargo.toml` or `Cargo.lock`.
- All outbound update traffic is isolated in `scratchpad-platform::update` using native OS HTTPS (`WinHTTP` on Windows; `NSURLSession` `ephemeralSessionConfiguration` on macOS) and OS-native crypto (`BCrypt` ECDSA P-256 + SHA-256 + `WinVerifyTrust` on Windows; `CommonCrypto` + `Security.framework` on macOS).
- Zero telemetry: no persistent install ID, no fingerprinting headers, generic `User-Agent: Scratchpad`, and zero startup/background requests unless `auto_check_updates = true`.

## Platform Support Matrix

| Install Mode | Detection Rule | Behavior |
|---|---|---|
| `WindowsNsis` | `current_exe()` matches `%LOCALAPPDATA%\Programs\Scratchpad\scratchpad.exe` or HKCU uninstall `InstallLocation` + sibling `uninstall.exe` (and not under `target\debug`/`target\release`) | Full verified check, staged download, reparse-point check, SHA-256 + ECDSA P-256 + `WinVerifyTrust` (fail-closed when `authenticode_required = true`), open-handle TOCTOU-free handoff to NSIS `/S` with `cwd = System32` |
| `WindowsPortable` | Windows exe outside NSIS install dir and outside Cargo `target\` | Check + signed manifest verification + safe browser download via `open_url_safe` |
| `MacOsBundle` | `current_exe()` inside `*.app/Contents/MacOS/` outside Cargo `target\` | Check + signed manifest verification + safe browser download until Developer ID + notarized macOS release job ships in `release.yml` |
| `DevBuild` | Executable inside `target/debug` or `target/release` | Check-only status; never runs an installer |
| `Unsupported` | Any other platform/layout | Honest manual-update status |

## Signed Manifest (`update-manifest.json` + `update-manifest.json.sig`)

Transport security (HTTPS) is separated from artifact trust (detached signature). `SHA256SUMS.txt` is never trusted by HTTPS origin alone.

### Canonical Signing Payload
- `update-manifest.json.sig` contains a 64-byte IEEE P1363 ECDSA P-256 signature (`r || s`, base64-encoded in JSON/sidecar or raw `.sig` bytes) computed over the exact UTF-8 bytes of `update-manifest.json` using SHA-256.
- Format of `update-manifest.json.sig` (UTF-8 JSON):
  ```json
  {
    "key_id": "2026-release-1",
    "algorithm": "ecdsa-p256-sha256-p1363",
    "signature_base64": "<base64 of 64-byte r||s>"
  }
  ```
- Required fields in `update-manifest.json`:
  - `schema_version`: `1`
  - `sequence`: strictly monotonically increasing `u64` (blocks rollback & replay)
  - `version`: pure SemVer `X.Y.Z` or `X.Y.Z-pre.N` (no `+build`)
  - `channel`: `"stable"` or `"prerelease"`
  - `published_at_unix`: Unix seconds (`i64`)
  - `expires_at_unix`: Unix seconds (`i64`, bounds freeze attacks; default 180 days from publish)
  - `min_supported_version`: optional SemVer floor
  - `yanked`: `bool` (allows retracting a broken release)
  - `release_notes`: short Markdown/text excerpt
  - `release_url`: HTTPS URL on `github.com/aemreaydin/Scratchpad/releases/`
  - `assets[]`: per-`(os, arch, kind)` records with `filename`, `url` (HTTPS pinned to allowlisted GitHub Release/object host), `size_bytes`, `sha256_hex`, `authenticode_required`, optional `authenticode_thumbprint`, optional `macos_team_id`.

### Key Rotation Plan
1. Embed `TRUSTED_MANIFEST_KEYS` in `crates/scratchpad-platform/src/update/manifest.rs` with `key_id`, uncompressed P-256 public coordinates (`x`, `y`), `status` (`Active | Deprecated | Revoked`), and optional `not_after_unix`.
2. Ship release `N` containing both old key (`Active`) and new key (`Active`) before rotating CI secret `UPDATE_MANIFEST_SIGNING_KEY_PK8_B64`.
3. Switch CI signing to the new key; mark the old key `Deprecated` (or `Revoked` in case of compromise) in release `N+1`.
4. To revoke a compromised key immediately, publish a release signed by the backup key with the compromised key marked `Revoked`.

## Rollback, Freeze, Mix-and-Match & TOCTOU Defenses
- **Rollback**: reject if `manifest.sequence < last_seen_manifest_seq` or `manifest.published_at_unix < last_seen_manifest_timestamp` or `semver_cmp(manifest.version, current_version) <= 0`.
- **Freeze**: reject if `now_unix > manifest.expires_at_unix` (with bounded 1-hour clock-skew grace only on `published_at_unix`).
- **Mix-and-match**: every asset's `size_bytes`, `sha256_hex`, `os`, `arch`, `kind`, and `url` live inside the single signed manifest JSON bound to `version` and `sequence`.
- **Prerelease isolation**: stable channel rejects prerelease versions (`!pre.is_empty()` or `channel != "stable"`).
- **Staging & TOCTOU**: stage under `%LOCALAPPDATA%\Scratchpad-Updates` (outside install dir and data dir); reject reparse points on root and staged file (`ReparsePointRejected`); verify exact size, SHA-256 (streamed in 64 KiB chunks), and Authenticode while holding a `FILE_SHARE_READ`-only handle (`CreateFileW` with `FILE_FLAG_OPEN_REPARSE_POINT`, preventing concurrent writers), and spawn installer with `/S /RELAUNCH=1` and `current_dir` from `GetSystemDirectoryW` while the read-only lock stays held.
- **Yanked releases**: if a newer release is marked `yanked: true`, clients refuse to offer or install it.
- **NSIS handoff invariants**: `WM_APP_QUIT` (5s) + `--quit` (2s), `HKCU\...\Run\Scratchpad` preserved across upgrades, `%LOCALAPPDATA%\Scratchpad` WAL/snapshots untouched.

## Rate Limits & Backoff
- Prefer static release asset manifest URL (`https://github.com/aemreaydin/Scratchpad/releases/latest/download/update-manifest.json` for stable) which bypasses the 60 req/hr unauthenticated GitHub REST API limit; still send `If-None-Match` (ETag) when cached, handle `304 Not Modified`, and apply bounded exponential backoff respecting `Retry-After` on `403`/`429`/`5xx`.
