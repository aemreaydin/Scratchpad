# Spec: `core-ir-contracts` — V1 (Rev 2)

## Objective
Extend `scratchpad-core`'s flat `Vec<Block>` IR, atomic inline object representation, mark bitset, URL/image source validators, and `SlotDocument::assert_invariants` so all 11 Section 5 Markdown constructs fit natively without breaking `Position`, `Selection`, `UndoEntry`, `find_matches`, IME UTF-16 mapping, or `MAX_DOC_BYTES` atomic rollback.

## Tech Stack
Rust `stable` (edition 2024), `scratchpad-core` (zero OS, UI, I/O, or network dependencies; `serde`, `unicode-segmentation`).

## Commands
- Build/Check: `cargo check --workspace --locked`
- Test: `cargo test -p scratchpad-core --locked`
- Lint: `cargo clippy --workspace --all-targets --locked -- -D warnings`
- Network Guard: `.\scripts\check-network-isolation.ps1`

## Data Model & Public API Contract

### Resource Constants (`crates/scratchpad-core/src/lib.rs`)
- `MAX_DOC_BYTES: usize = 16 * 1024 * 1024`
- `MAX_MARKDOWN_PASTE_BYTES: usize = 512 * 1024`
- `MAX_URL_BYTES: usize = 8192`
- `MAX_LIST_INDENT: u8 = 3`
- `MAX_BLOCKQUOTE_DEPTH: u8 = 6`
- `MAX_TABLE_COLS: usize = 32`
- `MAX_LINK_REF_DEFS: usize = 4096`
- `MAX_LINK_REF_LABEL_BYTES: usize = 256`
- `MAX_EXPANDED_REF_LINK_BYTES: usize = 1024 * 1024` (1 MiB cap on cumulative resolved reference-link URL bytes per parse, preventing Undo-stack heap amplification)
- `MAX_IMAGE_ALT_BYTES: usize = 1024`
- `MAX_IMAGE_TITLE_BYTES: usize = 1024`

### Extended `BlockKind`
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableAlign { None, Left, Center, Right }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalloutKind { Note, Tip, Important, Warning, Caution }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),                                               // 1..=6
    BulletList { indent: u8 },                                 // 0..=MAX_LIST_INDENT
    NumberedList { indent: u8 },                               // 0..=MAX_LIST_INDENT
    Checklist { indent: u8, checked: bool },                   // 0..=MAX_LIST_INDENT
    Blockquote { depth: u8 },                                  // 1..=MAX_BLOCKQUOTE_DEPTH
    Callout { kind: CalloutKind },
    DefinitionDesc,
    FootnoteDef { id: String },
    FootnoteCont { id: String },
    CodeBlock { language: Option<String> },
    MathBlock,
    HtmlBlock,
    TableRow { is_header: bool, alignments: Vec<TableAlign> }, // 1..=MAX_TABLE_COLS
    LinkRefDef { label: String, title: Option<String> },       // text holds destination URL
    HorizontalRule,
}
```
- Helper constructors: `BlockKind::blockquote(depth: u8) -> Self` (clamps `1..=MAX_BLOCKQUOTE_DEPTH`), `BlockKind::heading(level: u8) -> Self` (clamps `1..=6`), `BlockKind::is_raw_text(&self) -> bool` (`HorizontalRule | CodeBlock | MathBlock | HtmlBlock | LinkRefDef`), `BlockKind::allows_hard_break(&self) -> bool` (prose blocks only).
- `Block::new(kind, text)`:
  - Clamps `Heading` to `1..=6`, `Blockquote.depth` to `1..=MAX_BLOCKQUOTE_DEPTH`, list `indent` to `0..=MAX_LIST_INDENT`.
  - For `TableRow { alignments, .. }`: enforces `1 <= alignments.len() <= MAX_TABLE_COLS` (defaults to `[TableAlign::None]` if empty) and normalizes `text` to contain exact `alignments.len() - 1` `\t` bytes (padding missing `\t`s, replacing excess `\t` and `\r`/`\n` with spaces).

### Extended `InlineMarks(u16)` & `InlineSpan`
- Widen `InlineMarks(u16)` (private inner field; bits `0..=6` unchanged):
  - `pub const MATH: Self = Self(1 << 7);`
  - `pub const RAW_HTML: Self = Self(1 << 8);`
  - `pub const fn is_exclusive(self) -> bool` — true if `CODE`, `MATH`, or `RAW_HTML` is set.
  - Deterministic exclusivity tie-break in `with_code_exclusivity` (renamed/aliased `with_exclusivity`): `CODE` > `MATH` > `RAW_HTML` (strips all other marks and `link`/`link_ref`). In `normalize_spans` sweep-line, the later span wins when switching between exclusive marks.
- `InlineSpan`:
  - Adds `#[serde(default)] pub link_ref: Option<String>`.
  - `normalize_spans` clears `link_ref` whenever `link.is_none()` or `marks.is_exclusive()`, and coalesces adjacent spans only when `marks == last.marks && link == last.link && link_ref == last.link_ref`.

