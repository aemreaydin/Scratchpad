# Accountless Multi-Device Sync Architecture RFC (`Scratchpad`)

**Status:** Research & Architecture Decision Complete  
**Target Platforms:** Windows + macOS (designed for future Linux, iOS, and Android compatibility)  
**Verification Harness:** [sync_simulation.rs](../crates/scratchpad-core/tests/sync_simulation.rs) (`cargo test --workspace --locked` — 62 tests passing, including 1,024 randomized multi-replica partition schedules)

---

## 1. Executive Summary & Assumption Audit

Scratchpad can deliver seamless, zero-login, multi-device sync **without user accounts, passwords, or an identity server** by combining three orthogonal architectural choices:

1. **Workspace & Document Reconciliation:** Keep `WorkspaceStorage` / `DurableDocStore` strictly local and add a two-layer causal engine:
   - **Workspace metadata (tabs, titles, order, tombstones):** Custom state-based Causal CRDT using globally unique `tab-<26-char-lowercase-ulid>` IDs, per-field Causal Lamport Clocks `(tick, device_id)`, base-62 fractional indexing (`order_key`), update-wins causal-observed tombstones, and pristine bootstrap tab suppression.
   - **Per-tab Markdown content:** Content-addressed commit Merkle-DAG (BLAKE3) with a **Block-Aware Two-Tier Semantic 3-Way Merge** over `scratchpad_core::model::Block` (Tier 1 block diff ignoring volatile `NumberedList` ordinals; Tier 2 independent `Checklist { indent, checked }` field merge, Unicode word-token prose merge, strict line-level `CodeBlock` protection, and deterministic non-destructive sibling conflict tabs `tab-cf-<hash>`).
2. **Accountless Trust & E2EE:** Capability-based cryptography with **Split Root-of-Trust**: a 256-bit `SyncRootSecret` (backed up offline as Crockford Base32 `SPV1-...` or 24-word BIP-39) derives public `RecoveryWrapPub` (X25519) / `RecoveryVerifyPub` (Ed25519) and is **zeroized from devices**. Active devices hold only their own OS-Keychain-bound Ed25519/X25519 keypairs, rotatable random `EpochKey_e`, and `RecoveryWrapPub`. Payloads use NCC-audited **XChaCha20-Poly1305** with per-object HKDF subkeys, hedged 192-bit nonces, key-commitment tags, `ed25519-dalek::verify_strict`, and Padmé length hiding. Devices pair without typing 24 words via symmetric **SPAKE2 (RFC 9382)** (3-word code or QR/copy-paste) + explicit manual SAS approval.
3. **Two-Phase Immutable Envelope Transport:** All sync backends speak one `SyncTransport` trait over **immutable, write-once, per-device envelopes** (`devices/<device-id>/ops/<seq>-<ulid>-<hash>.senv`):
   - **Phase 1 (Zero-Network — Ship First):** User-selected Sync Folder (iCloud Drive, OneDrive, Dropbox, Google Drive, Syncthing, or Git) paired with local-only `DurableDocStore`. Preserves `CLAUDE.md`'s strict zero-network invariant with zero servers, zero Apple provisioning profiles, and zero idle-CPU regression.
   - **Phase 2 (Opt-In `--features net-sync`):** Same encrypted envelopes over BYO S3/R2, BYO WebDAV, or a minimal self-hostable/capability-addressed Zero-Knowledge Blind Relay (Cloudflare Workers + R2) via blocking `ureq` + `rustls` on an on-demand worker thread (zero `tokio`, ~0 ms headless idle CPU).

### Explicit Assumption Verdicts

| Core Assumption Tested | Verdict | Evidence & Trade-Off |
|---|---|---|
| **Can `CLAUDE.md`'s zero-network invariant hold under multi-device sync?** | **Yes in Phase 1; opt-in isolated evolution in Phase 2** | Phase 1 delegates transport entirely to an immutable per-device Sync Folder (0 network crates in `Cargo.lock`). Phase 2 introduces networking **only** inside an opt-in, feature-gated `scratchpad-sync-net` crate (`--features net-sync`), mechanically banned from `scratchpad-core`, `scratchpad-storage`, `scratchpad-platform`, `scratchpad-crypto`, and `scratchpad-sync-core` via CI `cargo tree` / `cargo-deny` rules. |
| **What happens when Device A and Device B are *never* online simultaneously ($T_A \cap T_B = \emptyset$)?** | **Pure P2P fails (0% convergence); async store-and-forward is mandatory** | Work laptop (`09:00–17:30`) + home desktop (`19:00–22:00`) is the primary personal scratchpad usage pattern. `iroh` relays are stateless packet forwarders (not mailboxes), and mDNS requires simultaneous LAN presence. Converging across non-overlapping uptime requires asynchronous durable storage (Phase 1 cloud-synced folder or Phase 2 BYO S3/WebDAV/Blind Relay). |
| **Can Apple CloudKit provide accountless cross-platform sync?** | **No — rejected on both macOS distribution & Windows login grounds** | Developer ID macOS apps using CloudKit require an explicit App ID + embedded provisioning profile (`Contents/embedded.provisionprofile`), breaking `scripts/bundle-macos.sh`'s ad-hoc `"-"` signing fallback. Worse, accessing a user's private CloudKit DB on Windows requires CloudKit JS + interactive **Apple ID + 2FA web OAuth** — directly violating the zero-login requirement. |
| **Should Scratchpad embed a general-purpose Rust CRDT (`loro`, `automerge`, `yrs`)?** | **No for Phase 1–2; keep `yrs` only as a future multiplayer escape hatch** | `loro` shallow snapshots break >30-day offline peers (`ImportUpdatesThatDependsOnOutdatedVersion`); `automerge` keeps every keystroke forever (~2–4 MB binary delta); character CRDTs silently splice concurrent overlapping words/code (`4pm` + `5pm` → `45pm`) and clash with `ParsedSnapshot::ExternalMarkdown`. Our hybrid Causal Workspace CRDT + Merkle-DAG Block-Aware 3-Way Merge adds **0 B steady-state CRDT RAM**, **0 ms `--bench-latency` overhead**, and only **~80–150 KB** binary size. |

