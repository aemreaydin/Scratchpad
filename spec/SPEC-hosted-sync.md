# Spec: `hosted-sync` — V1 (Phase 2)

**Capability map:** [capability-map-sync.md](./capability-map-sync.md)
**Intent:** [multi-device-sync.md](../docs/intent/multi-device-sync.md)
**Depends on:** [SPEC-vault-storage.md](./SPEC-vault-storage.md), [SPEC-sync-engine.md](./SPEC-sync-engine.md), [SPEC-sync-ui.md](./SPEC-sync-ui.md)

## Objective

Deliver Scratchpad's paid hosted sync subscription as an opt-in `SyncProvider` (`HostedSyncProvider`) backed by a lightweight, standard-encryption HTTPS sync service.

Specifically:
1. Sync the **exact same portable vault file set** (`*.md`, `.scratchpad/tabs.json`, `.scratchpad/settings.json`, `.scratchpad/themes/*`) as Phase 1 BYO — guaranteeing 100% data and behavior parity with zero changes to `vault-storage` or `sync-engine` reconciliation logic.
2. Provide effortless onboarding for paying desktop users (browser-delegated sign-in, normal password reset, subscription checkout/portal on web, OS keychain token storage, automatic device linking).
3. Keep open/type/close instant on the client: local edits commit locally first and push asynchronously via the background daemon (even after the popup hides to tray/menu bar); offline edits reconcile safely via optimistic concurrency (`409 Conflict` → `SyncEngine` conflict copies).
4. Keep free/local/BYO users 100% network-free — zero outbound sync requests unless the user explicitly signs into a Scratchpad Sync account.

## Tech Stack

- **Desktop client:** Rust `stable` (edition 2024), isolated in a dedicated Phase 2 `crates/scratchpad-sync` crate implementing `SyncProvider` (`HostedSyncProvider`) using a mature, security-hardened Rust HTTP/TLS client (`reqwest` or `ureq` with `rustls` + strict TLS 1.2+ certificate verification, zero `unsafe` C TLS bindings), plus OS credential store (`scratchpad-platform::keychain`: Windows Credential Manager `CredWriteW`/`CredReadW`, macOS Keychain `SecItem*`).
- **Sync backend (contract-first, backend-agnostic):** Standard HTTPS JSON API + relational store (users, entitlements, device registry, monotonic `sync_log`, object metadata, 30-day revision pointers) + S3-compatible object storage (content-addressed blobs encrypted at rest with AES-256/SSE-KMS) + web auth/billing portal (Stripe / Merchant-of-Record webhooks).
- **Zero-network invariant preserved** for `scratchpad-core` and `scratchpad-storage` (and `scratchpad-platform` outside `update`).

## Commands

- Format: `cargo fmt --check`
- Lint: `cargo clippy --workspace --all-targets --locked -- -D warnings`
- Workspace Tests: `cargo test --workspace --locked`
- Network Isolation Guard: `.\scripts\check-network-isolation.ps1` (updated strictly to allowlist the opt-in sync transport module while keeping `scratchpad-core` and `scratchpad-storage` 100% network-free)
- E2E Suite: `.\scripts\run-e2e.ps1 -Live` / `./scripts/run-e2e.sh --live`

## Project Structure

```text
crates/scratchpad-platform/src/
└── keychain.rs               # CredentialStore trait (Windows Credential Manager / macOS Keychain)
crates/scratchpad-sync/       # Dedicated Phase 2 crate: mature Rust HTTP/TLS client + HostedSyncProvider implementing SyncProvider (zero startup traffic unless signed in)
crates/scratchpad-app/src/
├── hosted_sync.rs            # Bridges HostedSyncProvider + HostedSyncUiController into SyncService
└── settings_view.rs          # Plugs HostedSyncUiController into the reserved SettingsSection::Sync account slot
server/                       # Backend-agnostic hosted sync API & migrations implementing /v1/sync/* contract
├── migrations/               # Schema: users, subscriptions, devices, vault_objects, sync_log (30-day revision retention)
└── src/                      # Auth verification, entitlement middleware, /v1/sync/* endpoints, billing webhook
```

## Architecture, API Contract & Code Style

### Authentication, Entitlements & Keychain
- **Sign-in flow (Browser PKCE):**
  1. User clicks **Sign In to Scratchpad Sync** in Settings → opens `https://sync.scratchpad.app/auth/desktop?code_challenge=...&redirect_uri=http://127.0.0.1:<ephemeral_port>/callback` in the default system browser (validated via `is_allowed_external_url`).
  2. User completes normal login, signup, password reset, or subscription checkout on the web.
  3. Web redirects back to the ephemeral loopback listener with an authorization `code` + CSRF `state`.
  4. Desktop exchanges `code` + `code_verifier` for short-lived `access_token` (15m) + rotating `refresh_token` (90d), storing tokens **exclusively** in OS Keychain (`scratchpad-platform::keychain`).
