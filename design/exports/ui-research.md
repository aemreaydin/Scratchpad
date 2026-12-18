# Scratchpad UI/UX Research Notes (Mobbin Evidence)

## Ground-Truth Sources Inspected

| App | Type | Screen / Flow | URL | Concrete Design Takeaway |
|---|---|---|---|---|
| **Linear** | Web | Preferences (General / Interface & Theme) | `https://mobbin.com/screens/d4e47b31-9152-40c7-a400-c6725e8de647` | Left navigation rail (~192 px) with subtle vertical divider, grouped rounded control cards with 1 px internal row hairlines, 13 px title + muted 1-line helper description on the left, right-aligned dropdown/toggle controls. |
| **Linear** | Web | Preferences (Theme preview chips) | `https://mobbin.com/screens/aa0b9e71-c5a0-4245-b30a-ee5059de6235` | Compact inline theme preview chips showing real background/text swatch contrast (`Aa Light`, `Aa Dark`) beside the label. |
| **Mistral AI** | Web | Dark Preferences modal | `https://mobbin.com/screens/64bf084d-2124-4ee5-9031-ec4788ca98e3` | Dark two-pane settings density: quiet left rail, elevated surface cards slightly brighter than canvas, generous padding, compact header. |
| **Clerk** | Web | Dark Account Preferences modal | `https://mobbin.com/screens/39f486d4-654a-42a5-9309-304887200205` | Clean key-value horizontal alignment and crisp hairline separation with minimal chrome. |
| **Sketch** | Web | Appearance / Theme picker | `https://mobbin.com/screens/2f0884bb-6412-472a-bc7d-bffef32bbe29` | Side-by-side miniature wireframe theme preview cards with active accent border/indicator. Adopted directly for Dark / Light / Paper / High Contrast swatches. |
| **Obsidian** | iOS | Markdown note editor & checklist | `https://mobbin.com/screens/feb7584c-e395-47a0-a4f2-f8fcbc47036c` | Clear heading scale jump, filled accent checkbox with muted strikethrough text when checked, comfortable ~1.5×–1.57× body leading, no heavy chrome in quick capture. |
| **Obsidian** | iOS | Dark quick note / search | `https://mobbin.com/screens/cd914b15-1e5c-4100-95ba-e2c1904c2eec` | Quiet charcoal canvas, crisp high-contrast body text, compact rounded input pill for transient search. |
| **Revolut** | iOS | Add note | `https://mobbin.com/screens/9b283275-f85f-4011-8290-3ec4ee844d39` | Understated character counter (`0/64`) positioned cleanly at bottom-right away from the typing line. |
| **Perplexity** | Web (Flow) | Changing answer font | `https://mobbin.com/flows/9bb26cc6-b210-4264-92a7-a2814eacf7ee` | Immediate live application on font choice without a modal Save/Apply button. |
| **Obvious** | Web (Flow) | Updating reading preferences | `https://mobbin.com/flows/59355c5f-4ca2-4fff-afd6-1810d74a296a` | Instant theme/typography feedback paired directly with readable preview text. |

*(Note: Raycast and Tot are not present in Mobbin's catalog; patterns were grounded solely in the fetched references above and the competitive audit in `docs/architecture-and-reviews.md`.)*

## Exported FigCraft Artifacts

- Source file: [`design/scratchpad.figcraft`](../scratchpad.figcraft)
- Logo SVG: [`logo.svg`](./logo.svg) · Multi-size ICO: [`scratchpad.ico`](./scratchpad.ico) · DPI strip: [`taskbar-dpi-strip.png`](./taskbar-dpi-strip.png)
- Artboards: [`01-Logo.png`](./01-Logo.png) · [`02-Main-Scratchpad.png`](./02-Main-Scratchpad.png) · [`03-Settings-Window.png`](./03-Settings-Window.png)