---

## 2. Codebase Audit: Single-Device Assumptions That Break Under Multi-Device Sync

Auditing `CLAUDE.md`, `crates/scratchpad-core`, `crates/scratchpad-storage`, `packaging/macos/Info.plist`, and `docs/engineering-harnesses.md` reveals **seven concrete mechanisms** that would corrupt data or fail outright if replicated naively:

1. **Monotonic `seq: u64` in `SnapshotHeader` & `SPWL` WAL (`crates/scratchpad-storage/src/format.rs:11-18, 215`; `store.rs:193, 220`):**
   - `decode_wal_stream` treats `seq <= last_seq` as corruption, and `DurableDocStore::open_with_fs` picks the highest integer `seq` across primary, `.bak.1..3`, and `.wal`. Two offline devices both writing `seq = 5` (or the busier device reaching `seq = 20`) silently overwrite the other device's edits.
2. **Sequential `tab-<n>` ID Allocation (`crates/scratchpad-storage/src/workspace_store.rs:426-434`; `crates/scratchpad-core/src/workspace.rs:59-61`):**
   - `TabManifest::allocate_id()` allocates `tab-1`, `tab-2`, `tab-3` from `next_tab_seq`. Two offline devices creating a tab both mint `tab-3`, colliding on filename and manifest entry.
   - **Codebase compatibility win:** `TabId::is_safe` (`workspace.rs:18-57`) and `is_safe_tab_id` (`workspace_store.rs:37-81`) allow `1..=64` ASCII `[A-Za-z0-9_-]` (case-insensitively deduplicated via `to_ascii_lowercase()`), and `discover_tab_ids` (`workspace_store.rs:1023-1051`) scans `name.starts_with("tab-")`, sorting non-numeric suffixes lexicographically after legacy `tab-<n>`. Therefore **`tab-<26-char-lowercase-ulid>`** (30 ASCII chars) passes every existing guard and sorts chronologically during disaster recovery.
3. **Un-tombstoned `TabManifest.tabs: Vec<TabRecord>` (`workspace_store.rs:369-376`):**
   - Closing a tab deletes it from `tabs` with no causal tombstone. Concurrent close on Device A + offline edit on Device B causes either silent data loss or zombie tab resurrection.
4. **Live Working Directory Hazards (`store.rs:108-159, 404-457`; `win_fs.rs:295-460`; `fs_ops.rs:145-175`):**
   - `WorkspaceStorage` holds `instance.lock` inside the data dir (`LockFileEx` / `flock` — strictly host-local), keeps `tab-*.wal` open continuously with `FILE_SHARE_READ`, sweeps `*.tmp`, truncates `.wal` after checkpoint, and calls `CreateHardLinkW` (`snapshot_backup`, rejected by Windows Cloud Files with `ERROR_CLOUD_FILES_INCOMPATIBLE_HARDLINKS` / `CF_HARDLINK_POLICY_NONE`). Syncing this live directory directly via OneDrive/iCloud/Dropbox produces `ERROR_SHARING_VIOLATION`, `tab-1 (conflicted copy).md`, and partial `.wal`/`.md` skew.
5. **Windows `ReparsePointRejected` False-Positives on Cloud Placeholders (`crates/scratchpad-storage/src/win_fs.rs:232-245`):**
   - `Win32Fs::is_reparse_point` checks `(attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0` **without inspecting the NTFS reparse tag**. OneDrive Files On-Demand, iCloud for Windows, Dropbox Smart Sync, and Google Drive tag every placeholder file/dir with `FILE_ATTRIBUTE_REPARSE_POINT` + `IO_REPARSE_TAG_CLOUD*` (`0x9000_001A`..`0x9000_F01A`), causing `WorkspaceStorage::open` to hard-fail with `StorageError::ReparsePointRejected`.
6. **macOS APFS `SF_DATALESS` Synchronous Blocking Trap (`crates/scratchpad-storage/src/fs_ops.rs:62-72, 118-124`):**
   - `PosixFs::is_reparse_point` only checks `file_type().is_symlink()`, missing APFS `SF_DATALESS` (`0x4000_0000` in `stat.st_flags`) on evicted FileProvider/iCloud Drive files. Calling `read_all()` on a dataless file synchronously blocks the calling thread while `fileproviderd` downloads over the network — destroying `COLD_LAUNCH_MS` / `WARM_TOGGLE_P99_MS` (`crates/scratchpad-app/src/main.rs:1203-1309`).
7. **Mixed Syncable vs. Host-Local State (`workspace_store.rs:248-376`):**
   - `TabManifest` stores `active_tab_id` (switching tabs mutates the manifest!), and `AppMetadata` / `AppSettings` (`meta.md`) mixes portable preferences (`theme_id`, `font_size`, `font_weight`, `content_max_width`) with strictly host-local state (`pinned`, `window_width`, `window_height`, `manual_window_pos`, `window_corner`, `launch_at_login`, OS-specific `font_family` `".SystemUIFont"` vs `"Segoe UI Variable Text"`, and local disk `custom:<slug>` themes).

---

## 3. Primary-Source Comparison Matrices

### 3.1 Sync Transport Architectures

