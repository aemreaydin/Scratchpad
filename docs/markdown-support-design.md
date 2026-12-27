# Scratchpad Markdown & Extended Markdown Design Document

**Applies to:** Scratchpad `v0.9.0` (`scratchpad-core`, `scratchpad-app`, `scratchpad-storage`, `scratchpad-platform`)  
**Status:** Current implementation reference (source-grounded) — Full CommonMark 0.31.2 + GFM 0.29 + Extended Markdown Parity

Scratchpad is a local-first WYSIWYG Markdown editor backed by a flat, canonical block model with lossless LF-only CommonMark/GFM + Extended Markdown round-tripping. Every document edit preserves strict UTF-8/grapheme boundaries, mutual-exclusivity invariants, linear-time parsing bounds, and a 16 MiB serialized ceiling.

---

## 1. Architecture Overview

![Markdown engine across crate boundaries](./diagrams/markdown-architecture.svg)

*Interactive standalone HTML with web typography: [markdown-architecture.html](./diagrams/markdown-architecture.html)*

### Crate Responsibilities

| Crate | Markdown Responsibility | Hard Boundary |
|---|---|---|
| `scratchpad-core` | Flat `Block` / `InlineSpan` / `FootnoteRef` model, `from_markdown` parser, `to_markdown` / `to_plain_text` serializers, live typing triggers, smart paste, undo/redo, runtime invariant verifier | Zero OS, UI, network, or I/O dependencies |
| `scratchpad-app` | GPUI `WysiwygEditorElement` 3-pass layout/paint, 12-language multiline `HighlightCache`, keymap bindings, pointer gestures (checkbox, `Cmd/Ctrl+Click` links & footnotes), 28 contrast-verified themes | Consumes `SlotDocument` via public API; never mutates storage directly |
| `scratchpad-storage` | Debounced (`180 ms`) per-tab `.md` snapshot + `.wal` persistence, `.bak.1..3` rotation, crash recovery | Zero `gpui`, `scratchpad-core`, or network dependencies |
| `scratchpad-platform` | OS external URL handoff (`open_external_url` with `is_allowed_external_url` validation) | Sole crate touching OS APIs |

---

## 2. Block Model & Live Triggers (Core + Extended)

Scratchpad stores a document as `Vec<Block>` (never empty; minimum one `BlockKind::Paragraph`). Each block holds one `BlockKind`, plain UTF-8 `text`, sorted non-overlapping `InlineSpan`s, sorted non-overlapping atomic `FootnoteRef`s, and cached grapheme/word counts.

![Live block promotion, continuation, and exit](./diagrams/block-lifecycle-state.svg)

*Interactive standalone HTML with web typography: [block-lifecycle-state.html](./diagrams/block-lifecycle-state.html)*

### Supported Block Kinds (16 Variants)

