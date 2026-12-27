# Capability Map: Full CommonMark + GFM + Extended Markdown Parity

**Target:** Scratchpad `v0.9.0` (eliminating all Section 5 gaps in `docs/markdown-support-design.md`)

| Module id | Responsibility | Constructs Covered | Depends on |
|---|---|---|---|
| `core-ir-contracts` | Extended `BlockKind`, `InlineMarks(u16)`, atomic inline objects (`FootnoteRef`, `InlineImage`, `InlineEmoji`), `TableAlign`, `CalloutKind`, `Block.hard_break`, `is_safe_image_source`, `assert_invariants`, and DoS/resource bounds | Foundation for all 11 Section 5 constructs | — |
| `block-extensions` | Block-level parsing, canonical serialization, leading-escape bijection, live triggers, editing, smart paste, and `to_plain_text` | H4–H6 & Setext headings, nested blockquotes (`>> `), 4-space indented code blocks, multi-paragraph footnotes (`FootnoteCont`), block math (`$$...$$`), block raw HTML, admonitions/callouts (`> [!NOTE]`), hard line breaks (`  \n`) | `core-ir-contracts` |
| `inline-extensions` | Linear-time `InlineScanCache` inline parsing, canonical serialization, bijective escaping, reference-link resolution, live triggers, and smart paste | Underscore emphasis (`_italic_`, `__bold__`), images (`![alt](url)`), reference-style links (`[text][ref]` + `[ref]: url`), inline raw HTML, inline math (`$...$`), emoji shortcodes (`:smile:`) | `core-ir-contracts`, `block-extensions` |
| `gfm-tables` | GFM pipe table parsing, alignment, cell-aware editing (`Tab`/`Shift+Tab`/`Enter`/`Backspace`), serialization, cell pipe escaping, and plain-text output | GFM tables (`\| a \| b \|`) | `core-ir-contracts`, `inline-extensions` |
| `ui-layout-a11y` | GPUI 3-pass layout/paint, per-cell table layout, callout/math/html/image/hard-break visuals, H4–H6 typography & keybindings, pointer/keyboard interaction, local image symlink/reparse guard, and 28-theme WCAG/APCA/Oklab verification | UI, interaction, security, and accessibility for all 11 constructs | `block-extensions`, `inline-extensions`, `gfm-tables` |

**Build order:** `core-ir-contracts` → `block-extensions` → `inline-extensions` → `gfm-tables` → `ui-layout-a11y`

## Spec Index
- [SPEC-core-ir-contracts.md](./SPEC-core-ir-contracts.md)
- [SPEC-block-extensions.md](./SPEC-block-extensions.md)
- [SPEC-inline-extensions.md](./SPEC-inline-extensions.md)
- [SPEC-gfm-tables.md](./SPEC-gfm-tables.md)
- [SPEC-ui-layout-a11y.md](./SPEC-ui-layout-a11y.md)