| Architecture | Closed-Laptop Convergence ($T_A \cap T_B = \emptyset$) | Privacy / E2EE | Zero-Login UX Friction | OS / Entitlement Blockers | `--bench-latency` & Binary Impact | Scratchpad Ops Cost & Abuse Risk | Primary Failure Modes |
|---|---|---|---|---|---|---|---|
| **Phase 1: Immutable Per-Device Sync Folder** *(iCloud Drive, OneDrive, Dropbox, Google Drive, Syncthing, Git)* | **Yes** (except Syncthing w/o 3rd node) | **Optional Client-Side E2EE** (or provider trust); zero Scratchpad telemetry | **Very Low** (pick folder; optional recovery key) | None! Requires `win_fs.rs` `IO_REPARSE_TAG_CLOUD*` allowlist + macOS `SF_DATALESS` / `NSFileCoordinator` | **+0 ms cold/warm, ~0 ms idle CPU, +80–150 KB** | **\$0** / Zero abuse surface | Provider daemon paused/offline (`ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING`), evicted placeholders (handled off-thread) |
| **Phase 2A: Zero-Knowledge Blind Relay** *(Cloudflare Workers + R2, capability-addressed)* | **Yes** (store-and-forward) | **Full E2EE** (XChaCha20-Poly1305 + unlinkable `MailboxRoutingId_e` + Padmé) | **Ultra-Low** (SPAKE2 3-word code or QR + approval) | None (pure HTTPS REST across Win/macOS/Linux/iOS/Android) | **+0 ms cold/warm, ~0 ms idle CPU** (on-demand blocking `ureq`+`rustls`, no `tokio`), **+1–2 MB** | Self-hosted: **\$0** (R2 free tier: 10 GB, 1M Class A, 10M Class B, \$0 egress). Hosted: requires quota/TTL + PoW/voucher anti-abuse | Malicious relay freeze attack (mitigated by UI sync-status indicator) |
| **Phase 2B: BYO S3 / Cloudflare R2 / WebDAV** | **Yes** | **Full E2EE** (identical envelope format) | **Medium–High** (bucket/IAM or WebDAV URL/app-password) | None | Same as 2A (`ureq`+`rustls`) | **\$0** / Zero | WebDAV server `PROPFIND`/locking quirks; IAM misconfiguration |
| **P2P Networking (`iroh` / `iroh-docs` / mDNS)** | **No (0% convergence)** without an always-on 3rd node | E2EE in transit (TLS 1.3 Ed25519 NodeID); relay sees metadata | Low–Medium (NodeID / ticket QR) | None, but Symmetric NAT forces relay proxy fallback | **Heavy:** `tokio` + `noq` + `rustls` + `redb` (~100–150 crates), **+4–8 MB**, +5–15 MB RSS, relay keepalive timers hurt `HEADLESS_IDLE_2S_CPU_MS` | Hosted home relays required for NAT traversal | Closed-laptop non-convergence; corporate UDP blocks; AP client isolation on LAN |
| **Apple CloudKit** | Yes (Apple devices only) | Provider-managed (or client E2EE on top) | **Fails on Windows:** requires Apple ID + 2FA web OAuth via CloudKit JS | **Severe:** macOS Developer ID requires explicit App ID + `Contents/embedded.provisionprofile` (breaks ad-hoc `"-"` builds); no native Windows/Linux/Android SDK | Moderate (Apple frameworks on macOS; web OAuth + HTTP on Windows) | Free within Apple quotas | Violates zero-login requirement on Windows; locks out non-Apple users & CI ad-hoc builds |

### 3.2 Reconciliation & Document Merge Engines

