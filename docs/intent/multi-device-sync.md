# Intent: Multi-Device Sync

- **Outcome:** Add multi-device sync on one unified plain-`.md` storage architecture with full data parity across two tracks — Phase 1: user-chosen Markdown folder (Dropbox, Git, etc.); Phase 2: paid hosted sync subscription on the same seam.
- **User:** Anyone using Scratchpad across multiple desktop machines (Windows + macOS), starting with the author's own two-machine workflow as the app transitions to a public product.
- **Why now:** The author regularly works across 2+ machines and is moving Scratchpad from a personal tool to a marketable product, with paid sync as the revenue model.
- **Success:** Instant local open/type/close speed stays intact; `.md` notes and portable metadata/settings sync silently within seconds; offline edits on two machines create a safe conflict copy (never silent overwrite); Phase 2 drops in without rewriting storage.
- **Constraint:** Cross-platform PC only (Windows + macOS); architecture designed cleanly up front for both tracks, shipping Phase 1 before the backend; standard encryption (TLS + at-rest) with normal login/password reset for Paid Sync; zero account/network requirement for local/BYO users.
- **Out of scope:** Mobile support, real-time live co-editing/CRDTs, zero-knowledge E2EE / recovery keys, syncing machine-local UI state (e.g., window bounds), and building/shipping the paid backend before Phase 1 lands.
