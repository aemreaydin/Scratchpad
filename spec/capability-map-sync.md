# Capability Map: Multi-Device Sync

**Intent:** [docs/intent/multi-device-sync.md](../docs/intent/multi-device-sync.md)

| Module id | Phase | Responsibility | Depends on |
|---|---|---|---|
| `vault-storage` | Phase 1 | Split **portable vault** (plain `.md` notes with no JSON front-matter envelope + `.scratchpad/tabs.json`, `.scratchpad/settings.json`, `.scratchpad/themes/`) from **machine-local state** (vault pointer, local lock, local crash-recovery WAL, sync hashes/cursors, window geometry, update state); one-time atomic migration from v1 `tab-*.md`/WAL storage | — |
| `sync-engine` | Phase 1 | Unified `SyncProvider` seam and content-hash revision ledger shared by both tracks; debounced vault file watcher + focus/open reconciliation for Dropbox/Git/OneDrive/iCloud/Syncthing; live reload into open tabs; safe conflict-copy creation (`<stem>.conflict-<device>-<ts>.md`) without blocking open/type/close | `vault-storage` |
| `sync-ui` | Phase 1 | Settings workspace/folder picker & move/migrate flow, non-intrusive sync/conflict status indicator, conflict-copy banner/jump action, and an extension slot for Phase 2 account sign-in | `sync-engine` |
| `hosted-sync` | Phase 2 | Paid hosted sync backend contract + opt-in desktop `SyncProvider` client (accounts, normal login/password reset, subscription entitlement, cursor-based delta sync over the exact same portable vault file set, OS keychain token storage, background flush on popup close) | `sync-engine` |

**Build order:** `vault-storage` → `sync-engine` → `sync-ui` (Phase 1 ships) → `hosted-sync` (Phase 2)

## Spec Index
- [SPEC-vault-storage.md](./SPEC-vault-storage.md) — **Approved**
- [SPEC-sync-engine.md](./SPEC-sync-engine.md) — **Approved**
- [SPEC-sync-ui.md](./SPEC-sync-ui.md) — **Approved**
- [SPEC-hosted-sync.md](./SPEC-hosted-sync.md) — **Approved**