- **Device identity:** Reuses machine-local `LocalState.device_id` (only transmitted after explicit sign-in) plus human-readable OS hostname label shown in the web device list so users can revoke a lost laptop anytime.
- **Graceful subscription expiry:**
  - If server returns `402 Payment Required` (`subscription_inactive`): `HostedSyncProvider` transitions to `SyncStatus::SubscriptionInactive`, pauses uploads/downloads cleanly, leaves all local vault files 100% readable/editable, and shows a non-blocking **Manage Subscription** link in Settings.

### HTTP Sync Protocol (`/v1/sync/*`)

All endpoints require `Authorization: Bearer <access_token>` over HTTPS (TLS 1.2+) and `X-Scratchpad-Device: <device_id>`.

1. **Pull delta changes:** `GET /v1/sync/changes?cursor=<u64>&limit=100`
   ```json
   {
     "cursor": "4821",
     "has_more": false,
     "changes": [
       {
         "path": "Meeting Notes.md",
         "rev": 14,
         "sha256": "e3b0c442...",
         "size_bytes": 1240,
         "deleted": false,
         "download_url": "https://blobs.scratchpad.app/..."
       }
     ]
   }
   ```
   - `HostedSyncProvider::pull_changes` downloads any non-deleted blob whose `sha256` differs from local `SyncLedger`, verifies the downloaded bytes match `sha256`, and returns a `PullBatch` directly to `SyncEngine`.

2. **Push local changes (optimistic concurrency):** `POST /v1/sync/push`
   - Request uploads new blobs (inline base64 for `<= 64 KiB` notes or pre-signed upload URL for larger files up to `16 MiB`) and submits a batch:
   ```json
   {
     "items": [
       {
         "path": "Meeting Notes.md",
         "base_rev": 14,
         "sha256": "9f86d081...",
         "size_bytes": 1312,
         "deleted": false,
         "content_b64": "..."
       }
     ]
   }
   ```
   - Server executes an atomic per-item CAS check (`WHERE vault_id = $1 AND path = $2 AND rev = $3` or insert if `base_rev == null`):
     - **Accepted:** bumps `rev`, appends to `sync_log` with monotonic `cursor`, returns `{ "status": "accepted", "path": "...", "rev": 15 }`.
     - **Conflict (`409` per-item result):** returns `{ "status": "conflict", "path": "...", "server_rev": 15, "server_sha256": "...", "server_deleted": false, "download_url": "..." }`.
   - `HostedSyncProvider::push_changes` maps these 1-to-1 into `Vec<PushItemOutcome>`, so `SyncEngine` automatically creates the exact same conflict copy (`<stem>.conflict-<device>-<ts>.md`) or union-merges `.scratchpad/tabs.json`!

3. **Background flush & low-latency wake:**
   - **Push:** debounced `500ms` after local commit, plus immediate flush when popup hides to tray/menu bar. On hard app quit (`Cmd+Q` / tray Quit), local vault files flush immediately and the cloud push gets a bounded `1500ms` best-effort flush window; any unfinished push stays in the local dirty queue and completes automatically on next launch.
   - **Pull:** runs on startup, popup show/focus, OS sleep/wake, manual **Sync Now**, plus an opt-in low-overhead wake check (adaptive interval e.g. `30s` active / paused while idle on battery, or SSE push notification when active) so changes on Machine A arrive on Machine B within seconds.

### Server Data Model & Limits (Reference Schema)
- `users (id, email, created_at)`
- `subscriptions (user_id, provider_customer_id, status, plan, current_period_end)`
- `devices (id, user_id, device_id, label, platform, last_seen_at, revoked_at)`
- `vault_objects (vault_id, path, rev, sha256, size_bytes, deleted, updated_at)` — `PRIMARY KEY (vault_id, path)`
- `sync_log (vault_id, cursor BIGSERIAL, path, rev, sha256, size_bytes, deleted, created_at)` — indexed on `(vault_id, cursor)` for O(delta) pulls
- **Blob storage:** `blobs/<vault_id>/<sha256>` (immutable, content-addressed, SSE-KMS/AES-256 encrypted at rest). Retaining prior `sync_log` pointers + blobs for 30 days enables version-history recovery as a Paid Sync perk with near-zero extra complexity.
- **Validation & quotas:** Server enforces identical `VaultRelPath` rules (`*.md`, `.scratchpad/tabs.json`, `.scratchpad/settings.json`, `.scratchpad/themes/*`), `MAX_DOC_BYTES = 16 MiB`, per-account quota (e.g., `1 GiB` / `10,000` files), and rate limiting.

