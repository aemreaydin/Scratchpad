# Scratchpad — Architecture, Benchmarks & Competitive Feature Backlog

## 1. Empirical UI Stack Benchmarks (Windows, Release Builds)

Measured on this Windows machine using `QueryPerformanceCounter`, `GetProcessMemoryInfo`, and `GetProcessTimes`:

| Stack | Cold Launch -> 1st Frame | Warm Show p50 | Warm Show p99 | Hidden Working Set | Hidden 2s Idle CPU | Notes |
|---|---:|---:|---:|---:|---:|---|
| **GPUI 0.3.0 (D3D11 + DirectWrite, 2-Tier Idle — v1 baseline)** | **147.48 ms** | **0.03 ms** | **0.04 ms** | **0.94 MB** warm / **0.72 MB** headless (after `EmptyWorkingSet`) | **0.00 ms** (headless) | Native DirectWrite, IME (`EntityInputHandler`), AccessKit UIA, `WM_DPICHANGED`, `WM_ENDSESSION`, cross-platform `gpui_platform`. |
| **GPUI 0.3.0 (Resident Tray + Settings + Custom Icon)** | **168.55 ms** *(parallel storage init; see note)* | **0.12 ms** | **0.66 ms** | **0.91 MB** warm / **5.82 MB** headless (after `EmptyWorkingSet`) | **0.00 ms** (headless) | Adds embedded multi-size `.ico`, `Shell_NotifyIconW` v4 tray icon, `Ctrl+,` two-pane Settings window, WCAG-verified themes, AccessKit semantics. |
| Native Win32 + Direct2D/DirectWrite (`windows 0.62`) | 160.19 ms | 1.56 ms | 2.27 ms | 46.48 MB (untrimmed) | 0.00 ms | Lowest baseline complexity, Windows-only; requires building custom text layout/IME/a11y/layout engine from scratch. |
| egui / `eframe 0.38.1` (`wgpu`) | 1,027.16 ms | 4.28 ms | 19.50 ms | 257.03 MB (447.63 MB private) | N/A | Fails cold launch (<150 ms), warm p99 (<16 ms), and memory (<25 MB) budgets. |

