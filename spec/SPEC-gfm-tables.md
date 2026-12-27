# Spec: `gfm-tables` — V1 (Rev 2)

## Objective
Implement GFM 0.29 §4.10 pipe tables in `scratchpad-core` using flat `BlockKind::TableRow { is_header, alignments }` blocks (`\t`-delimited cells in `block.text`), with full inline formatting inside cells, cell-aware editing/navigation, bijective `\|` escaping, and meaningful `to_plain_text`.

## Behavioral Contracts

### 1. Parsing (GFM 0.29 §4.10)
- A table begins at line `i` when:
  - Line `i` contains an unescaped `|`.
  - Line `i + 1` is a valid delimiter row containing at least one `|` (so bare `---` NEVER collides with Setext H2!), with every cell matching `^:?-+:?$` and exact column count `cols == header_cells.len()` (`1 <= cols <= MAX_TABLE_COLS = 32`).
- Body rows: subsequent lines containing an unescaped `|` (not blank, not interrupting block syntax, AND NOT starting a new table header+delimiter pair at `i`/`i+1` so two adjacent tables never merge!) parse as `TableRow { is_header: false, alignments }` padded/truncated to `cols`.
- **Bijective `\|` cell splitting**: Scan left-to-right: on `\` immediately followed by `|`, emit literal `|` and advance 2 (never splitting on `\|`); on any other `\`, emit `\` and advance 1; on bare `|`, split cell.
  - Inverse in `serialize_table_cell`: insert `\` immediately before every `|` in the serialized cell string. Exact bijection for ALL `k >= 0` preceding backslashes (including `` `a\|b` `` and `![alt](https://example.com/a|b.png)`)!
- Any `\t` inside parsed cell text is normalized to space so `\t` is strictly a cell delimiter.

### 2. Paragraph After Table Collision Guard
- In `serialize.rs`: if a `Paragraph` immediately follows a `TableRow` and its rendered Markdown contains an unescaped `|`, escape `|` as `\|` (`parse_inline` recognizes `\|` as literal `|`), so `Paragraph("x | y")` after a table NEVER gets absorbed as a body row!

### 3. Editing & Keyboard Navigation
- `Tab` / `Shift+Tab`: moves caret between cells (`Tab` on last cell of last row appends a new body `TableRow`).
- `Enter`: empty row exits to `Paragraph`; non-empty row inserts a new body `TableRow` below with caret in cell 0.
- `Backspace` / `Delete`: never deletes `\t` separator; jumps across cell boundary instead.
- `Home` / `End` / `word_left` / `word_right` / `word_range_at`: respect `\t` cell boundaries inside `TableRow` so word selection never spans across cells.
- Multi-block selection deletion and paste normalize `\t` safely when merging into/out of `TableRow`, and `repair_structural_invariants()` ensures every contiguous `TableRow` run begins with `is_header == true`.
- Live trigger: typing a delimiter row (`| --- | --- |` + `Enter`) below a pipe-separated `Paragraph` promotes both into a GFM table.
- `to_plain_text`: joins cells with `" | "`.
