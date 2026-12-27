# Implementation Plan: Full CommonMark + GFM + Extended Markdown Parity

Source spec: [spec/capability-map.md](../spec/capability-map.md)

## Overview
Implement all 11 Section 5 Markdown constructs in 8 thin vertical slices across `scratchpad-core`, `scratchpad-platform`, and `scratchpad-app`. Every slice compiles cleanly and keeps `cargo test --workspace --locked` green before advancing.

## Architecture Decisions
- **Flat `Vec<Block>` preserved:** Tables (`TableRow` with `\t`-delimited cells), nested blockquotes (`Blockquote { depth }`), callouts (`Callout { kind }`), multi-paragraph footnotes (`FootnoteCont { id }`), display math (`MathBlock`), block HTML (`HtmlBlock`), link ref defs (`LinkRefDef`), and hard breaks (`Block.hard_break`) fit cleanly in `Vec<Block>` without changing `Position`, `Selection`, `UndoEntry`, `find_matches`, IME UTF-16 mapping, or `MAX_DOC_BYTES` atomic rollback.
- **Setext vs HR bijection:** `HorizontalRule` serializes as `***` when immediately following a non-empty `Paragraph` and `---` otherwise; `looks_like_block_prefix` escapes `***` and Setext underlines (`===`/`---`).
- **Zero-network / non-executing security:** Remote images never trigger network requests; local images enforce `is_safe_image_source` + symlink/reparse-point rejection (`validate_safe_local_image_path`); raw HTML is strictly inert text; reference links enforce `MAX_LINK_REF_DEFS` and `MAX_DOC_BYTES` expansion budget.
- **O(n) parsing & O(S log S) normalization:** `InlineScanCache` memoizes failed scans for `_`, `$`, `<!--`, `<tag`, `![`, `[ref]` so 100 KiB pathological inputs parse in `< 50 ms`.

## Task List

### Phase 1: Foundation
- [ ] Slice 1: Extend core IR, `InlineMarks(u16)`, atomic inline objects, validators, and `assert_invariants`

### Phase 2: Block Extensions
- [ ] Slice 2: H4–H6 & Setext headings, nested blockquotes, callouts, and 4-space indented code blocks
- [ ] Slice 3: Multi-paragraph footnotes, block math (`$$...$$`), block raw HTML, and hard line breaks

### Checkpoint: Block Parity
- [ ] `cargo test --workspace --locked` green; round-trip idempotency for all block constructs

### Phase 3: Inline Extensions & Tables
- [ ] Slice 4: Underscore emphasis (`_`/`__`), inline math (`$...$`), and emoji shortcodes (`:smile:`)
- [ ] Slice 5: Images (`![alt](url)`), reference-style links (`[text][ref]` + `[ref]: url`), and inline raw HTML
- [ ] Slice 6: GFM pipe tables (`TableRow`), cell-aware editing, alignment, and serialization

### Checkpoint: Core Engine Parity
- [ ] `cargo test -p scratchpad-core --locked` green; 100 KiB pathological inputs `< 50 ms`

### Phase 4: UI, Security, A11y & E2E
- [ ] Slice 7: GPUI 3-pass layout/paint (including per-cell tables), H4–H6 keybindings, and platform symlink/reparse image guard
- [ ] Slice 8: Extend `proptest_editor.rs` (`>= 1000` cases), `editor_element/tests.rs`, `theme.rs` (28 themes), and `tests/e2e/workflows.rs`

### Checkpoint: Complete
- [ ] All quality, security, performance, and accessibility audits passed
- [ ] All CI verification commands green and `docs/markdown-support-design.md` updated

## Risks and Mitigations
| Risk | Impact | Mitigation |
|---|---|---|
| Escape bijection drift between `parse_inline`/`parse_block` and `serialize` | High | Adversarial doubt loops + `proptest` (`>= 1000` cases) asserting `to_markdown(from_markdown(to_markdown(doc))) == to_markdown(doc)` |
| Table `\t` delimiter corrupted by edit/paste/selection | High | Guard `\t` in insert/delete/backspace/selection + enforce exact `\t` count in `assert_invariants` |
| Quadratic backtracking on hostile `_`, `$`, `<!--`, `[a][b]` | High | `InlineScanCache` monotonic failure bounds + 100 KiB `< 50 ms` benchmarks |
| Raw color literal or direct `gpui` import regression | Med | Use `Theme` semantic tokens only; verify with `ui-guard` |