### Atomic Inline Objects on `Block`
- `InlineImage { alt: String, url: String, title: Option<String>, range: Range<usize> }` (`alt` never contains `\t`, `\r`, or `\n`; visible text is `"[image]"` if `alt.is_empty()` else `format!("[img: {}]", alt)`).
- `InlineEmoji { shortcode: String, range: Range<usize> }` (visible text is `emoji_glyph(&shortcode)`).
- `Block` adds `images: Vec<InlineImage>`, `emojis: Vec<InlineEmoji>`, `hard_break: bool`.
- Unified atomic-range helpers on `Block` cover `footnote_refs`, `images`, and `emojis`:
  - All three vectors are sorted, non-overlapping, and mutually disjoint.
  - `FootnoteRef` and `InlineImage` forbid overlapping `CODE`, `MATH`, `RAW_HTML`, and `Link`.
  - `InlineEmoji` forbids `CODE`, `MATH`, `RAW_HTML`, and any partial-range `InlineSpan` (any non-exclusive `InlineSpan` overlapping an `InlineEmoji` is snapped/aligned to full atomic boundaries in `normalize_spans`).
  - Caret clamping (`clamp_position`), `Left`/`Right`/`word_left`/`word_right`/`word_range_at`, `Backspace`/`Delete` all treat every atomic range as an indivisible unit.

### Strict `is_safe_image_source(src: &str) -> bool`
- Rejects empty, `> MAX_URL_BYTES`, NUL, control chars, whitespace, bidi/zero-width chars.
- Remote: accepts `https://` and `http://` with non-empty remainder (rejects `mailto:`, `javascript:`, `data:`, `file:`, `vbscript:`).
- Local relative path:
  - Forbids ANY `\` (forward slashes `/` only), leading `/`, trailing `/`, empty segments (`//`), `.` or `..` segments, `:` anywhere (blocks drive letters and schemes).
  - Forbids any segment ending in `.` or space (Windows trailing-dot normalization bypass).
  - Forbids any segment whose stem before the first `.` (case-insensitive) matches Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`) — blocking `CON.png`, `NUL.jpg`, etc.
  - Requires final extension in `{png, jpg, jpeg, gif, webp}` (case-insensitive).

### Extended `assert_invariants` & `estimated_serialized_bytes`
- `assert_invariants` verifies:
  - `Heading(1..=6)`, `Blockquote { depth: 1..=MAX_BLOCKQUOTE_DEPTH }`, list `indent <= MAX_LIST_INDENT`.
  - Raw-text blocks have empty `spans`, `footnote_refs`, `images`, `emojis`, and `hard_break == false`.
  - `TableRow`: `1 <= alignments.len() <= MAX_TABLE_COLS`, exact `\t` count == `alignments.len() - 1`, no span/atom crosses `\t`, `hard_break == false`, first row of any contiguous `TableRow` run has `is_header == true`.
  - `FootnoteCont { id }`: valid ID, preceded by `FootnoteDef { id }`, `FootnoteCont { id }`, or (`Paragraph("")` preceded by `FootnoteDef { id }` or `FootnoteCont { id }`).
  - `HtmlBlock`: every contiguous `HtmlBlock` run satisfies `is_valid_html_block_run`.
  - All atomic vectors sorted, disjoint, UTF-8 aligned, visible-text matching, and caret never strictly inside any atomic range.
- `SlotDocument::estimated_serialized_bytes()` accounts for `images`, `emojis`, `TableRow` pipes/delimiters, `Callout` headers, and `LinkRefDef`.
- `SlotDocument::repair_structural_invariants()` runs after block-level edits/deletes/moves/pastes to maintain `TableRow`, `FootnoteCont`, and `HtmlBlock` run invariants.
