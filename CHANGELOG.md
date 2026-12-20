# Changelog

All notable changes to Scratchpad are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-20

### Added
- Native macOS support (`crates/scratchpad-platform/src/macos/`) with menu bar `NSStatusItem` template icon, Carbon global shortcut (`⌃⌥Space`, zero Input Monitoring permission), Unix socket single-instance IPC, native `SMAppService` Login Items with LaunchAgent fallback, Accessibility permission prompt & live Permissions UI, `.icns` icon, `Info.plist`, and signed `.app` bundling script (`scripts/bundle-macos.sh`).
- Crash-safe macOS storage in `~/Library/Application Support/Scratchpad` with `0o700`/`0o600` permissions, `F_FULLFSYNC`, parent-directory `fsync`, and `flock` single-writer exclusivity.
- macOS CI job (`check-macos`) in `.github/workflows/ci.yml` and scoped `CLAUDE.md` + `docs/engineering-harnesses.md` agent docs.

### Fixed
- Enabled `gpui_platform` `font-kit` feature so macOS renders system fonts cleanly instead of falling back to `NoopTextSystem`.
- Kept Scratchpad visible on initial launch, matched native `NSWindow` rounded corner radius (`_cornerRadius`), and switched macOS popup to `WindowKind::Normal` with click activation and a clickable `Pinned ×` badge so pinned unfocused windows reliably regain focus.
- Derived tab titles strictly from Markdown headings (otherwise `Untitled`), added placeholders for empty headings, reset full-document deletes to `Paragraph`, and allowed `# ` / `## ` / `### ` re-triggers on headings.

## [0.1.0] - 2026-12-19

### Added
- Initial Windows-first GPUI WYSIWYG Markdown scratchpad with dynamic tabs, soft wrapping, draggable heading tabs, corner placement, and unrestricted popup resizing.
- Crash-safe local persistence in `%LOCALAPPDATA%\Scratchpad` using `SPWL` WAL v1, snapshot v1, settings schema v1, and manifest schema v1.
- System tray presence, custom icon, global hotkey (`Ctrl+Alt+Space`), launch-at-login (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Scratchpad`), and Settings UI.
- Automated Windows release pipeline with single-source versioning, PE `VERSIONINFO`, Inno Setup per-user installer, portable zip, PDB archival, `SHA256SUMS.txt`, provenance attestation, and storage compatibility guards.
