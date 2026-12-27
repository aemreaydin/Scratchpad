# Spec: `block-extensions` — V1 (Rev 2)

## Objective
Implement lossless, `O(n)` parsing, canonical serialization, bijective escaping, live triggers, editing semantics, smart paste, and `to_plain_text` for H4–H6 & Setext headings, nested blockquotes, callouts, 4-space indented code blocks, multi-paragraph footnotes, block math, block raw HTML, and hard line breaks.

## Behavioral Contracts & Disambiguation Rules

### 1. Headings H4–H6, Setext Headings & Thematic Breaks
- **ATX Headings**: 0–3 leading spaces + `1..=6` `#` + space → `BlockKind::Heading(level)`.
- **Setext Headings (CommonMark §4.3)**: 0–3 leading spaces + `>= 1` `=` (H1) or `-` (H2) + optional trailing spaces/tabs immediately following a non-empty `Paragraph` (with `hard_break == false`) promotes that `Paragraph` to `Heading(1)`/`Heading(2)` and consumes the underline.
- **Thematic Breaks (CommonMark §4.1)**: 0–3 leading spaces + `>= 3` matching `-`, `*`, or `_` (with optional spaces/tabs between/after) when NOT a Setext underline → `BlockKind::HorizontalRule`.
- **Canonical Serialization**:
  - `Heading(1..=6)` → `"#".repeat(level.clamp(1, 6))` + `" "` + inline.
  - `HorizontalRule` → `"***"` when immediately preceded by a non-empty `Paragraph`, and `"---"` otherwise (prevents `Paragraph + HorizontalRule` from round-tripping into Setext H2!).
  - `looks_like_block_prefix` escapes ATX `# `..`###### `, thematic breaks (`---`, `***`, `___`), and Setext underlines (`===`, `---`, `-`, `=`).
- **Live Triggers**: `# `..`###### ` on `Paragraph` or `Heading(_)`.

### 2. Nested Blockquotes (`>> `)
- **Parsing**: 0–3 leading spaces + `k` (`1..=MAX_BLOCKQUOTE_DEPTH`) `>` markers separated by optional single space (or bare `>`/`>>` at EOL) → `BlockKind::Blockquote { depth: k }`.
- **Serialization**: `">".repeat(depth)` + `" "` + inline. If rendered inline starts with `>` (after optional spaces), prepend `\` (`parse_inline` unescapes `\>`), preventing `Blockquote { depth: 1 }("> foo")` from turning into `depth: 2`!
- **Editing / Triggers**: `> `..`>>>>>> ` on `Paragraph`; `> ` at col 0 of `Blockquote { depth < MAX }` increments depth; `Backspace` at col 0 or `Enter` on empty decrements depth (or demotes to `Paragraph` at depth 1); `Tab`/`Shift+Tab` adjusts depth `1..=MAX_BLOCKQUOTE_DEPTH`.

### 3. Admonitions / Callouts (`> [!NOTE]`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION`)
- **Parsing**: `> [!KIND]` (case-insensitive) starts a `Callout { kind }` run. Subsequent contiguous `> ` lines join the same `Callout { kind }` UNLESS the line itself is a new `> [!OTHER_KIND]` callout header (which starts a new `Callout { other_kind }` run!).
- **Serialization**: Contiguous same-kind `Callout { kind }` run emits `> [!KIND]` header line + `> <inline>` for each block (single empty block emits `> [!KIND]`).
- **Live Triggers**: `[!NOTE] ` etc. at col 0 of `Blockquote { depth: 1 }` or `> [!NOTE] ` on `Paragraph`.
- **Plain text**: `[KIND] <text>` on first block of run, `<text>` on continuations.

### 4. 4-Space Indented Code Blocks
- **Parsing**: Checked AFTER list/checklist prefixes (`indent <= MAX_LIST_INDENT`). Outside fences/math/HTML/active footnote continuation, if a line has `>= 4` leading spaces (or leading `\t`), is NOT a list/checklist item, and does NOT interrupt a non-empty `Paragraph`: strip 4 spaces (or 1 `\t`) → `BlockKind::CodeBlock { language: None }`.
- **Serialization**: Canonical fenced ```` ``` ```` block.
- **Paragraph Escape**: `looks_like_block_prefix` escapes lines starting with 4 spaces or `\t`.

### 5. Multi-Paragraph / Indented Footnote Definitions (`FootnoteCont`)
- **Parsing**: Checked AFTER list/checklist prefixes (`indent <= MAX_LIST_INDENT`). After `FootnoteDef { id }` or `FootnoteCont { id }` (directly OR after 1 empty `Paragraph("")`), a line with `>= 4` leading spaces (or `\t`) that is NOT a list/checklist item strips 4 spaces (or 1 `\t`) → `BlockKind::FootnoteCont { id }`.
- **Serialization**: `"    "` + rendered inline (with leading `\` escape if rendered inline matches a list/checklist prefix so `FootnoteCont` never turns into `Checklist { indent: 2 }`!).
- **Editing**: `Shift+Enter` on `FootnoteDef`/`FootnoteCont` inserts `FootnoteCont { id }`. `Enter` on non-empty `FootnoteCont` continues; empty exits to `Paragraph`. `Backspace` at col 0 demotes to `Paragraph`.

### 6. Block Math (`$$...$$`)
- **Parsing**: 0–3 leading spaces + `>= 2` `$` chars (`fence_len`) on its own line opens `MathBlock` until closing line with `>= fence_len` `$` chars (0–3 leading spaces, optional trailing spaces). Single-line `$$ expr $$` also parses as `MathBlock("expr")`.
- **Serialization**: Dynamic fence length `max_consecutive('$') + 1` (min 2) across contiguous `MathBlock` lines — prevents interior `$$` from closing the block prematurely!
- **Live Triggers**: `$$` + `Enter` on `Paragraph` enters `MathBlock`; `$$` + `Enter` inside `MathBlock` exits to `Paragraph`.
- **Paragraph Escape**: `looks_like_block_prefix` escapes `$$` lines.

### 7. Block Raw HTML (`HtmlBlock`)
- **Parsing**: CommonMark §4.6 Types 1–7 (zero execution/interpretation). Type 6 requires standalone block tag (no trailing non-HTML inline text after a closing tag on the same line, or multi-line until blank line).
- **Serialization**: Verbatim emission for valid `HtmlBlock` runs.
- **Editing**: `continuation()` returns `BlockKind::HtmlBlock`; `Enter` on empty `HtmlBlock` exits to `Paragraph`; `Backspace` at col 0 demotes to `Paragraph`; `repair_structural_invariants()` demotes any `HtmlBlock` run whose opening line no longer starts a valid HTML block (or whose Type 6 run is split by an empty line) to `Paragraph`.

### 8. Hard Line Breaks (`hard_break: bool`)
- **Parsing**: On any prose block followed by another block, if raw line ends with `"  "`, strip exactly 2 trailing spaces and set `hard_break = true` (trailing unescaped `\` at EOL also normalizes to `hard_break = true`).
- **Serialization**: Append `"  "` to `rendered` BEFORE checking `needs_leading_block_escape(&rendered)` (preventing `Paragraph("  ", hard_break: true)` from turning into 4-space `CodeBlock`!).
- **Editing**: `Shift+Enter` on prose blocks (other than `FootnoteDef`/`FootnoteCont`) sets `hard_break = true` on the left block.