**Decision:** **GPUI 0.3.0** (`gpui` + `gpui_platform`) with a **2-tier idle strategy** (Tier 1: `SW_HIDE` + `EmptyWorkingSet` for instant <16 ms warm toggle; Tier 2: `WindowingRequest::Headless` after idle timeout—5 min AC / 45 s battery—which stops GPUI's `VSyncProvider` thread for 0 wakeups/sec and 0 D3D11 VRAM).

**Cold-launch note (post-upgrade):** Overlapping `WorkspaceStorage::open` (~9.5 ms) with `gpui_platform::application()` cut cold launch from `174–187 ms` to `168.55 ms` (range `168.55–173.63 ms` across 3 runs). The remaining ~21 ms delta above the `150 ms` target sits inside `PHASE_INIT_TO_OPEN_MS` (`141.55 ms`: GPUI D3D11 + DirectWrite + Resource ID `1` icon load) and `PHASE_OPEN_TO_RENDER_MS` (`26.99 ms`: swapchain + first paint with AccessKit nodes).

---

## 1.1 Background Presence Decision (Taskbar vs. Notification-Area Tray Icon)

Verified directly in `gpui_platform_windows-0.3.0` (`src/window.rs` and `src/platform.rs`):
- `WindowKind::PopUp` sets `WS_EX_TOOLWINDOW | WS_EX_TOPMOST` and `WINDOW_STYLE(0x0)` (excluded from the Windows taskbar by design).
- `SW_HIDE` (Tier-1 idle) removes a taskbar button regardless of `WS_EX_APPWINDOW`.
- `WindowingRequest::Headless` (Tier-2 idle) calls `detach_gpu()`, stops `VSyncProvider`, and closes all windows.
- `HWND_MESSAGE` windows do **not** receive broadcast messages such as `TaskbarCreated` or `WM_ENDSESSION`.
- `gpui_platform_windows::load_icon()` loads Win32 Resource ID `1` via `LoadImageW`, and `handle_end_session()` calls `std::process::exit(0)` synchronously after `on_app_quit` finishes.

**Chosen design:**
- Keep the main editor as `WindowKind::PopUp` (no taskbar clutter) and open `Ctrl+,` Settings as a singleton `WindowKind::Normal` window sharing embedded Resource ID `1` (`crates/scratchpad-app/assets/scratchpad.ico`).
- Host a `Shell_NotifyIconW` (`NOTIFYICON_VERSION_4`) tray icon on the existing Win32 OS message thread using a hidden top-level `WS_EX_TOOLWINDOW` window (not `HWND_MESSAGE`) so `TaskbarCreated` (Explorer restart) and `WM_ENDSESSION` broadcasts are delivered.
- Track `HICON` ownership strictly, reload on `WM_DPICHANGED` using `LOWORD(wparam)`, call `SendMessageTimeoutW` (`NIM_DELETE` + `DestroyIcon`) inside `on_app_quit` before `std::process::exit(0)`, and drive the Tier-2 idle monitor purely from an async wakeup channel (0 timer wakeups while visible or headless).

---

## 1.2 Design Artifacts & UI Research

- UI research (Mobbin screens & flows): [`design/exports/ui-research.md`](../design/exports/ui-research.md)
- FigCraft source: [`design/scratchpad.figcraft`](../design/scratchpad.figcraft)
- Logo & multi-size icon: [`design/exports/logo.svg`](../design/exports/logo.svg), [`design/exports/scratchpad.ico`](../design/exports/scratchpad.ico), [`design/exports/taskbar-dpi-strip.png`](../design/exports/taskbar-dpi-strip.png)
- Artboards: [`design/exports/01-Logo.png`](../design/exports/01-Logo.png), [`design/exports/02-Main-Scratchpad.png`](../design/exports/02-Main-Scratchpad.png), [`design/exports/03-Settings-Window.png`](../design/exports/03-Settings-Window.png)

---

## 2. Crate Boundaries (Cross-Platform Ready)

- `crates/scratchpad-core`: 100% OS-agnostic flat-block WYSIWYG document engine (`Paragraph`, `Heading(1..3)`, `BulletList`, `NumberedList`, `Checklist`, `Blockquote`, `HorizontalRule`), inline marks (`Bold`, `Italic`, `Strikethrough`, `Code`, `Link`), live Markdown triggers with 2-step atomic undo revert, Unicode grapheme-cluster navigation, UTF-16 IME mapping, incremental `(words, chars)` counters, deterministic CommonMark/GFM round-trip, 5 Tot-inspired bounded slots.
- `crates/scratchpad-storage`: `StorageBackend` + `FsOps` trait seams; framed append-only WAL with dual CRC32C (`header_crc32c` + `record_crc32c`); NTFS `FileRenameInfoEx` (`FILE_RENAME_FLAG_POSIX_SEMANTICS | FILE_RENAME_FLAG_REPLACE_IF_EXISTS`) executed *while the staging handle stays open* + post-rename `FlushFileBuffers` (defeating Defender on-close scan races), automatic `MoveFileExW(MOVEFILE_WRITE_THROUGH)` fallback for FAT32/exFAT; rotating `.bak.1..3` backups via `CreateHardLinkW`; `FILE_ATTRIBUTE_NOT_CONTENT_INDEXED`; extended-length `\\?\` paths; `instance.lock` single-writer guard; `flush_urgent(300 ms)` for `WM_ENDSESSION`.
- `crates/scratchpad-platform`: `WindowController` trait seam + Windows implementation (`windows 0.62`): Per-Monitor V2 DPI init, `Local\` single-instance mutex with summon handoff, dedicated Win32 `HWND_MESSAGE` `RegisterHotKey` thread (`MOD_NOREPEAT`, conflict detection, reserved-chord blocking), legal `WM_HOTKEY` focus summon (bypassing GPUI's `SendInput(VK_MENU)` hack), UIPI-safe focus restore via `SW_HIDE`, cursor-monitor mixed-DPI double `SetWindowPos`, virtual-desktop cloak/rebind handling (`DWMWA_CLOAKED` + `IVirtualDesktopManager`), privacy-aware clipboard writer, allowlisted `ShellExecuteW` URL opener.
- `crates/scratchpad-app`: GPUI 0.3.0 minimal distraction-free UI (zero persistent toolbars, 22 px bottom micro-footer with 5 slot dots + word/char counter, transient Find/Link pills, full keyboard-only bindings, Windows High Contrast theme, `--bench-latency` self-verification mode).

---

## 3. Competitive Scratchpad Feature Backlog Matrix

Audited tools: **Tot**, **Antinote**, **Drafts**, **Raycast Notes**, **Windows Sticky Notes**, **FromScratch**, **Obsidian Quick Capture**.

| # | Feature | Source App(s) | Latency Impact | Memory Impact | Chrome Cost | Verdict & Rationale |
|---|---|---|---|---|---|---|
| 1 | Global hotkey summon/dismiss & prior-HWND focus restore | Antinote, Raycast Notes, Drafts, Sticky Notes | <1 ms | ~0.1 MB | None | **v1 Core (Implemented)** — Core reflex that makes a scratchpad beat opening a full note app. |
| 2 | Bounded multi-slot buffers (5 fixed slots, dot switcher) | Tot | <0.2 ms | ~0.2 MB | Low (5× 7px dots) | **v1 Core (Implemented)** — Multiple holding buffers without files, naming, or tab bars. |
| 3 | Live Markdown input triggers (`# `, `- `, `1. `, `- [ ] `, `> `, `---`, inline marks) | Raycast Notes, Obsidian | <0.3 ms | ~0.1 MB | None | **v1 Core (Implemented)** — Instant WYSIWYG at typing speed with zero toolbar chrome. |
| 4 | Interactive keyboard + click checklists (`Ctrl+L` / `Ctrl+Enter`) | Obsidian, FromScratch, Raycast Notes | <0.2 ms | ~0.05 MB | None | **v1 Core (Implemented)** — Highest daily utility scratchpad pattern. |
| 5 | Plain-text paste default + URL-over-selection link wrap | Antinote, Tot | <0.5 ms | ~0.05 MB | None | **v1 Core (Implemented)** — Prevents broken rich pastes and auto-links selected text. |
| 6 | Crash-safe local auto-save (WAL + atomic `.md` checkpoints) | FromScratch, Tot, Antinote, Drafts | 0 ms UI thread | ~0.1 MB | None | **v1 Core (Implemented)** — Zero data loss, zero Save dialogs. |
| 7 | Always-on-top pin toggle (`Ctrl+Shift+P`) | Raycast Notes, Tot, Sticky Notes | <0.2 ms | 0 MB | Low (pin badge) | **v1 Core (Implemented)** — Essential reference mode while coding or in meetings. |
| 8 | Subtle live word / character counter | Tot, Drafts | <0.1 ms | 0 MB | Low (11px footer) | **v1 Core (Implemented)** — Near-zero cost via O(1) per-block delta. |
| 9 | Auto-indent & line reordering (`Alt+Up/Down`, `Tab`/`Shift+Tab`) | FromScratch, Obsidian | <0.2 ms | 0 MB | None | **v1 Core (Implemented)** — Fast keyboard-only outlining. |
| 10 | Transactional undo/redo with atomic Markdown-trigger revert | Obsidian, Raycast Notes | <0.2 ms | ~0.3 MB | None | **v1 Core (Implemented)** — Single `Ctrl+Z` reverts `# `→H1 back to literal `# `. |
| 11 | Inline links (`Ctrl+K`, bare URL auto-link, `Ctrl+Click` / `Ctrl+Enter`) | Tot, Raycast Notes, Obsidian | <0.3 ms | ~0.05 MB | Low (transient pill) | **v1 Core (Implemented)** — Safe allowlisted (`http`/`https`/`mailto`) link capture. |
| 12 | Copy All Markdown (`Ctrl+Shift+C`), Copy Plain (`Ctrl+Alt+C`), Undoable Clear (`Ctrl+Shift+Del`) | Tot, Drafts | <0.5 ms | ~0.1 MB | None | **v1 Core (Implemented)** — Completes ephemeral capture -> transfer -> clear loop. |
| 13 | In-slot incremental Find (`Ctrl+F`) | FromScratch, Drafts | <0.5 ms | ~0.1 MB | Low (transient pill) | **v1 Core (Implemented)** — Fast search for pasted logs/snippets without persistent UI. |
| 14 | Inline math, reactive variables & unit/currency conversion | Antinote | 1–4 ms risk | +2–5 MB | Low (gutter) | **Opt-in Mode / Plugin** — Useful for power users; adds parser overhead & prose false positives if always-on. |
| 15 | Inline timers & Pomodoro (`timer 10`) | Antinote | 1 Hz wakeup | +0.5 MB | Low (badge) | **Opt-in Mode / Plugin** — Breaks 0% idle sleep; orthogonal to core text capture. |
| 16 | Vim / modal keybinding mode | Antinote, Obsidian | <0.2 ms | ~0.2 MB | Low (mode label) | **Opt-in Mode / Plugin** — Valuable opt-in without complicating default Windows CUA shortcuts. |
| 17 | Block / outline folding (`Ctrl+[` / `Ctrl+]`) | FromScratch, Obsidian | 0.5–2 ms | ~0.3 MB | Low (chevrons) | **Opt-in Mode / Plugin** — Useful for long outlines; unnecessary complexity for short scratch buffers. |
| 18 | Pipe / Export actions (append to Obsidian vault, CLI pipe, webhook) | Drafts, Antinote, Obsidian QuickAdd | 0 ms hot-path | +1–3 MB | Low (on-demand) | **Opt-in Mode / Plugin** — High-value v1.1 extension; keeps capture surface untouched. |
| 19 | Cloud sync (proprietary backend / OneNote / iCloud) | Tot, Sticky Notes, Drafts | Network/lock risk | +10–30 MB | Low–High | **Opt-in Mode / Plugin** — Blows <25 MB budget; `--data-dir` already enables Syncthing/Git/OneDrive sync cleanly. |
| 20 | Slash-command block menu (`/h1`, `/todo`) | Raycast Notes | 1–3 ms | +0.5 MB | High | **Reject (Anti-feature)** — Redundant with direct Markdown triggers and shortcuts; adds popup friction. |
| 21 | Persistent formatting toolbar | Sticky Notes, Raycast Notes | <0.2 ms | ~0.2 MB | High | **Reject (Anti-feature)** — Violates zero-toolbar minimalism in a compact widget. |
| 22 | Unbounded note list, folders, tags & workspaces | Drafts, Raycast Notes, Obsidian | 2–10 ms | +5–15 MB | High | **Reject (Anti-feature)** — Turns an ephemeral scratchpad into a second-brain graveyard. |
| 23 | Embedded images, window screenshots & OCR | Sticky Notes, Obsidian | >16 ms risk | +30–150 MB | High | **Reject (Anti-feature)** — Breaks <25 MB memory ceiling and pure-text Markdown portability. |
| 24 | Built-in AI rewrite & auto source-URL spying | Raycast Notes, Sticky Notes | 500–3000 ms | +10–25 MB | High | **Reject (Anti-feature)** — Privacy, latency, and bloat anti-feature. |