| BlockKind | Tier | Markdown Input | Live Typing Trigger | `Enter` Behavior | `Backspace` @ col 0 | Canonical `to_markdown` | `to_plain_text` | Shortcut (`Ctrl`/`Cmd`) |
|---|---|---|---|---|---|---|---|---|
| `Paragraph` | Core | Default line; leading `\` unescaped before block prefixes; trailing `  ` or `\` sets `hard_break` | Default; also bolded when followed by `DefinitionDesc` | Splits into new `Paragraph` (`Shift+Enter` sets `hard_break`) | Merges into previous block (removes prior `HorizontalRule`) | Escapes leading block prefixes / `[^id]:` / post-table `\|`; appends `  ` when `hard_break` | `text` | `Mod+Alt+0` |
| `Heading(1..=6)` | Core | ATX `# `..`###### ` (0–3 leading spaces) & Setext `===` (H1) / `---` (H2) | `# `..`###### ` on `Paragraph` or `Heading` | New `Paragraph` | Demotes to `Paragraph` | `# `..`###### ` | `text` | `Mod+Alt+1..6` |
| `BulletList { indent }` | Core | `- `, `* `, `+ ` (2 spaces per indent, `0..=3`) | `- `, `* `, `+ ` on `Paragraph` | Continues same `indent`; empty item exits to `Paragraph` | Outdents by 1, then demotes to `Paragraph` | `  `×`indent` + `- ` (escapes `- ---` thematic break) | `text` | `Mod+Shift+8` |
| `NumberedList { indent }` | Core | `1.`..`999999.` + space (`0..=3` indent) | `<1..6 digits>. ` on `Paragraph` | Continues same `indent`; empty item exits to `Paragraph` | Outdents by 1, then demotes to `Paragraph` | Dynamic per-indent `N. ` | `text` | `Mod+Shift+7` |
| `Checklist { indent, checked }` | GFM | `-`/`*`/`+` + `[ ]`/`[x]`/`[X]` (+ space or EOL) | `[ ] `, `[] `, `[x] `, `[X] ` on `Paragraph` or `BulletList`; `-`/`*`/`+` prefixed variants on `Paragraph` | Continues same `indent` with `checked: false`; empty item exits to `Paragraph` | Outdents by 1, then demotes to `Paragraph` | `  `×`indent` + `- [ ] ` / `- [x] ` | `[ ] ` / `[x] ` + `text` | `Mod+L` (kind), `Mod+Enter` (toggle) |
| `Blockquote { depth }` | Core | `> `, `>> `, `> > ` (`depth: 1..=6`) | `> `..`>>>>>> ` on `Paragraph`; `> ` at col 0 increments `depth` | Continues `depth`; empty decrements `depth` then exits to `Paragraph` | Decrements `depth`, then demotes to `Paragraph` | `>`×`depth` + ` ` (escapes leading `\>`) | `text` (or `>`×`depth` + ` ` when `depth > 1`) | `Mod+Shift+.` (`Tab`/`Shift+Tab` depth) |
| `Callout { kind }` | **Extended** | `> [!NOTE]`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION` + `> ` body lines | `> [!KIND] ` on `Paragraph` or `[!KIND] ` on `Blockquote(1)` | Continues `Callout { kind }`; empty exits to `Paragraph` | Demotes to `Paragraph` | `> [!KIND]\n> body...` | `[KIND] text` | — |
| `CodeBlock { language }` | Core / GFM | Fenced (0–3 spaces + `>=3` `` ` ``/`~`) & 4-space/tab indented (after list/footnote disambiguation) | Opening fence + `Enter` on `Paragraph` | Continues same `language`; closing fence + `Enter` exits to `Paragraph` | Demotes to `Paragraph` | Dynamic fence length (`max_run + 1`, min 3); `~` if lang contains `` ` `` | `text` | `Mod+Shift+E` |
| `MathBlock` | **Extended** | `$$`..`$$` multiline (dynamic `$` fence) & single-line `$$ expr $$` | `$$` + `Enter` on `Paragraph` | Continues `MathBlock`; `$$` + `Enter` exits to `Paragraph` | Demotes to `Paragraph` | Dynamic `$` fence (`max_run + 1`, min 2) | `text` | — |
| `HtmlBlock` | Core | CommonMark §4.6 Types 1–7 raw HTML blocks (strictly inert/non-executing) | Parsed from Markdown & paste | Continues `HtmlBlock`; empty exits to `Paragraph` | Demotes to `Paragraph` | Verbatim when valid HTML run, else escaped | `text` | — |
| `TableRow { is_header, alignments }` | GFM | GFM §4.10 pipe tables (`\| a \| b \|` + `\| :--- \| :---: \| ---: \|`, `1..=32` cols, `\t`-delimited cells) | Delimiter row `\| --- \| --- \|` + `Enter` below pipe `Paragraph` | Empty row exits to `Paragraph`; non-empty inserts new body row | Jumps cell boundary without deleting `\t`; empty col 0 exits to `Paragraph` | `\| cell \| ... \|` + delimiter row (bijective `\|` escaping) | `cell1 \| cell2` | `Tab`/`Shift+Tab` cells |
| `HorizontalRule` | Core | Thematic breaks (`---`, `***`, `___`, 0–3 leading spaces; disambiguated from Setext) | `---` + `Enter` on `Paragraph` | Splits into `Paragraph` | Demotes to `Paragraph` | `***` after non-empty `Paragraph`, `---` otherwise | `---` | — |
| `DefinitionDesc` | **Extended** | `: ` at line start | `: ` on `Paragraph` after non-empty `Paragraph`/`DefinitionDesc` | Continues `DefinitionDesc`; empty exits to `Paragraph` | Demotes to `Paragraph` | `: ` (`\: ` stays literal `Paragraph`) | `text` | — |
| `FootnoteDef { id }` | **Extended** | `[^id]:` or `[^id]: body` | `[^id]: ` on `Paragraph` | New `Paragraph` (`Shift+Enter` starts `FootnoteCont`) | Demotes to `Paragraph` | `[^id]:` or `[^id]: body` | `[id]: body` | — |
| `FootnoteCont { id }` | **Extended** | 4-space/tab indented continuation after `FootnoteDef`/`FootnoteCont` (with optional blank line) | `Shift+Enter` inside `FootnoteDef`/`FootnoteCont` | Continues `FootnoteCont { id }`; empty exits to `Paragraph` | Demotes to `Paragraph` | `    ` + body (escapes leading list prefixes) | `  ` + `text` | — |
| `LinkRefDef { label, title }` | Core | `[label]: url ["title"]` (`is_safe_url`, first definition wins, cap 4096) | Parsed from Markdown & paste | New `Paragraph` | Demotes to `Paragraph` | `[label]: url "title"` (escaped if mid-edit invalid URL) | `[label]: url` | — |

**Shared block editing rules:**
- **1-step Undo on triggers:** Live block and inline triggers push a secondary undo snapshot so one `Mod+Z` reverts to the literal typed trigger syntax (e.g., `---`, `**hi**`, `: `, `[^note]: `, `- [ ] `) rather than erasing the keystrokes.
- **List indentation:** `Tab` / `Shift+Tab` indent/outdent `BulletList`, `NumberedList`, and `Checklist` across `0..=3` (`MAX_LIST_INDENT = 3`). Outside lists, `Tab` inserts two spaces and `Shift+Tab` strips two leading spaces.
- **Soft break:** `Shift+Enter` (`insert_soft_break`) always splits into a plain `Paragraph` without continuing list, quote, or definition markers.
- **Visual block typography (`editor_element/runs.rs`):** `H1` `1.43×`, `H2` `1.21×`, `H3` `1.07×` (`base_weight + 200`, max `800`); `CodeBlock` `0.90×` monospace (`Cascadia Mono` / `Menlo`) inside rounded cards with top-right language badge; `DefinitionDesc` renders its preceding non-empty `Paragraph` bold (`+150`, clamped `550..=700`, `1 px` gap) as the definition term; `FootnoteDef` renders a `0.85×` muted `[id]` gutter badge.

### Extended Block Details

#### GFM Checklists
- Accepts `-`, `*`, and `+` list markers and `[ ]`, `[x]`, `[X]` checkboxes during parsing and live triggers; bare end-of-line markers (`- [ ]`, `+ [x]`) parse as empty checklist items, while `- [ ]foo` (missing space) stays a `BulletList`.
- Typing `[ ] `, `[] `, `[x] `, or `[X] ` at the start of an indented `BulletList` upgrades it to a `Checklist` while preserving `indent`.
- Checked items render a filled `accent` rounded box with a vector checkmark, muted `text_checked` foreground, and full-line strikethrough. Clicking the padded checkbox hitbox (`box_size + 8 px`) or pressing `Mod+Enter` toggles checked state.

#### Definition Lists
- Uses Pandoc / PHP Markdown Extra single-paragraph definition syntax (`Term\n: def 1\n: def 2`).
- Orphan `: orphan` at block `0` parses and round-trips cleanly from Markdown, while the live `: ` typing trigger intentionally requires a preceding non-empty `Paragraph` or `DefinitionDesc` to avoid accidental triggers on casual colons.
- Leading `\: ` escapes the definition marker and round-trips losslessly as a literal `Paragraph` starting with `: `.

#### Footnotes (Definitions + Atomic References)
- Valid IDs (`is_valid_footnote_id`): `1..=64` ASCII bytes matching `[A-Za-z0-9_-]`. Longer, empty, spaced, dotted, or non-ASCII IDs remain literal text.
- Inline `[^id]` parses into a `FootnoteRef { id, range }` whose visible block text is `[id]` (rendered in `link_color` with OpenType `sups` superscript glyphs).
- `FootnoteRef` ranges are **atomic**: caret clamping snaps out of interior offsets; `Left`/`Right`/word movement jumps over the entire `[id]`; `Backspace` at end or `Delete` at start removes the entire ref; partial edits expand across the whole ref; `clear_inline_formatting` and `normalize_spans` never strip refs; `find_matches` searches visible `[id]` without splitting refs.
- Navigation: `Mod+Click` on a footnote ref or `Mod+Enter` with caret on a ref jumps to the matching `FootnoteDef { id }` (or shows `"Footnote [id] not found"`); `Mod+[` (`JumpBackFootnote`) restores `last_footnote_origin`.

#### Fenced Code Blocks & Syntax Highlighting (12 Languages)
- Opening and closing fences require `0..=3` leading spaces (4+ spaces or tabs are literal text), matching CommonMark. Backtick info strings containing `` ` `` are rejected.
- `CodeBlock` blocks strictly forbid `InlineSpan`s and `FootnoteRef`s (enforced by `normalize_spans`, `toggle_block_kind`, block merges, and `assert_invariants`).
- `crates/scratchpad-app/src/syntax.rs` caches per-block `TokenSpan`s keyed by `(lang, in_state, text)` and threads multiline `LexState` (`BlockComment { depth }`, `HtmlComment`, `RawString { hashes }`, `DoubleString`, `SingleString`, `TripleDouble`, `TripleSingle`, `TemplateLiteral`, `MdFence { ch, len }`) across contiguous lines sharing the same language tag.

| `SyntaxLang` | Recognized Info-String Tags (case-insensitive) | Multiline Lexer States |
|---|---|---|
| `Rust` | `rs`, `rust` | Nested `/* ... */`, raw strings `r#"..."#`, double strings |
| `Cpp` | `c`, `h`, `cc`, `cpp`, `c++`, `cxx`, `hpp`, `hxx`, `hh`, `ino` | `/* ... */`, quoted strings, `#preprocessor` |
| `Js` | `js`, `mjs`, `cjs`, `jsx`, `ts`, `mts`, `cts`, `tsx`, `javascript`, `typescript` | `/* ... */`, template literals `` `...` ``, `@decorators` |
| `Json` | `json`, `jsonc`, `json5` | `/* ... */`, keys colored as `TypeName` |
| `Toml` | `toml` | Triple single/double strings |
| `Yaml` | `yaml`, `yml` | Single-line keys/comments/values |
| `Sql` | `sql`, `sqlite`, `postgres`, `pgsql` | `/* ... */`, quoted literals |
| `Shell` | `sh`, `bash`, `zsh`, `fish`, `shell`, `pwsh`, `ps1`, `powershell` | Quoted strings, `#` comments |
| `Python` | `py`, `python`, `python3`, `pyi` | Triple single/double strings |
| `Html` | `html`, `htm`, `xml`, `svg`, `xhtml` | `<!-- ... -->` comments |
| `Css` | `css`, `scss`, `sass`, `less` | `/* ... */`, strings, `@-rules`, hex colors |
| `Markdown` | `md`, `markdown` | Nested fenced blocks (`MdFence`) |
| `Plain` | Any unrecognized or omitted tag | Single `Plain` token (no highlighting) |

---

## 3. Inline Marks, Links & Render Pipeline (Core + Extended)

![From raw inline delimiters to 3-pass painted pixels](./diagrams/inline-render-layers.svg)

*Interactive standalone HTML with web typography: [inline-render-layers.html](./diagrams/inline-render-layers.html)*

### Supported Inline Constructs

| Construct | Tier | Markdown Syntax | Live Typing Trigger | Exclusivity / Guard Rules | Shortcut (`Ctrl`/`Cmd`) | Visual / OpenType Treatment |
|---|---|---|---|---|---|---|
| `BOLD` | Core | `**text**`, `__text__` (CommonMark §6.2 intraword rule) | Closing `**` or `__` (intraword guarded) | Composable with all non-exclusive marks + `Link` | `Mod+B` | Weight `+200` (clamped `700..=900`) |
| `ITALIC` | Core | `*text*`, `_text_` (CommonMark §6.2 intraword rule) | Closing `*` or `_` (no outer whitespace; intraword guarded) | Composable with all non-exclusive marks + `Link` | `Mod+I` | `FontStyle::Italic` |
| `STRIKETHROUGH` | GFM | `~~text~~` | Closing `~~` | Composable (including `~~~x~~~` with `SUBSCRIPT`) | `Mod+Shift+S` | `1 px` strikethrough |
| `CODE` | Core | `` `code` `` (multi-tick + single-space pad supported) | Closing `` ` `` | **Exclusive:** strips all other marks & `Link`; blocks atoms & autolinks | `Mod+E` or ``Mod+` `` | Monospace font + Pass 1 `code_bg` quad |
| `MATH` | **Extended** | `$expr$` (single `$`, not followed by digit, no outer ws) | Closing `$` (no outer whitespace) | **Exclusive:** strips other marks & `Link`; `O(log n)` pre-indexed `$` scan | — | Monospace italic + Pass 1 `code_bg` quad |
| `RAW_HTML` | Core | CommonMark §6.6 inline tags, comments, PI, declarations, CDATA | Parsed in `from_markdown` & paste | **Exclusive:** strictly inert text; 5 monotonic `O(n)` fail-until caches | — | Monospace `text_muted` + Pass 1 `code_bg` quad |
| `HIGHLIGHT` | **Extended** | `==text==` | Closing `==` (no outer whitespace) | Composable with all non-exclusive marks + `Link` | — | Pass 1 `highlight_bg` quad + `highlight_text` foreground |
| `SUBSCRIPT` | **Extended** | `~text~` | Closing `~` (no outer whitespace; skipped on `~~`) | **Mutually exclusive** with `SUPERSCRIPT` and exclusive marks | — | OpenType `subs=1` |
| `SUPERSCRIPT` | **Extended** | `^text^` | Closing `^` (no outer whitespace) | **Mutually exclusive** with `SUBSCRIPT` and exclusive marks | — | OpenType `sups=1` |
| Inline & Ref `Link` | Core | `[label](url)`, `[text][ref]`, `[text][]`, `[ref]` | Closing `)` on `[label](url)` | Requires `is_safe_url(url)`; `MAX_EXPANDED_REF_LINK_BYTES` (1 MiB) cap | `Mod+K` (popover), `Mod+Enter`/`Mod+Click` | `link_color` + `1 px` underline; `[text][ref]` preserved when `LinkRefDef` matches |
| `InlineImage` | Core | `![alt](url ["title"])`, `![alt][ref]` | Closing `)` on `![alt](url)` | **Atomic**; requires `is_safe_image_source(url)`; zero network fetching | `Mod+Enter`/`Mod+Click` (remote URL) | Pass 1 `surface_elevated` chip with `border_idle`; `[img: alt]` display |
| `InlineEmoji` | **Extended** | `:shortcode:` (static sorted GitHub/GFM table) | Closing `:` completing known shortcode | **Atomic**; 33-byte bounded `O(log K)` lookup; round-trips as `:shortcode:` | — | Unicode emoji glyph in `block.text` |
| Angle Autolink | Core | `<https://...>`, `<http://...>`, `<mailto:...>`, `<user@domain.tld>` | Parsed in `from_markdown` & paste | Checked before `RAW_HTML`; validates `is_safe_url` & `<= 8192 B` | — | Same as Inline `Link` (serializes as `[display](url)`) |
| Bare-URL Autolink | **Extended / GFM** | Live typing (`Space` / `Enter`) & Markdown paste | Trailing URL before `Space` or `Enter` | Trims GFM §6.9.1 trailing punct; skipped in exclusive marks, links, atoms | — | Same as Inline `Link`; 1-step Undo reverts |
| `FootnoteRef` | **Extended** | `[^id]` (`1..=64` ASCII `[A-Za-z0-9_-]`) | Parsed in `from_markdown` & paste | **Atomic**; mutually exclusive with exclusive marks and `Link` | `Mod+Enter`/`Mod+Click` (jump), `Mod+[` (back) | Rendered as `[id]` in `link_color` with OpenType `sups=1` |

**URL-token guard on live triggers:** When typing inside any whitespace-delimited token containing `https://`, `http://`, or `mailto:`, every delimited inline trigger except backtick `` ` `` is suppressed so paths like `(https://example.com/~alice/~bob)` never accidentally turn into subscripts or italics.

### Normalization, Canonical Serialization & Escaping

1. **Sweep-Line Normalization (`Block::normalize_spans`):** Clamps ranges to UTF-8 char boundaries, drops empty/unstyled spans, enforces `CODE` and `SUBSCRIPT`/`SUPERSCRIPT` exclusivity, resolves overlapping spans via an `O(S log S)` event sweep-line with `BTreeSet` index ordering (later span wins conflicts), and coalesces adjacent identical spans.
2. **Canonical 6-Layer Serializer (`serialize.rs`):** Walks `FootnoteRef` boundaries first, emitting `[^id]` verbatim outside inline span recursion. Non-footnote slices emit `CODE` spans (with minimal tick run `max_ticks + 1` and space padding if needed) or contiguous same-URL `[...](url)` links, then nest marks strictly in fixed order:
   `**Bold**` → `*Italic*` → `~~Strikethrough~~` → `==Highlight==` → `~Subscript~` → `^Superscript^` → escaped text.
3. **Bijective Escaping:**
   - Inline backslash escapes recognized by `parse_inline.rs`: `\`, `*`, `~`, `` ` ``, `[`, `]`, `(`, `)`, `<`, `=`, `^`, `:`.
   - `escape_inline_text` always escapes `\ * ~ ` [ ] < ^`, and escapes `=` **only** when adjacent to another `=` or at a segment boundary — keeping prose like `a = b` completely unescaped on disk while preventing delimiter merging around `==highlight==`.
   - `serialize_paragraph_text_with_footnotes` shifts any paragraph matching `\*(block_prefix)` up by one leading `\` (inverse of `parse_line`) and inserts `\` before `:` when a paragraph starts with an atomic `FootnoteRef` followed by `:` or `: `, preventing accidental coercion to `FootnoteDef`.
   - `escape_url` escapes `\`, `(`, and `)` inside `[label](url)` destinations.

### 3-Pass GPUI Paint & Contrast Guarantees

- **Pass 1 (Background Quads):** Inline `code_bg` and `highlight_bg` rectangles (plus `CodeBlock` card quads) paint **before** selection quads so translucent `selection_bg` composites cleanly above them.
- **Pass 2 (Selection, Markers, Caret):** Selection rectangles, bullet dots, checkbox quads/checkmarks, blockquote bars, horizontal rules, shaped numbered/footnote/language markers, and caret paint over Pass 1.
- **Pass 3 (Shaped `TextRun`s):** Only find-match backgrounds live in `TextRun.background_color`. Foreground color obeys strict precedence:
  `find_active_text` > `find_match_text` > `highlight_text` > `text_checked` > `link_color` > `text_muted` (blockquote) > `text_primary` (or `SyntaxPalette` inside `CodeBlock`).
- **Accessibility & Theme Verification:** Automated tests in `crates/scratchpad-app/src/theme.rs` verify WCAG AA/AAA contrast (`>= 12:1` body, `>= 4.5:1` muted/link/checked/highlight/composited selection, `>= 15:1` High Contrast), APCA `|Lc| >= 45` on syntax tokens, and Oklab deuteranopia/protanopia separation across all 28 bundled themes (4 built-ins + 24 Ghostty themes).

---

## 4. Smart Paste, URL Safety & DoS Bounds

![How clipboard paste routes through Markdown and URL guards](./diagrams/paste-url-flowchart.svg)

*Interactive standalone HTML with web typography: [paste-url-flowchart.html](./diagrams/paste-url-flowchart.html)*

### Paste Splicing & Link Semantics

- **URL wrap on paste:** Pasting a single safe URL over a non-collapsed selection outside `CodeBlock` / `HorizontalRule` / all-`CODE` wraps the selection as a link (`apply_link_checked`) and preserves prose untouched on `LimitExceeded`.
- **Markdown paste (`paste_plain_text`, `<= 512 KiB`):** Outside `CodeBlock` and inline `CODE`, clipboard text is normalized to LF, parsed via `from_markdown`, scanned for bare URLs (`autolink_block_bare_urls`), and spliced safely:
  - Non-empty left prefix + non-`Paragraph` first pasted block keeps the left prefix intact and inserts pasted blocks after it.
  - Non-empty right tail after a pasted `HorizontalRule` or `CodeBlock` moves into a new trailing `Paragraph` instead of merging into the HR or code line.
- **Raw paste (`paste_raw_text`, `Mod+Shift+V`) & Code-context paste:** Skips Markdown parsing and live triggers; multi-line paste inside a `CodeBlock` preserves `language` across lines `2..N`.
- **Multi-span link update (`apply_link_checked`):** Placing a collapsed caret inside a formatted link (`[foo **bar** baz](old)`) updates the URL across every contiguous span sharing that URL. Returns typed `ApplyLinkOutcome` (`Applied`, `InvalidUrl`, `NotAllowedInContext`, `LimitExceeded`).

### URL Safety Validation (`is_safe_url`)

Every parsed link, angle autolink, bare autolink, paste URL-wrap, link popover submission, and external OS handoff enforces:
- Allowed schemes only: `https://`, `http://`, or `mailto:` with non-empty remainder (`javascript:`, `file:`, `data:`, bare schemes rejected).
- Length bound: `<= 8192` bytes (`MAX_URL_BYTES`).
- Forbidden characters: NUL (`\0`), backslash (`\`), ASCII control characters, any whitespace, and Unicode zero-width / bidirectional override codepoints (`U+200B..=U+200F`, `U+2028..=U+202E`, `U+2060..=U+2069`, `U+FEFF`).

### Hard Resource Limits & Linear-Time Guards

| Guard / Constant | Value / Complexity | Enforced In | Purpose |
|---|---|---|---|
| `MAX_DOC_BYTES` | `16 MiB` (`16 * 1024 * 1024`) | `CheckedEdit` (`begin_checked_edit` / `commit_or_rollback`) + pre-cap paste check | Caps serialized Markdown per tab; atomically rolls back edits that would overshoot without leaking undo entries |
| `MAX_MARKDOWN_PASTE_BYTES` | `512 KiB` (`512 * 1024`) | `SlotDocument::paste_plain_text` | Pastes above `512 KiB` bypass Markdown parsing and insert literally |
| `MAX_URL_BYTES` | `8192` bytes | `is_safe_url`, `parse_link_at_bounded`, `parse_angle_autolink_at_bounded` | Bounds single URL allocation and serialization overhead |
| `MAX_LIST_INDENT` | `3` (4 levels: `0..=3`) | `model.rs`, `parse_block.rs`, `editing.rs`, `serialize.rs` | Bounds nested list indentation and horizontal gutter width |
| `MAX_UNDO_ENTRIES` | `256` snapshots | `SlotDocument::push_undo_entry` | Bounds in-memory undo stack depth while avoiding spurious eviction on no-op triggers |
| Footnote ID cap | `1..=64` ASCII `[A-Za-z0-9_-]` | `is_valid_footnote_id`, `parse_footnote_def_prefix`, `parse_footnote_ref_at` | Prevents O(n²) unclosed `[^` scans (`take(65)`) and invalid IDs |
| `InlineScanCache` | `O(n)` worst-case inline parse | `parse_inline.rs` | Pre-indexes backtick runs for `O(log n)` matching; caches failed `<`, `[`, URL-breaker offsets and unclosed `**`, `~~`, `==`, `^`, `*`, `~` delimiters to eliminate quadratic ReDoS |
| `normalize_spans` | `O(S log S)` | `model.rs` | Sweep-line `BTreeSet` merge scales cleanly to 50,000+ spans |

---

## 5. Intentional Security & Architecture Boundaries

All CommonMark 0.31.2, GFM 0.29, and Extended Markdown constructs previously listed here are now contractually supported with lossless round-trip parity (`to_markdown(from_markdown(to_markdown(doc))) == to_markdown(doc)`). The following boundaries are **intentionally enforced** for security and local-first privacy:

| Boundary | Enforced Behavior |
|---|---|
| Raw HTML execution | `HtmlBlock` and inline `RAW_HTML` are strictly inert, non-executing text painted in monospace; scripts, event handlers, iframes, and remote resources never execute. |
| Remote image network fetching | `InlineImage` renders as a local styled chip (`[img: alt]`) with zero automatic network requests (preventing tracking-pixel exfiltration); `Mod+Click` opens safe `http(s)://` image URLs via `is_allowed_external_url`. |
| Local image path containment | `is_safe_image_source` + `scratchpad_platform::validate_safe_local_image_path` reject `..` traversal, backslashes, drive letters, Windows reserved device names (`CON`..`LPT9`, `COM¹`..`LPT³`), `.svg`, BiDi chars, non-regular files, and symlinks/reparse points (`ReparsePointRejected`). |
| Reference-link amplification | `MAX_LINK_REF_DEFS` (`4096`), `MAX_EXPANDED_REF_LINK_BYTES` (`1 MiB`), and `MAX_UNDO_BYTES` (`64 MiB`) prevent `[a][b]` / `![a][b]` expansion bombs and Undo-stack OOM. |

---

## 6. Source & Verification Map

| Area | Primary Source Files | Verification Suites |
|---|---|---|
| Core data model & invariants | [model.rs](../crates/scratchpad-core/src/model.rs), [invariants.rs](../crates/scratchpad-core/src/editor/invariants.rs) | [extended_markdown_characterization.rs](../crates/scratchpad-core/tests/extended_markdown_characterization.rs), [proptest_editor.rs](../crates/scratchpad-core/tests/proptest_editor.rs) |
| Parser & serializer | [parse_block.rs](../crates/scratchpad-core/src/markdown/parse_block.rs), [parse_inline.rs](../crates/scratchpad-core/src/markdown/parse_inline.rs), [serialize.rs](../crates/scratchpad-core/src/markdown/serialize.rs) | `extended_markdown_characterization.rs` (round-trip, escaping, DoS linear-time bounds) |
| Live triggers, spans & paste | [triggers.rs](../crates/scratchpad-core/src/editor/triggers.rs), [spans.rs](../crates/scratchpad-core/src/editor/spans.rs), [editing.rs](../crates/scratchpad-core/src/editor/editing.rs) | `extended_markdown_characterization.rs`, `proptest_editor.rs` |
| WYSIWYG layout, paint & syntax | [runs.rs](../crates/scratchpad-app/src/editor_element/runs.rs), [paint.rs](../crates/scratchpad-app/src/editor_element/paint.rs), [syntax.rs](../crates/scratchpad-app/src/syntax.rs) | [tests.rs](../crates/scratchpad-app/src/editor_element/tests.rs), [theme.rs](../crates/scratchpad-app/src/theme.rs) |
| Keymap & pointer gestures | [keymap.rs](../crates/scratchpad-app/src/view/keymap.rs), [input.rs](../crates/scratchpad-app/src/view/input.rs), [render.rs](../crates/scratchpad-app/src/view/render.rs) | [ui.rs](../crates/scratchpad-app/tests/ui.rs), [workflows.rs](../crates/scratchpad-app/tests/e2e/workflows.rs) |
