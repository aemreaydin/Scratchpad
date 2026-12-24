# Scratchpad Logo & Cross-Platform Icon Research

Primary-source engineering and design research informing Scratchpad's application logo, macOS/Windows/Linux app icons, and system tray iconography.

---

## 1. Platform Iconography Specifications

### macOS App Icons & Menu Bar Extras (Apple HIG)
- **Master canvas & squircle grid:** macOS app icons use a `1024 × 1024 px` master canvas with a continuous superellipse (squircle) safe zone (~`824 × 824 px` optical body on legacy/universal `.icns`, full-bleed layered foreground/background in modern Apple icon templates) so system masking, drop shadows, and specular rims align consistently with native apps.
  - *Sources:* [Apple Human Interface Guidelines — App Icons](https://developer.apple.com/design/human-interface-guidelines/app-icons) · [Bjango — macOS Icon Guidelines](https://bjango.com/articles/macexternaldisplays/)
- **Lighting & surface layering:** Modern macOS iconography relies on consistent top-down / subtle upper-left studio lighting, crisp subtle top rim highlights (`1px` specular bevel), realistic downward cast shadows, and physical material separation between the base plate and elevated foreground glyph.
  - *Sources:* [Apple HIG — App Icons](https://developer.apple.com/design/human-interface-guidelines/app-icons) · [Raycast Icon Design Breakdown](https://www.raycast.com)
- **Menu bar extra (`NSStatusItem`) template icons:**
  - The macOS menu bar is `24 pt` tall (with a `22–24 pt` active vertical band).
  - Status bar icons should target **`16–18 pt`** optical glyph bounds (`18×18 px` @1x, `36×36 px` @2x, `54×54 px` @3x) so visual weight matches native SF Symbols (Wi-Fi, Control Center, Battery).
  - Always deliver as **monochrome template images** (`NSImage.setTemplate(true)`) using pure black (`#000000`) + alpha transparency; AppKit automatically recolors them for light/dark menu bars, wallpaper translucency, and active highlight states.
  - *Sources:* [Apple HIG — Menu Bar](https://developer.apple.com/design/human-interface-guidelines/the-menu-bar) · [Bjango — macOS Menu Bar Icon Design](https://bjango.com/articles/menubaricons/)

### Windows 11 App Icons & System Tray (Microsoft Learn / Fluent)
- **Master grid & corner geometry:** Fluent app icons are balanced on a `48 × 48 px` conceptual grid with approachable corner rounding (`2 px` radius at `48 px`, scaled proportionally) and simplified, high-contrast metaphors free of small clutter.
  - *Sources:* [Microsoft Learn — Iconography in Windows 11](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-design)
- **Multi-resolution `.ico` payload:** Win32 `.ico` assets must include explicit frames for **`16, 20, 24, 32, 48, 64, and 256 px`** so Windows selects exact DPI matches (`100%`–`400%` scale) rather than blurry runtime downscaling.
  - *Sources:* [Microsoft Learn — Construct Your App's Icon](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-construction)
- **Notification area (system tray):**
  - Primary footprint is **`16 × 16 px`** at 100% scale (`20 px` at 125%, `24 px` at 150%, `32 px` at 200%).
  - Strip complex gradients and micro-detail; favor flat, crisp silhouettes with strong contrast against both **Windows 11 Dark (`#202020`)** and **Light (`#F3F3F3`)** taskbars (either Fluent theme-aware monochrome icons switching via `SystemUsesLightTheme`, or high-contrast mini-badges).
  - *Sources:* [Microsoft Learn — App Icon Construction](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-construction)

### Linux App Icons & Status Notifier Items (Freedesktop / GNOME / KDE)
- **`hicolor` fallback hierarchy:** Third-party Linux apps install full-color launcher icons into `/usr/share/icons/hicolor/` (`scalable/apps/com.scratchpad.app.svg` plus `16, 24, 32, 48, 64, 128, 256, 512 px` PNGs) so every desktop theme falls back gracefully.
  - *Sources:* [Freedesktop.org — Icon Theme Specification](https://specifications.freedesktop.org/icon-theme-spec/latest/) · [Freedesktop.org — Icon Naming Specification](https://specifications.freedesktop.org/icon-naming-spec/latest/)
- **Symbolic tray icons (`-symbolic.svg`):** StatusNotifierItem / AppIndicator shells (GNOME, KDE Plasma, Waybar) expect monochrome, pixel-grid-aligned `16×16` or `22×22` `-symbolic.svg` assets (using neutral foreground fills such as `#2E3436` / `currentColor`) so the desktop shell dynamically recolors the tray icon to match panel light/dark themes.
  - *Sources:* [GNOME HIG — Icons & Artwork](https://developer.gnome.org/hig/guidelines/app-icons.html) · [GNOME HIG — UI Icons (Symbolic)](https://developer.gnome.org/hig/guidelines/ui-icons.html)

---

## 2. Minimal Monogram & Ribbon-Icon Craft Principles

1. **Silhouette-first discipline (16 px test):** Because Scratchpad is a tray-first app (`LSUIElement = true` on macOS, tray-resident on Windows & Linux), the mark must remain unmistakable as a pure 1-bit monochrome silhouette at `16 × 16 px` before any lighting or material finish is added.
2. **Optical balance over mathematical centering:** Asymmetric marks like an `S` ribbon must be optically balanced within the squircle (~50–58% glyph footprint) so visual mass feels dead-center rather than geometrically skewed.
3. **Avoid pure `#000000` flat slabs:** Use deep, slightly cool-tinted charcoal/obsidian plates (`#14161D`–`#1D202B`) paired with a subtle radial backlit aura behind the foreground mark so the icon reads as a precision physical surface (anodized aluminum / smoked glass) rather than a flat void.
4. **Physical fold & lighting continuity:** Folded-ribbon marks read as refined only when overlap planes obey a single light source—brighter upper-left planes, clean fold creases, subtle cast ambient occlusion shadows where one plane overlaps another, and thin specular edge rims (`rgba(255,255,255,0.18–0.32)`).
   - *Sources:* [Bjango — App Icon Design Craft](https://bjango.com/articles/appicons/) · [Raycast Design Language](https://www.raycast.com)

---

## 3. Root Cause & Elimination of Dark-Background Gradient Banding

### Why "Leveled" Banding Occurs
When a subtle dark gradient (e.g., `#262934` → `#101218`, only ~22 discrete 8-bit luminance steps) spans ~`824 px` inside an SVG rendered directly to 8-bit sRGB PNG without dithering (the default behavior of `resvg` and many SVG rasterizers), each integer RGB step stretches ~`35–40 px` wide—producing visible stair-step stripes ("color banding" / "leveled gradients").
- *Sources:* [Bjango — Gradients & Banding](https://bjango.com/articles/gradients/)

### Production Anti-Banding Pipeline for Scratchpad
1. **16-bit HDRI background synthesis:** Render smooth studio background gradients and radial ambient glows in **16-bit floating-point precision (`ImageMagick Q16-HDRI`)**.
2. **Sub-pixel dithering on 16 → 8 bit export:** Apply controlled microscopic error-diffusion / sub-pixel noise dithering (~`0.35–0.45%` uniform/Gaussian micro-dither prior to 8-bit quantization) so dark charcoal, obsidian, and cobalt plates render velvety smooth with zero visible bands at any zoom level.
3. **Clean foreground compositing:** Render crisp anti-aliased vector foreground marks, specular rims, and soft drop shadows via `resvg` at `2×` (`2048 px` supersampled down to `1024 px` / `512 px`) and composite cleanly over the 16-bit dithered studio plate.
4. **Pure SVG fallback hygiene:** For standalone `.svg` exports (such as Linux `hicolor/scalable`), avoid narrow-range diagonal linear gradients across dark backgrounds; favor clean radial studio lighting and wider perceptual smoothness so even non-dithering SVG viewers avoid harsh horizontal/diagonal steps.