### Dual-Sync Guard (BYO Folder + Hosted Sync)
- If a user enables Paid Hosted Sync while `LocalState.vault_dir` points inside a detected cloud-synced directory (`Dropbox`, `OneDrive`, `iCloud`, `Google Drive`), Settings displays an explicit warning and offers a one-click option to move the vault back to `<app_data_dir>/vault` so two sync engines don't fight over the same folder.

## Testing Strategy

- **Contract & protocol tests (mock HTTPS server in `crates/scratchpad-app/tests/`):**
  - Full two-machine (`device_a`, `device_b`) integration test running `HostedSyncProvider` against an in-process mock sync server:
    - Sequential edit A → B syncs within 1 cycle (`.md`, `tabs.json`, `settings.json`, custom theme).
    - Offline concurrent edit on A and B → `409 Conflict` → deterministic conflict copy on losing pusher + clean convergence on both machines.
    - Paginated `has_more: true` pull across 250+ files.
    - Token refresh (`401` → refresh token rotation → retry), revoked device handling, `402 SubscriptionInactive` graceful read-only cloud pause, transient `5xx`/offline retry with exponential backoff.
    - SHA-256 verification failure on tampered/truncated download rejected cleanly without corrupting vault.
- **Platform keychain tests (`crates/scratchpad-platform/tests/`):**
  - Store / retrieve / delete token round-trip on Windows Credential Manager and macOS Keychain (using isolated test service prefix).
- **Network isolation tests:**
  - Verify **zero** network calls occur when not signed into Hosted Sync.
  - Verify `.\scripts\check-network-isolation.ps1` passes with `scratchpad-core` and `scratchpad-storage` 100% network-free.

## Boundaries

- **Always:**
  - Keep `scratchpad-core` and `scratchpad-storage` 100% network-free.
  - Store auth tokens exclusively in OS Keychain (never in `local-state.json`, `<vault_dir>`, or logs).
  - Verify SHA-256 on every downloaded blob before passing bytes to `SyncEngine`.
  - Keep local notes 100% accessible and editable if offline or if subscription lapses.
  - Never transmit machine-local state (`local-state.json`, window bounds, telemetry) to the sync server.
- **Ask first:**
  - Selecting the specific Rust HTTP/TLS crate pair (`ureq` vs. `reqwest` + `rustls`) when Phase 2 starts and updating `scripts/check-network-isolation.ps1` to allowlist `crates/scratchpad-sync` strictly while keeping `scratchpad-core`, `scratchpad-storage`, and `scratchpad-platform` network-crate-free.
  - Choosing the production cloud hosting stack / billing processor (Stripe vs. Paddle/LemonSqueezy) and pricing tiers when Phase 2 begins.
- **Never:**
  - Make any outbound sync request when the user is signed out.
  - Hold user notes hostage or delete local vault files on subscription cancellation.
  - Implement custom cryptography or claim zero-knowledge E2EE in marketing copy while using standard server-managed encryption.

## Success Criteria

1. A new user on Machine A signs in via browser PKCE, activates Paid Sync, writes notes, edits portable settings, and adds a custom theme — and Machine B (signed into the same account) receives the exact vault state automatically within a few seconds.
2. Offline concurrent edits on Machine A and Machine B resolve via the exact same `SyncEngine` conflict-copy and `tabs.json` union-merge behavior as Phase 1 BYO — zero silent overwrites, zero duplicate sync logic.
3. Open/type/close remains instant (`--bench-latency` within budgets); edits made right before hiding the popup finish pushing in the background.
4. Free/BYO users incur **zero** sync network traffic and require no account.
5. Subscription expiry pauses cloud sync gracefully while leaving all local files intact and switchable to BYO folder sync.
6. All unit, two-machine mock-server integration, keychain, E2E, Clippy `-D warnings`, and network isolation checks pass.

## Out of Scope (Deferred)

- **Zero-knowledge E2EE / recovery-key vault encryption:** Explicitly out of scope per confirmed intent (standard TLS + encryption at rest with normal login/password reset).
- **Mobile apps (iOS / Android) & Web note editor:** Deferred to future versions (the `/v1/sync/*` JSON+blob API naturally supports them later without protocol changes).
- **Real-time collaborative editing / shared multi-user vaults / public note publishing:** Deferred to V2+.
- **Full desktop version-history browser UI:** Server retains 30-day revision pointers from day 1; rich in-app diff/restore UI is deferred to Phase 2.1 (web restore or simple rollback first).

## Open Questions

None — all resolved:
1. **Desktop HTTP transport:** Approved — use a mature, security-hardened Rust HTTP/TLS crate (`rustls`-backed) isolated inside a dedicated Phase 2 `crates/scratchpad-sync` crate.
2. **Backend stack:** Approved — keep the `/v1/sync/*` HTTP contract backend-agnostic until Phase 2 kicks off.
3. **30-day revision retention:** Approved — retain 30-day content-addressed revision pointers in the server schema from day 1.
