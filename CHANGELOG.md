# Changelog

All notable changes to Scratchpad are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-19

### Added
- Initial Windows-first GPUI WYSIWYG Markdown scratchpad with dynamic tabs, soft wrapping, draggable heading tabs, corner placement, and unrestricted popup resizing.
- Crash-safe local persistence in `%LOCALAPPDATA%\Scratchpad` using `SPWL` WAL v1, snapshot v1, settings schema v1, and manifest schema v1.
- System tray presence, custom icon, global hotkey (`Ctrl+Alt+Space`), launch-at-login (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Scratchpad`), and Settings UI.
- Automated Windows release pipeline with single-source versioning, PE `VERSIONINFO`, Inno Setup per-user installer, portable zip, PDB archival, `SHA256SUMS.txt`, provenance attestation, and storage compatibility guards.
