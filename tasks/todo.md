# Task Checklist: Full CommonMark + GFM + Extended Markdown Parity

## Slice 1: Core IR, Atomic Inline Objects, Validators & Invariants
- **Acceptance:** All new `BlockKind` variants, `InlineMarks(u16)` (`MATH`, `RAW_HTML`), `InlineSpan.link_ref`, `InlineImage`, `InlineEmoji`, `Block.hard_break`, `is_safe_image_source`, and extended `assert_invariants` compile across the workspace with zero regressions.
- **Verify:** `cargo test --workspace --locked`
- **Files:** `crates/scratchpad-core/src/{lib.rs,model.rs,editor/spans.rs,editor/invariants.rs,editor/mod.rs,editor/editing.rs,editor/navigation.rs,editor/triggers.rs,markdown/parse_block.rs,markdown/serialize.rs}`, `crates/scratchpad-app/src/editor_element/{runs.rs,paint.rs}`

## Slice 2: H4–H6 & Setext Headings, Nested Blockquotes, Callouts, Indented Code
- **Acceptance:** All 4 block constructs parse, round-trip idempotently, obey `***` vs `---` and 4-space vs `MAX_LIST_INDENT` disambiguation, support live triggers with 1-step Undo, and pass characterization tests.
- **Verify:** `cargo test -p scratchpad-core --locked`
- **Files:** `crates/scratchpad-core/src/markdown/{parse_block.rs,serialize.rs}`, `crates/scratchpad-core/src/editor/{triggers.rs,editing.rs,spans.rs}`, `crates/scratchpad-core/tests/extended_markdown_characterization.rs`

## Slice 3: Multi-Paragraph Footnotes, Block Math, Block HTML, Hard Line Breaks
- **Acceptance:** `FootnoteCont`, `MathBlock`, `HtmlBlock`, and `hard_break` parse, serialize idempotently, enforce orphan-`FootnoteCont` promotion, support triggers/`Shift+Enter`, and pass characterization tests.
- **Verify:** `cargo test -p scratchpad-core --locked`
- **Files:** `crates/scratchpad-core/src/markdown/{parse_block.rs,serialize.rs}`, `crates/scratchpad-core/src/editor/{editing.rs,mod.rs}`, `crates/scratchpad-core/tests/extended_markdown_characterization.rs`

## Slice 4: Underscore Emphasis, Inline Math, Emoji Shortcodes
- **Acceptance:** CommonMark §6.2 intraword `_`/`__`, `$...$` inline math, and `:shortcode:` atomic `InlineEmoji` parse in `O(n)`, serialize bijectively, support live triggers with 1-step Undo, and pass characterization tests.
- **Verify:** `cargo test -p scratchpad-core --locked`
- **Files:** `crates/scratchpad-core/src/markdown/{mod.rs,emoji.rs,parse_inline.rs,serialize.rs}`, `crates/scratchpad-core/src/editor/triggers.rs`, `crates/scratchpad-core/tests/extended_markdown_characterization.rs`

## Slice 5: Images, Reference-Style Links, Inline Raw HTML
- **Acceptance:** `![alt](url)`, 2-pass `[text][ref]` + `[ref]: url` (with amplification budget), and CommonMark §6.6 inline raw HTML parse in `O(n)`, serialize idempotently, reject unsafe URLs/paths, and pass characterization tests.
- **Verify:** `cargo test -p scratchpad-core --locked`
- **Files:** `crates/scratchpad-core/src/markdown/{parse_block.rs,parse_inline.rs,serialize.rs}`, `crates/scratchpad-core/src/editor/{triggers.rs,spans.rs}`, `crates/scratchpad-core/tests/extended_markdown_characterization.rs`

## Slice 6: GFM Pipe Tables
- **Acceptance:** GFM §4.10 pipe tables parse, align, serialize canonically with `\|` escaping, support `Tab`/`Shift+Tab`/`Enter`/`Backspace`/`Delete` cell editing and live delimiter trigger, preserve `\t` invariants, and pass characterization tests.
- **Verify:** `cargo test -p scratchpad-core --locked`
- **Files:** `crates/scratchpad-core/src/markdown/{parse_block.rs,serialize.rs}`, `crates/scratchpad-core/src/editor/{editing.rs,mod.rs,invariants.rs}`, `crates/scratchpad-core/tests/extended_markdown_characterization.rs`

## Slice 7: GPUI Layout/Paint, Keybindings & Platform Image Security Guard
- **Acceptance:** All 11 constructs render cleanly in 3-pass GPUI paint (including per-cell table layout/caret/hit-testing), `Mod+Alt+4..6` shortcuts work, `validate_safe_local_image_path` rejects symlinks/reparse points/traversal, and `ui-guard` passes.
- **Verify:** `cargo test --workspace --locked` and `.\scripts\release-ops.ps1 -Action ui-guard`
- **Files:** `crates/scratchpad-platform/src/lib.rs`, `crates/scratchpad-app/src/editor_element/{mod.rs,layout.rs,runs.rs,paint.rs}`, `crates/scratchpad-app/src/view/{keymap.rs,render.rs,input.rs}`

## Slice 8: Proptest Fuzzing, 28-Theme Accessibility & Headless E2E
- **Acceptance:** `proptest_editor.rs` (`>= 1000` cases), `editor_element/tests.rs`, `theme.rs` (all 28 themes WCAG/APCA/Oklab), and `tests/e2e/workflows.rs` cover every new construct and pass with zero warnings.
- **Verify:** `cargo test --workspace --locked` and `.\scripts\run-e2e.ps1 -Live`
- **Files:** `crates/scratchpad-core/tests/proptest_editor.rs`, `crates/scratchpad-app/src/editor_element/tests.rs`, `crates/scratchpad-app/src/theme.rs`, `crates/scratchpad-app/tests/e2e/workflows.rs`
