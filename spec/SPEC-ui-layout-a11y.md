# Spec: `ui-layout-a11y` — V1 (Rev 2)

## Objective
Render and support full keyboard/pointer interaction, local image symlink/reparse security, and WCAG/APCA/Oklab accessibility across all 28 themes in `scratchpad-app` and `scratchpad-platform` for every Section 5 Markdown construct.

## Visual, Layout & Interaction Contracts

### 1. Typography & Block Visuals (`runs.rs`, `paint.rs`)
- **Headings H4–H6**: `H4` `1.00×` heading weight, `H5` `0.93×` heading weight, `H6` `0.86×` heading weight (`theme.text_muted`); placeholders `"Heading 4"`..`"Heading 6"`; shortcuts `Mod+Alt+4..6` in `keymap.rs`.
- **Nested Blockquotes**: `depth` vertical `theme.quote_bar` bars (3 px wide, 12 px pitch), `left_gutter = depth * 12.0 + 3.0`.
- **Admonitions / Callouts**: rounded `theme.surface_elevated` card, 3 px left bar using semantic theme tokens (`Note` → `link_color`, `Tip` → `accent`, `Important` → `syntax.keyword`, `Warning` → `syntax.number`, `Caution` → `error_text`), uppercase label header above first block of run.
- **FootnoteCont**: `left_gutter = 28.0` aligned under `FootnoteDef` + subtle `theme.border_idle` guide.
- **MathBlock / HtmlBlock**: rounded `theme.code_bg` card with `"math"` / `"html"` top-right badge; `MathBlock` monospace italic, `HtmlBlock` `theme.text_muted` monospace (strictly inert).
- **LinkRefDef**: `[label]` muted gutter badge + `theme.link_color` destination text.
- **Hard Line Break**: `bottom_margin = 0.0` + subtle muted `↵` indicator at end of line.
- **GFM Table (`TableRow`)**: equal-width columns in `content_width` with `theme.border_idle` borders, `theme.surface_elevated` header background + bold header weight, per-cell `TextAlign`, and per-cell `WrappedLineLayout` in `LaidOutBlock` mapped 1-to-1 to `block.text` byte offsets for caret, selection, and pointer hit-testing.

### 2. Inline Visuals (3-Pass Paint)
- **Pass 1**: `CODE`, `MATH`, `RAW_HTML` paint `theme.code_bg`; `HIGHLIGHT` paints `theme.highlight_bg`; `InlineImage` paints `theme.surface_elevated` pill. All strictly BEFORE `selection_bg`.
- **Pass 3**: `MATH` (`mono_font` + italic), `RAW_HTML` (`mono_font` + `text_muted`), `InlineImage` (styled chip; remote `https://`/`http://` images NEVER trigger network fetches; `Mod+Click` opens remote image URL via `open_external_url`).

### 3. Security: Local Image Path Guard (`scratchpad-platform`)
- Images render as styled chips (zero network fetch, zero untrusted raster decoding).
- `scratchpad_platform::validate_safe_local_image_path(base_dir: &Path, rel_path: &str) -> Result<PathBuf, PlatformError>` provides the OS-level containment + symlink/reparse-point guard: rejects traversal, `FILE_ATTRIBUTE_REPARSE_POINT` / symlinks on every path component, and paths escaping `base_dir`.

### 4. Accessibility & 28-Theme Contrast Guarantees (`theme.rs`)
- Automated tests across all 28 themes verify WCAG AA/AAA (`>= 4.5:1` / `>= 12:1` / `>= 15:1` High Contrast), APCA `|Lc| >= 45`, and Oklab deuteranopia/protanopia separation for callout semantic colors, table header surfaces, and math/HTML code surfaces.