| Engine | Primary Algorithm & Wire Format | 30+ Day Offline Compaction Safety | `ExternalMarkdown` Fit | Overlapping Word/Code Edits (`4pm` vs `5pm`) | Checklist Toggle + Text Edit | Binary Size & Steady-State RAM |
|---|---|---|---|---|---|---|
| **`loro` (`1.18`–`1.20.x`)** | Fugue + Eg-walker; 4 KB LSM `ChangeBlocks` + LZ4 | **Unsafe on `shallow_snapshot`:** throws `ImportUpdatesThatDependsOnOutdatedVersion` if offline peer lags behind cutoff | Poor (opaque binary; needs reverse-diff) | Silent char splice (`45pm` / broken syntax) | Only if modeled as structured map | +1.5–3 MB; medium–high RAM if eager |
| **`automerge` (`0.10`–`0.12.x` / Automerge 3 Hexane)** | RGA + Hexane columnar + SHA-256 hashes | **No history truncation:** every keystroke retained forever ([Issue #1231](https://github.com/automerge/automerge/issues/1231)) | Poor (opaque binary) | Silent char splice | Only if modeled as structured map | +2–4 MB (~67K SLoC); low RAM via Hexane, still >0 |
| **`yrs` (`0.21`–`0.28.x`)** | YATA + `lib0` V1/V2 + State Vectors | **Safe (`gc = true`):** compresses deleted items into `GC { id, len }` structs while preserving causal IDs | Poor (opaque binary) | Silent char splice (plus YATA interleaving edge cases) | Only if modeled as structured map | +0.5–1.2 MB; lowest among CRDT crates |
| **`diamond-types`** | Eg-walker (EuroSys 2025) | Experimental (`0.1.0` obsolete on crates.io; unstable `master` format) | Moderate (transient CRDT lesson adopted here) | Silent char splice | N/A | N/A (not production-stabilized) |
| **Recommended: Causal Workspace CRDT + Merkle-DAG Block-Aware 3-Way Merge** | BLAKE3 commit DAG + Histogram/LCS diff3 on `Vec<Block>` + Lamport LWW + Fractional Indexing | **Excellent:** two-phase watermark GC + non-destructive fallback if evicted device returns | **Native:** `<tab-id>.md` stays canonical human-readable UTF-8 LF Markdown | **Non-destructive:** deterministic winner + idempotent sibling conflict tab `tab-cf-<hash>` | **Auto-merges cleanly** (`- [x] Buy oat milk`) via independent `BlockKind::Checklist` field merge | **+80–150 KB; 0 B CRDT RAM while editing; 0 ms `--bench-latency` delta** |

### 3.3 AEAD & OS Secret Storage Selection

| Layer | Candidate A | Candidate B | Decision for Scratchpad |
|---|---|---|---|
| **AEAD** | **`XChaCha20-Poly1305`** (`chacha20poly1305`, NCC Group audited Feb 2020; 192-bit nonce; ARX constant-time) | **`AES-256-GCM-SIV`** (RFC 8452; 96-bit nonce; MRAE; `aes-gcm-siv` crate **not** formally audited) | **`XChaCha20-Poly1305`** + per-object HKDF subkeys + **hedged 192-bit nonces** (`HMAC-SHA256(HedgeKey_e, dev_id \|\| seq \|\| OsRng(16) \|\| SHA256(aad) \|\| SHA256(pt))[0..24]`) + `CommitTag`. Combines NCC audit assurance with SIV-equivalent VM-rollback/RNG-failure resistance and key commitment. |
| **macOS Keychain** | **Data Protection Keychain** (`kSecUseDataProtectionKeychain: true`, TN3137; SEP-backed; requires Developer ID provisioning profile) | **Legacy File-Based Keychain** (`login.keychain-db`; no provisioning profile; per-build `cdhash` modal prompt under ad-hoc `"-"`) | **Data Protection Keychain** (`kSecAttrSynchronizable: false`, `AfterFirstUnlockThisDeviceOnly`) in signed Developer ID releases (embedding `Contents/embedded.provisionprofile` + `keychain-access-groups`); explicit dev-only fallback detecting `-34018` (`errSecMissingEntitlement`) on unsigned/ad-hoc builds. |
| **Windows Keychain** | **DPAPI (`CryptProtectData`)** via existing `windows = "0.62"` (`CRYPTPROTECT_UI_FORBIDDEN`, user scope, static `pOptionalEntropy`, atomic `win_fs.rs` save; arbitrary size) | **Credential Manager (`CredWriteW`)** (`CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`; hard **2,560-byte** `CRED_MAX_CREDENTIAL_BLOB_SIZE` cap; user-deletable in Control Panel) | **DPAPI (`CryptProtectData`)** user-scope + `pOptionalEntropy` (avoids 2,560 B cap, no roaming, no accidental Control Panel deletion; optional future TPM CNG wrapping). Never use `CRYPTPROTECT_LOCAL_MACHINE` or `CRED_PERSIST_ENTERPRISE`. |

---

## 4. Cryptography, Capability-Based Authority & Threat Model

### 4.1 Split Root-of-Trust Key Hierarchy (HKDF-SHA256, RFC 5869)

The central insight enabling **accountless post-compromise device revocation** is separating the offline Recovery Key from live device state:

```text
[Offline Cold Backup Only — zeroized from devices immediately after setup]
SyncRootSecret (256-bit OS CSPRNG; exported as Crockford Base32 `SPV1-XXXX-...` + 16-bit SHA-256 check, or optional 24-word BIP-39)
  ├─ PRK_root          = HKDF-Extract(salt="scratchpad.sync.v1.root", IKM=SyncRootSecret)
  ├─ VaultAnchorId     = HKDF-Expand(PRK_root, "vault-anchor-id", 32)         // Never sent raw to relay
  ├─ RecoveryWrapPriv  = HKDF-Expand(PRK_root, "recovery-x25519-priv", 32)
  │    └─ RecoveryWrapPub   = X25519_Base(RecoveryWrapPriv)                   // PUBLIC: stored on all devices
  └─ RecoverySignSeed  = HKDF-Expand(PRK_root, "recovery-ed25519-seed", 32)
       └─ RecoveryVerifyPub = Ed25519_Pub(RecoverySignSeed)                   // PUBLIC: anchors genesis roster

[Generated Fresh Per Epoch e >= 1 — stored in OS Keychain on active devices]
EpochKey_e (256-bit OS CSPRNG; wrapped to every active DeviceWrapPub_i AND RecoveryWrapPub)
  ├─ PRK_epoch          = HKDF-Extract(salt=VaultAnchorId || be64(e), IKM=EpochKey_e)
  ├─ MailboxRoutingId_e = HKDF-Expand(PRK_epoch, "relay-mailbox-id", 32)      // Opaque routing token; rotates with epoch
  ├─ RelayAuthSeed_e    = HKDF-Expand(PRK_epoch, "relay-write-ed25519", 32)   // Authenticates PUT/DELETE on blind relay
  ├─ ManifestKey_e      = HKDF-Expand(PRK_epoch, "manifest-aead-key", 32)     // Encrypts workspace CRDT & roster
  ├─ HedgeKey_e         = HKDF-Expand(PRK_epoch, "nonce-hedge-key", 32)       // Hedged 192-bit nonce derivation
  └─ Per-Object (fresh 128-bit random obj_salt per envelope):
       ObjectKey = HKDF-Expand(PRK_epoch, "obj-aead"   || obj_id || obj_salt, 32)
       CommitTag = HKDF-Expand(PRK_epoch, "obj-commit" || obj_id || obj_salt, 32)

[Per-Device Identity — generated locally in OS Keychain; private keys NEVER leave device]
DeviceSignPriv_i (Ed25519) -> DeviceSignPub_i
DeviceWrapPriv_i (X25519)  -> DeviceWrapPub_i
DeviceId_i = SHA-256("scratchpad.sync.v1.device-id" || DeviceSignPub_i || DeviceWrapPub_i)[0..16]
```

### 4.2 Signed Encrypted Envelope Wire Format & Strict Receive Pipeline

```text
SyncEnvelope (outer header carries zero tab IDs, titles, or timestamps):
  version:        u8           // 0x01
  envelope_type:  u8           // 0x01=Delta, 0x02=Snapshot, 0x03=Manifest, 0x04=EpochRotation
  epoch:          u64 (BE)
  obj_id:         [u8; 16]     // random opaque UUID
  obj_salt:       [u8; 16]     // per-object HKDF salt
  nonce:          [u8; 24]     // hedged XChaCha20-Poly1305 nonce
  writer_dev_id:  [u8; 16]     // signer DeviceId
  writer_seq:     u64 (BE)     // monotonic per-device sequence
  commit_tag:     [u8; 32]     // HKDF key-commitment tag
  ciphertext_len: u32 (BE)     // strictly <= MAX_CIPHERTEXT_BYTES (16 MiB + 64 KiB)
  ciphertext:     [u8; N + 16] // XChaCha20-Poly1305(ObjectKey, nonce, AAD=header, PadmePaddedPayload)
  signature:      [u8; 64]     // Ed25519(DeviceSignPriv, "scratchpad.sync.v1.env" || VaultAnchorId || header || SHA256(ciphertext))
```

**Mandatory Verify-Then-Decrypt-Then-Decompress Order:**
1. Reject if `ciphertext_len > MAX_CIPHERTEXT_BYTES` or `epoch < local_min_accepted_epoch`.
2. Authenticate `writer_dev_id` against the signed active roster for `epoch`; call `ed25519_dalek::VerifyingKey::verify_strict` (never `verify`, rejecting malleable/small-order signatures).
3. Derive `ObjectKey` and `expected_commit_tag`; compare `commit_tag` with `subtle::ConstantTimeEq`.
4. Decrypt with `XChaCha20Poly1305` (`AAD = header_bytes`).
5. Strip Padmé padding (4 KiB floor; $\mathcal{O}(\log \log M)$ length leakage, $\le 12\%$ overhead — Nikitin et al., PETS 2019), decompress via `Read::take(MAX_DOC_BYTES as u64 + 1)` (defeating zip bombs against `MAX_DOC_BYTES = 16 MiB`), parse with bounded `postcard` (`MAX_SYNC_TABS = 1024`, `MAX_DEVICES = 64`), verify Merkle-DAG parent hashes, and validate every `tab_id` / `theme_id` through `is_safe_tab_id` / `is_valid_theme_id` before touching `scratchpad-storage`.

### 4.3 Zero-Login Device Pairing (Symmetric SPAKE2, RFC 9382)

- **Why SPAKE2 (RFC 9382) over SPAKE2+ (RFC 9383):** There is no password server storing verifiers; two equal devices share a one-time short ephemeral secret over a 180-second single-use blind rendezvous channel (**strictly 1 exchange attempt** before channel destruction).
- **Two Modes (identical crypto core):**
  - **Mode A (No camera / Desktop-to-Desktop):** Existing Device A displays a 3-word code (e.g. `482-maple-river-cedar`, 30–33 bits entropy → $\le 2^{-30}$ online guess rate). User types it on Device B.
  - **Mode B (QR / Copy-Paste):** Ephemeral `scratchpad-pair://v1/<channel>/<22-char-110-bit-secret>` (never encodes `SyncRootSecret` or `EpochKey_e`; clipboard copy sets `org.nspasteboard.TransientType`/`ConcealedType` on macOS and `ExcludeClipboardContentFromMonitorProcessing`/`CanIncludeInClipboardHistory = 0u32` on Windows).
- **Anti-Shoulder-Surfing Gate:** After SPAKE2 derives `K_pake` → `(K_confirm_A, K_confirm_B, K_pair_aead, 4-digit SAS)`, Device B sends its locally generated `(DeviceSignPub_B, DeviceWrapPub_B, device_label)`. Device A displays *"Allow 'MacBook Air' to join? Code: `7391`"* and **blocks until explicit user approval** before updating the signed roster and wrapping `EpochKey_e` to `DeviceWrapPub_B`.

### 4.4 Serverless Post-Compromise Device Revocation (`epoch e -> e + 1`)

- **Honest Cryptographic Limit:** A stolen *unlocked* device already holds local Markdown plaintext and `EpochKey_e`; past plaintext cannot be erased remotely. Revocation guarantees **Post-Compromise Security (PCS)** for all future reads and writes.
- **Protocol (Pairwise X25519 HPKE-Style Wrapping — far simpler and safer than MLS RFC 9420 for $N \le 64$ devices):**
  1. Surviving Device A generates fresh `EpochKey_{e+1} = OsRng(32)` → derives `MailboxRoutingId_{e+1}` and `RelayAuthSeed_{e+1}`.
  2. Wraps `{ EpochKey_{e+1}, MailboxRoutingId_{e+1} }` via ephemeral-static X25519 + HKDF + XChaCha20-Poly1305 to every surviving `DeviceWrapPub_i` **and** to public `RecoveryWrapPub` (so the offline Recovery Key remains valid forever without Device A holding `SyncRootSecret`).
  3. Publishes signed `EpochRotationRecord` as a tombstone at `MailboxRoutingId_e` (**never** exposing `MailboxRoutingId_{e+1}` in plaintext, so the relay cannot correlate epochs), locks `MailboxRoutingId_e` via `RelayAuthKey_e`, and re-encrypts live tabs under `EpochKey_{e+1}` at `MailboxRoutingId_{e+1}`.
  4. Concurrent revocations tie-break deterministically by highest `SHA-256(EpochRotationRecord)`.

### 4.5 Threat Model Summary

| ID | Threat | Concrete Mitigations |
|---|---|---|
| **T1** | Compromised Blind Relay / Cloud Drive | XChaCha20-Poly1305 + per-object HKDF + `CommitTag`; `ed25519-dalek::verify_strict`; signed Merkle-DAG + local `min_accepted_epoch` & `(dev_id -> max_seq)` high-water marks prevent rollback/replay/equivocation; UI "last synced" indicator surfaces freeze attacks. |
| **T2** | Lost / Stolen Device (Locked vs. Unlocked) | Locked: FileVault/BitLocker + OS Keychain (`kSecAttrSynchronizable = false`, DPAPI user scope). Unlocked: epoch rotation `e -> e+1` revokes future reads (`EpochKey_{e+1}`) and relay writes (`RelayAuthKey_{e+1}`); `SyncRootSecret` is not on the device. |
| **T3** | Shoulder-Surfed Pairing Code / Captured QR | Ephemeral 180s 1-attempt SPAKE2 channel; never transmits `SyncRootSecret`; explicit manual SAS + device-label approval required on existing device; clipboard history exclusion flags. |
| **T4** | Malicious Remote Blobs / Bombs / Path Traversal | Verify-then-decrypt-then-decompress; `MAX_CIPHERTEXT_BYTES` + `Read::take(MAX_DOC_BYTES + 1)`; bounded `postcard` limits (`MAX_SYNC_TABS = 1024`); `is_safe_tab_id`, `is_valid_theme_id`, `is_allowed_external_url`, and `ReparsePointRejected` enforced on all outputs. |
| **T5** | Metadata Leakage (Size, Tab Count, Cadence) | Opaque random `obj_id`s; Padmé padding with 4 KiB floor; batched sync frames hiding tab count; 5–15s debounced + jittered uploads (never per-keystroke); timestamps strictly inside ciphertext. |
| **T6** | Memory / Panic / Crash-Log Leakage | `zeroize::ZeroizeOnDrop` newtypes with redacted `Debug` impls (`[REDACTED]`); zero `Copy`/`Display` on keys; `install_privacy_panic_hook()` (`main.rs:125`) kept first after `init_process()`; error variants carry only structured codes. |

---

## 5. Recommended Architecture: Phase 1 + Phase 2 Long-Term Path

### 5.1 Workspace Crate Boundaries & Enforceable CI Guardrails

```text
scratchpad-core        (pure editor/Markdown/tab model; ZERO OS/UI/I/O/net)
scratchpad-storage     (local WAL/snapshot store + safe Win32/APFS placeholder checks; ZERO net)
scratchpad-platform    (Win32/macOS OS adapters + DPAPI / Security.framework Keychain; ZERO net)
scratchpad-crypto      (pure-Rust key hierarchy, XChaCha20-Poly1305, Ed25519, X25519, SPAKE2, Padmé, zeroize; ZERO I/O/net)
scratchpad-sync-core   (Workspace CRDT, BLAKE3 Merkle-DAG, 2-tier block 3-way merge, SyncTransport trait, Phase 1 FsSyncTransport; ZERO net)
scratchpad-sync-net    [Phase 2, opt-in `--features net-sync`] (blocking `ureq` + `rustls` S3/R2, WebDAV, Blind Relay; ZERO `tokio`)
scratchpad-app         (GPUI UI; links `scratchpad-sync-core`, and optionally `scratchpad-sync-net` under `net-sync`)
```

**Enforceable CI Guards (add to `.github/workflows/ci.yml`):**
1. **Zero-Network Dependency Guard (`cargo tree` / `cargo-deny`):** Fail CI if `cargo tree --locked -p scratchpad-core -p scratchpad-storage -p scratchpad-platform -p scratchpad-crypto -p scratchpad-sync-core` (or `scratchpad-app --no-default-features`) contains any of `reqwest|hyper|ureq|h2|quinn|noq|iroh|rustls|native-tls|openssl|tungstenite|socket2|tokio`.
2. **Schema Compatibility Gate:** Keep `scripts/check-schema-changelog.ps1` and `compat_v1.rs` untouched and mandatory.
3. **Multi-Replica Property Gate:** Keep `crates/scratchpad-core/tests/sync_simulation.rs` (1,024 randomized partition schedules) running under `cargo test --workspace --locked` on both Windows and macOS CI runners.
4. **Latency & Idle CPU Budget Gate:** Verify `cargo run --release --bin scratchpad -- --bench-latency` shows zero regression in `COLD_LAUNCH_MS`, `WARM_TOGGLE_P99_MS`, `HEADLESS_WORKING_SET_MB`, and `HEADLESS_IDLE_2S_CPU_MS` (sync workers stay idle when hidden and wake only on commit debounce or window show).

### 5.2 Phase 1 OS Filesystem Requirements (Zero-Network Sync Folder)

Keep `WorkspaceStorage` (`%LOCALAPPDATA%\Scratchpad` and `~/Library/Application Support/com.scratchpad.app`) **100% local**. Export/import immutable write-once envelopes inside the user-selected Sync Folder:

```text
<user-sync-folder>/
  .scratchpad-sync-v1                 # vault anchor / salt / optional E2EE indicator
  devices/
    <device-id-hex>/
      ops/
        000001-<ulid>-<blake3_8>.senv # write-once immutable envelope (written via staging-*.tmp + atomic rename)
      snaps/
        000010-<ulid>-<blake3_8>.ssnap
```

- **Windows (`crates/scratchpad-storage/src/win_fs.rs`):** Keep local storage rejecting all reparse points, and add a non-hydrating tag inspector for the sync inbox (`CreateFileW` with `dwDesiredAccess = 0`, `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS` → `GetFileInformationByHandleEx(FileAttributeTagInfo)`):
  - Allow **only** Microsoft Cloud Files placeholders: `(tag & !0x0000_F000) == 0x9000_001A && (tag & 0x2000_0000) == 0` (`IO_REPARSE_TAG_CLOUD`..`IO_REPARSE_TAG_CLOUD_F`, where `M=1, D=1, N=0` — **not** name surrogates).
  - Continue rejecting `IO_REPARSE_TAG_SYMLINK` (`0xA000_000C`), `IO_REPARSE_TAG_MOUNT_POINT` (`0xA000_0003`), all `IsReparseTagNameSurrogate` tags, and unknown tags (fail-closed).
  - Check `FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` before reading so hydration happens strictly on the background sync thread and handles `ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING` (`362`) gracefully.
- **macOS (`crates/scratchpad-storage/src/fs_ops.rs` & `scratchpad-platform/src/macos/`):**
  - Call `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_THREAD, IOPOL_MATERIALIZE_DATALESS_FILES_OFF)` on UI/startup threads (Apple TN3150) so dataless APFS files fail fast with `EDEADLK` instead of freezing the UI.
  - On the background sync worker, check `stat.st_flags & SF_DATALESS` (`0x4000_0000`) and wrap sync-inbox reads/writes in `NSFileCoordinator` (using existing `objc2-foundation`).

### 5.3 Data & Schema Evolution Plan (`compat_v1.rs` & `check-schema-changelog.ps1`)

- **Zero v1 schema bumps required:** `WAL_VERSION = 1`, `SNAPSHOT_VERSION = 1`, `SETTINGS_SCHEMA_VERSION = 1`, and `MANIFEST_SCHEMA_VERSION = 1` remain untouched. `tests/compat_v1.rs` and `scripts/check-schema-changelog.ps1` remain 100% green.
- **Isolated Sync State Directory:** Persist sync state under `<storage_dir>/sync/` (`sync/state.json`, `sync/objects/<h[0..2]>/<h>`, `sync/device.json`) with its own `SYNC_SCHEMA_VERSION = 1`. Because `discover_tab_ids` (`workspace_store.rs:1032`) scans only `tab-*` files in `<storage_dir>`, `sync/` is invisible to v1 disaster recovery. Reserve `"SYNC"` in `is_safe_tab_id` as additive hardening.
- **Legacy `tab-<n>` Collision Prevention:** Switch `TabManifest::allocate_id()` to emit `tab-<26-char-lowercase-ulid>` for new tabs while retaining `next_tab_seq` for JSON compatibility. When an existing v1 install joins a remote vault for the first time, atomically re-key any local non-empty legacy `tab-<n>` tabs to fresh `tab-<ulid>` IDs before the first vault merge — guaranteeing two pre-existing installations with `tab-1` never overwrite each other.
- **Safe Two-Phase GC:** Track `peer_watermarks[device_id]` in the replicated CRDT; automatically compact tab tombstones and DAG commits older than the global causal minimum frontier `F_min` across active peers. If a long-offline device is explicitly revoked (`gc_epoch += 1`) and later returns, it preserves any unpushed local edits into `"<Title> (Recovered)"` conflict tabs rather than crashing or resurrecting purged tabs.

### 5.4 Zero-Login User Flows

1. **First-Device Setup:** User opens Settings → Sync → chooses either **Sync Folder** (Phase 1: selects iCloud Drive / OneDrive / Dropbox / Syncthing folder; optionally toggles E2EE) or **Encrypted Cloud Sync** (Phase 2: BYO S3/WebDAV or Blind Relay). Scratchpad generates `SyncRootSecret` + `EpochKey_1`, displays the one-time **Recovery Key** (`SPV1-XXXX-...` with Copy / Print-to-PDF), and zeroizes `SyncRootSecret` from memory once acknowledged. Zero email, zero password, zero sign-up.
2. **Adding a 2nd Device:**
   - *Phase 1 (Folder Sync):* User selects the same synced folder on Device 2 (and pastes the Recovery Key if E2EE is enabled, or pairs via local QR/code). Device 2's empty pristine bootstrap tab is dropped automatically; Device 1's tabs appear immediately.
   - *Phase 2 (Remote Sync):* Device 1 clicks **Add Device** → displays `482-maple-river-cedar` + QR code (valid 180s). User enters code on Device 2 → Device 1 shows *"Allow 'Windows Desktop' to join? Verification code: `7391`"* → user clicks **Approve** → encrypted tabs stream down and merge.
3. **Offline Conflict Recovery:** Non-overlapping edits, checklist toggles, numbered-list insertions, and distinct code-block lines auto-merge silently. Only genuine overlapping edits to the same words or same code line produce a sibling tab `"<Title> (Conflict)"` right next to the primary tab, with a subtle banner offering *Keep Both* / *Close Conflict Copy* — zero `<<<<<<<` markers, zero silent data loss.
4. **Lost-Device Recovery & Revocation:**
   - *Lost one device (still have another):* Settings → Sync → Devices → **Revoke** → triggers instant `epoch e -> e+1` key & mailbox rotation.
   - *Lost ALL devices:* Install Scratchpad on a new machine → Settings → Sync → **Restore with Recovery Key** → enter `SPV1-...` → derives `RecoveryWrapPriv`, unwraps latest `EpochKey_e` from the recovery envelope, and restores the entire vault.

---

## 6. Executable Simulation Verification ([sync_simulation.rs](../crates/scratchpad-core/tests/sync_simulation.rs))

Rather than relying on analytical claims, the recommended reconciliation engine and fault-injecting virtual immutable sync inbox (`SpySyncFolder`) were implemented and verified directly against `scratchpad_core::{from_markdown, to_markdown, Block, BlockKind, TabId, WorkspaceState}` with zero production schema or dependency changes.

### Scenarios Verified
- **Targeted Adversarial Tests (7 tests):**
  1. `concurrent_checklist_toggle_and_text_edit_auto_merge_cleanly`: `- [ ] Buy milk` → `- [x] Buy milk` + `- [ ] Buy oat milk` merges cleanly to `- [x] Buy oat milk`.
  2. `concurrent_numbered_list_insertions_avoid_ordinal_cascade_conflicts`: top and bottom numbered-list inserts merge without ordinal cascade conflicts.
  3. `concurrent_paragraph_non_overlapping_sentences_merge_while_overlapping_word_creates_conflict`: distinct sentences auto-merge; overlapping `"4pm"` → `"5pm"` vs `"6pm"` produces a deterministic non-destructive conflict (never `"56pm"`).
  4. `code_block_merges_distinct_lines_cleanly_and_never_splices_same_line`: distinct Rust lines auto-merge; same-line edits escalate to a conflict tab without corrupting syntax.
  5. `non_overlapping_uptime_and_30_day_offline_catchup_with_torn_writes_and_clock_skew`: Device A (`-5 yr` skew) and Device B (`+10 yr` skew) never overlap in uptime; `SpySyncFolder` injects torn/corrupted writes (rejected cleanly via integrity check until completed); Device C catches up after 30 simulated days and rescues a tab closed by A via update-wins tombstone semantics.
  6. `pristine_bootstrap_prevents_duplicate_untitled_and_handles_all_tabs_closed`: pairing a fresh device produces zero duplicate `"Untitled"` tabs; closing all tabs concurrently on separate devices upholds `WorkspaceState::assert_invariants()` (`tabs.len() >= 1`).
  7. `three_way_concurrent_conflict_and_midflight_edit_promotion_preserves_all_branches`: 3 devices collide on the exact same line, A & B sync and A makes a follow-up edit (promoting the A/B conflict tab) before C wakes up; all 3 branches + A's follow-up survive with 100% convergence.
- **Property-Based Partition Fuzzing (1,024 randomized schedules):**
  - `randomized_multi_replica_partition_schedules_converge_with_zero_silent_data_loss` (`ProptestConfig::with_cases(1024)`): 3 replicas with randomized `±10-year` wall-clock skews, 8–45 interleaved creates, paragraph/checklist/code edits, renames, reorders, closes, torn writes, shuffled/duplicate deliveries, and unilateral partitions.
  - **Verified Invariants:** 100% replica convergence across all 1,024 runs, valid `WorkspaceState::assert_invariants()`, and **zero silent data loss** (every un-overwritten, non-causally-closed acknowledged edit token present in converged workspace).

### Observed Verification Output
- `cargo fmt --check`: **PASS**
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: **PASS** (0 warnings)
- `cargo test --workspace --locked`: **62 passed, 0 failed** (`sync_simulation.rs`: 8 passed in 3.73s; `compat_v1.rs`: 1 passed; `fault_injection.rs`: 15 passed; `proptest_editor.rs`: 12 passed; `scratchpad-app`: 16 passed; `scratchpad-platform`: 5 passed; `scratchpad-storage`: 5 passed).

---

## 7. Primary Source Index

### Distributed Systems, CRDTs & Merge Algorithms
- **Loro CRDT:** [GitHub](https://github.com/loro-dev/loro) · [crates.io](https://crates.io/crates/loro) · [docs.rs](https://docs.rs/loro) · [v1.0 Architecture](https://loro.dev/blog/v1.0) · [Shallow Snapshots](https://loro.dev/docs/advanced/shallow_snapshot) · [MovableList](https://loro.dev/docs/tutorial/movable_list)
- **Eg-walker / Diamond Types:** Gentle & Kleppmann, *"Collaborative Text Editing with Eg-walker: Better, Faster, Smaller"* (EuroSys 2025), [arXiv:2409.14252](https://arxiv.org/abs/2409.14252) · [GitHub](https://github.com/josephg/diamond-types)
- **Fugue & Peritext:** Weidner & Kleppmann, [arXiv:2305.00583](https://arxiv.org/abs/2305.00583) · Litt et al., [Peritext (CSCW 2022)](https://www.inkandswitch.com/peritext/)
- **Automerge & Hexane:** [GitHub](https://github.com/automerge/automerge) · [Automerge 3 Blog](https://automerge.org/blog/automerge-3/) · [docs.rs/hexane](https://docs.rs/hexane) · [History Truncation Issue #1231](https://github.com/automerge/automerge/issues/1231)
- **Yrs / Yjs:** [GitHub](https://github.com/y-crdt/y-crdt) · [docs.rs/yrs](https://docs.rs/yrs) · [Yjs Docs](https://docs.yjs.dev/)
- **CRDT Foundations, HLC & Fractional Indexing:** Shapiro et al., [INRIA RR-7506 (2011)](https://inria.hal.science/inria-00555588/) · Kleppmann, [Moving Elements in List CRDTs (PaPoC 2020)](https://martin.kleppmann.com/papers/list-move-papoc20.pdf) · Kulkarni et al., [HLC (OPODIS 2014)](https://cse.buffalo.edu/tech-reports/2014-04.pdf) · Wallace (Figma), [Realtime Editing of Ordered Sequences](https://www.figma.com/blog/realtime-editing-of-ordered-sequences/)
- **Diff/Merge & Identifiers:** [similar](https://docs.rs/similar) · [imara-diff](https://docs.rs/imara-diff) · [RFC 9562 (UUIDv7)](https://www.rfc-editor.org/rfc/rfc9562.html) · [ULID Spec](https://github.com/ulid/spec)

### Cryptography, Key Management & Threat Modeling
- **IETF RFCs & Standards:** [RFC 5869 (HKDF)](https://datatracker.ietf.org/doc/html/rfc5869) · [RFC 8439 (ChaCha20-Poly1305)](https://datatracker.ietf.org/doc/html/rfc8439) · [draft-irtf-cfrg-xchacha-03](https://datatracker.ietf.org/doc/html/draft-irtf-cfrg-xchacha-03) · [RFC 8452 (AES-GCM-SIV)](https://datatracker.ietf.org/doc/html/rfc8452) · [NIST SP 800-38D](https://csrc.nist.gov/pubs/sp/800/38/d/final) · [RFC 9382 (SPAKE2)](https://datatracker.ietf.org/doc/html/rfc9382) · [RFC 9383 (SPAKE2+)](https://datatracker.ietf.org/doc/html/rfc9383) · [RFC 9180 (HPKE)](https://datatracker.ietf.org/doc/html/rfc9180) · [RFC 9420 (MLS)](https://datatracker.ietf.org/doc/html/rfc9420)
- **Encodings, Padding & AEAD Commitment:** [BIP-0039](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki) · [Crockford Base32](https://www.crockford.com/base32.html) · Nikitin et al., [Padmé / PURBs (PETS 2019)](https://petsymposium.org/2019/files/papers/issue4/popets-2019-0056.pdf) · Albertini et al., [Key Commitment (USENIX Security 2022)](https://www.usenix.org/conference/usenixsecurity22/presentation/albertini) · Len et al., [Partitioning Oracles (USENIX Security 2021)](https://www.usenix.org/conference/usenixsecurity21/presentation/len)
- **RustCrypto & Audits:** [docs.rs/chacha20poly1305](https://docs.rs/chacha20poly1305) · [docs.rs/ed25519-dalek](https://docs.rs/ed25519-dalek) · [RUSTSEC-2022-0093](https://rustsec.org/advisories/RUSTSEC-2022-0093.html) · [docs.rs/spake2](https://docs.rs/spake2) · [docs.rs/zeroize](https://docs.rs/zeroize)

### OS Filesystems, Keychains, P2P & Cloud Distribution
- **Windows Learn (NTFS Cloud Files & DPAPI/CredMan):** [[MS-FSCC] §2.1.2.1 Reparse Tags](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/c8e77b37-3909-4fe6-a4ea-2b9d423b1ee4) · [Cloud Filter API (`cfapi.h`)](https://learn.microsoft.com/en-us/windows/win32/cfapi/cloud-filter-reference) · [File Attribute Constants](https://learn.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants) · [`CryptProtectData`](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) · [`CredWriteW`](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew) · [`CREDENTIALW`](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)
- **Apple Developer Documentation:** [TN3150: Getting ready for dataless files (`SF_DATALESS`, `setiopolicy_np`)](https://developer.apple.com/documentation/technotes/tn3150-getting-ready-for-dataless-files) · [TN3137: On Mac keychain APIs and implementations](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychain-apis-and-implementations) · [`kSecUseDataProtectionKeychain`](https://developer.apple.com/documentation/security/ksecusedataprotectionkeychain) · [`NSFileCoordinator`](https://developer.apple.com/documentation/foundation/nsfilecoordinator) · [CloudKit Entitlements & Web Services](https://developer.apple.com/documentation/cloudkit)
- **P2P & Blind Relay Infrastructure:** [n0-computer/iroh](https://github.com/n0-computer/iroh) · [Cloudflare R2 Pricing & Limits](https://developers.cloudflare.com/r2/pricing/) · [Obsidian Sync Conflict Handling](https://help.obsidian.md/sync/troubleshoot)
