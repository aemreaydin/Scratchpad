# Spec: `inline-extensions` — V1 (Rev 2)

## Objective
Implement `O(n)` parsing (`InlineScanCache`), canonical serialization, bijective escaping, reference-link resolution (with amplification defenses), live typing triggers, and smart paste for underscore emphasis, images, reference-style links, inline raw HTML, inline math, and emoji shortcodes.

## Behavioral Contracts

### 1. Underscore Emphasis (`_italic_`, `__bold__`)
- CommonMark 0.31.2 §6.2 left/right-flanking + intraword rule (`foo_bar_baz` stays literal).
- `InlineScanCache` tracks `no_close_dunder` and `no_close_under`.
- Canonical serialization: `**bold**` and `*italic*`.
- Escaping: `parse_inline` recognizes `\_`. `escape_inline_text` keeps `_` unescaped strictly between two alphanumeric chars inside a segment, escapes `\_` otherwise.
- Live triggers: `__bold__`, `_italic_` with intraword guard, no outer whitespace, skipped in URL tokens and exclusive marks.

### 2. Images (`![alt](url)` and `![alt](url "title")`)
- Checked BEFORE `[label](url)`! Also supports reference images `![alt][ref]`.
- Validates `is_safe_image_source(url)`, caps `alt <= MAX_IMAGE_ALT_BYTES`, `title <= MAX_IMAGE_TITLE_BYTES`, sanitizes `\t`/`\r`/`\n` in `alt` to space.
- If `![alt](mailto:a@b.com)` fails `is_safe_image_source`, `!` stays literal and `[alt](mailto:a@b.com)` parses as a link; on serialization, `!` before `[` is escaped as `\![alt](mailto:a@b.com)` (100% idempotent!).
- **Escaping**: `parse_inline` recognizes `\!`. `escape_inline_text` escapes `!` when followed by `[` OR at the end of a segment (preventing `"!"` + `[link](url)` from colliding into `InlineImage`!).
- `InlineScanCache` tracks `no_close_bracket` so unclosed `![![![...` fails in `O(1)`.
- Live trigger: `![alt](url)` with valid `is_safe_image_source(url)` → atomic `InlineImage` (1-step Undo reverts).

### 3. Reference-Style Links (`[text][ref]`, `[text][]`, `[ref]` + `[ref]: url "title"`)
- **2-Pass Block Parse**: Pass 1 collects `[label]: dest [title]` outside code/math/HTML blocks (`label <= MAX_LINK_REF_LABEL_BYTES`, `is_safe_url(dest)`, `<= MAX_LINK_REF_DEFS = 4096`; first normalized label wins; unescapes `\"` and `\\` in titles). Pass 2 emits `BlockKind::LinkRefDef { label, title }` (`text = dest`).
- **Amplification Defense**: Cumulative resolved reference-link URL bytes per `from_markdown` call capped at `MAX_EXPANDED_REF_LINK_BYTES` (1 MiB); excess reference links stay literal text.
- **Serialization**:
  - `LinkRefDef { label, title }`: if `is_safe_url(block.text.trim())`, emits `[label]: <text>` (with escaped `"title"` if present); otherwise emits escaped paragraph text `\[label\]: <escaped>` (idempotent even mid-edit!).
  - `InlineSpan` with `link_ref: Some(r)` and `link: Some(u)`: emits `[text][r]` ONLY if a `LinkRefDef` with normalized label `r` exists in the document AND its trimmed `text == u`; otherwise emits `[text](u)`.
- **Editing (`LinkRefDef`)**: `continuation()` returns `Paragraph`; `Backspace` at col 0 demotes to `Paragraph`.

### 4. Inline Raw HTML (`<span>`, `<br>`, `<!-- ... -->`)
- Checked AFTER angle autolinks. Matches CommonMark §6.6 open tag, close tag, comment `<!-- ... -->`, PI `<? ... ?>`, declaration `<!NAME ...>`, CDATA `<![CDATA[ ... ]]>`.
- `InlineScanCache` maintains separate monotonic `fail_until` bounds for ALL 5 forms: `html_comment_fail_until`, `html_pi_fail_until`, `html_decl_fail_until`, `html_cdata_fail_until`, `html_tag_fail_until` (`O(n)` guaranteed on every hostile unclosed form).
- **Serialization**: Emits verbatim if `is_valid_inline_raw_html(seg)` AND (if at col 0 of a `Paragraph`) the resulting line does NOT match `starts_html_block`; otherwise escapes via `escape_inline_text` (preventing `Paragraph` → `HtmlBlock` drift!).

### 5. Inline Math (`$...$`)
- Single `$` (not `$$`), opening `$` not followed by whitespace, closing `$` not preceded by whitespace and not followed by ASCII digit, non-empty interior.
- **O(n) Scan**: `InlineScanCache` pre-indexes valid closing `$` offsets (`math_closes: Option<Vec<usize>>`) and next `$` offsets; if the very next unescaped `$` is not a valid close, opener fails in `O(1)` (`"$a$5 $a$5 ..."` is strictly `O(n)` and never spans across `$5`!).
- **Serialization**: If `seg` is non-empty, has no leading/trailing whitespace, and contains no `$`, emits `$<seg>$`; otherwise escapes via `escape_inline_text`.
- **Escaping**: `parse_inline` recognizes `\$`. `escape_inline_text` escapes `$` whenever the block has `>= 2` `$` chars, has any `MATH` span, or `$` is adjacent to `$` (keeping isolated `"It costs $5."` unescaped while making `"$5" + *x$*` 100% collision-free!).
- Live trigger: `$expr$` on closing `$` (no outer whitespace, not in URL token, not in exclusive marks).

### 6. Emoji Shortcodes (`:smile:`)
- Static sorted `EMOJI_TABLE` (~120+ standard GitHub/GFM shortcodes), `O(log K)` lookup, 33-byte bounded lookahead.
- Atomic `InlineEmoji { shortcode, range }` with visible Unicode glyph in `block.text`.
- **Escaping**: `escape_inline_text` escapes `:` when `s[i..]` matches a known `:shortcode:` OR when `s[i+1..]` (to segment end) matches a known shortcode in `EMOJI_TABLE` (preventing `":smile"` + `InlineEmoji("heart")` adjacency collision while keeping `"Time: 12:30"` unescaped!).
- Live trigger: closing `:` completing a known `:shortcode:` → atomic `InlineEmoji` (1-step Undo reverts).
