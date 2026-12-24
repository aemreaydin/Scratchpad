#!/usr/bin/env python3
"""Generate production Scratchpad Ceramic Tri-Fold logo and cross-platform tray assets.

Outputs:
  - Master SVG: crates/scratchpad-app/assets/scratchpad.svg (+ design/exports/logo.svg)
  - macOS App Icon: crates/scratchpad-app/assets/scratchpad.icns (via iconutil, 16..1024px)
  - macOS Menu Bar Template: crates/scratchpad-platform/assets/macos-tray-template@{1x,2x,3x}.png
                             (+ mirrors in crates/scratchpad-app/assets/tray/)
  - Windows App Icon: crates/scratchpad-app/assets/scratchpad.ico (16,20,24,32,48,64,256px)
  - Windows Fluent Tray Icons: crates/scratchpad-app/assets/tray/windows-tray-{dark,light}.ico
  - Linux hicolor App Icons: crates/scratchpad-app/assets/linux/hicolor/{scalable,16..512}/apps/com.scratchpad.app.{svg,png}
  - Linux Symbolic Tray Icons: crates/scratchpad-app/assets/tray/scratchpad-tray-symbolic.svg
                               (+ linux-tray-{dark,light}-{16,22,24,32,44}.png)
  - Refreshed Design Exports: design/exports/{01-Logo.png,logo-256.png,taskbar-dpi-strip.png,scratchpad.ico}

Requires: resvg and ImageMagick (`magick`).
"""

from __future__ import annotations

import base64
import math
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
APP_ASSETS = REPO_ROOT / "crates" / "scratchpad-app" / "assets"
PLATFORM_ASSETS = REPO_ROOT / "crates" / "scratchpad-platform" / "assets"
TRAY_DIR = APP_ASSETS / "tray"
LINUX_HICOLOR = APP_ASSETS / "linux" / "hicolor"
DESIGN_EXPORTS = REPO_ROOT / "design" / "exports"


def superellipse_path(cx: float, cy: float, rx: float, ry: float, n: float = 5.0, steps: int = 200) -> str:
    pts = []
    for i in range(steps):
        t = 2.0 * math.pi * i / steps
        ct = math.cos(t)
        st = math.sin(t)
        x = cx + rx * (abs(ct) ** (2.0 / n)) * (1.0 if ct >= 0 else -1.0)
        y = cy + ry * (abs(st) ** (2.0 / n)) * (1.0 if st >= 0 else -1.0)
        pts.append((x, y))
    cmds = [f"M {pts[0][0]:.2f} {pts[0][1]:.2f}"]
    for x, y in pts[1:]:
        cmds.append(f"L {x:.2f} {y:.2f}")
    cmds.append("Z")
    return " ".join(cmds)


# macOS HIG: 824x824 squircle inside 1024x1024 canvas (100px safe margin for native dock/Finder alignment)
MAC_SQUIRCLE = superellipse_path(512, 512, 412, 412, n=5.0, steps=200)
MAC_SQUIRCLE_INNER = superellipse_path(512, 512, 409.5, 409.5, n=5.0, steps=200)

# Windows / Linux optical grid: ~91% canvas fill (936x936 squircle inside 1024x1024)
FLAT_SQUIRCLE = superellipse_path(512, 512, 468, 468, n=4.6, steps=200)
FLAT_SQUIRCLE_INNER = superellipse_path(512, 512, 465, 465, n=4.6, steps=200)

# Master Ceramic Tri-Fold S ribbon (1024 coordinate space)
MASTER_S_1024 = (
    "M 340 382 "
    "C 340 314 390 272 466 272 "
    "L 648 272 "
    "C 671 272 684 291 672 311 "
    "L 636 372 "
    "C 626 388 610 396 590 396 "
    "L 458 396 "
    "C 428 396 414 409 414 429 "
    "C 414 447 428 458 458 467 "
    "L 598 509 "
    "C 658 527 684 568 684 642 "
    "C 684 710 634 752 558 752 "
    "L 376 752 "
    "C 353 752 340 733 352 713 "
    "L 388 652 "
    "C 398 636 414 628 434 628 "
    "L 566 628 "
    "C 596 628 610 615 610 595 "
    "C 610 577 596 566 566 557 "
    "L 426 515 "
    "C 366 497 340 456 340 382 Z"
)

# Dedicated 24x24 optical grid for monochrome system tray silhouettes
# Slightly wider fold slits (1.55 units) so both cuts remain unmistakably crisp at 16x16px and 18x18pt!
MASTER_S_24 = (
    "M 5.4 7.4 "
    "C 5.4 4.8 7.4 3.2 10.4 3.2 "
    "L 18.2 3.2 "
    "C 19.1 3.2 19.6 4.0 19.1 4.8 "
    "L 17.6 7.2 "
    "C 17.2 7.8 16.6 8.1 15.8 8.1 "
    "L 10.3 8.1 "
    "C 9.2 8.1 8.7 8.5 8.7 9.2 "
    "C 8.7 9.8 9.2 10.2 10.3 10.6 "
    "L 15.2 12.1 "
    "C 17.5 12.8 18.6 14.4 18.6 16.6 "
    "C 18.6 19.2 16.6 20.8 13.6 20.8 "
    "L 5.8 20.8 "
    "C 4.9 20.8 4.4 20.0 4.9 19.2 "
    "L 6.4 16.8 "
    "C 6.8 16.2 7.4 15.9 8.2 15.9 "
    "L 13.7 15.9 "
    "C 14.8 15.9 15.3 15.5 15.3 14.8 "
    "C 15.3 14.2 14.8 13.8 13.7 13.4 "
    "L 8.8 11.9 "
    "C 6.5 11.2 5.4 9.6 5.4 7.4 Z"
)


def run(cmd: list[str]) -> None:
    subprocess.run(cmd, check=True)


def standalone_master_svg(full_bleed: bool = False, contrast_border: bool = False) -> str:
    """Self-contained Ceramic Tri-Fold SVG suitable for scalable app icons, docs, and Linux hicolor."""
    sq = FLAT_SQUIRCLE if full_bleed else MAC_SQUIRCLE
    sq_in = FLAT_SQUIRCLE_INNER if full_bleed else MAC_SQUIRCLE_INNER
    scale_g = 'transform="translate(512,512) scale(1.12) translate(-512,-512)"' if full_bleed else ""
    border_el = (
        f'<path d="{sq_in}" fill="none" stroke="#181A24" stroke-opacity="0.18" stroke-width="10"/>'
        if contrast_border
        else f'<path d="{sq_in}" fill="none" stroke="url(#ceramicRim)" stroke-width="3.5"/>'
    )
    shadow_block = (
        ""
        if full_bleed
        else """<filter id="tileShadow" x="-16%" y="-14%" width="132%" height="138%">
      <feDropShadow dx="0" dy="20" stdDeviation="22" flood-color="#000000" flood-opacity="0.28"/>
      <feDropShadow dx="0" dy="4" stdDeviation="6" flood-color="#000000" flood-opacity="0.16"/>
    </filter>"""
    )
    tile_wrap_open = "" if full_bleed else '<g filter="url(#tileShadow)">'
    tile_wrap_close = "" if full_bleed else "</g>"

    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    {shadow_block}
    <linearGradient id="ceramicPlate" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FCFBF8"/>
      <stop offset="55%" stop-color="#F2EFE8"/>
      <stop offset="100%" stop-color="#E6E2D9"/>
    </linearGradient>
    <radialGradient id="ceramicDome" cx="50%" cy="16%" r="64%">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.55"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="ceramicRim" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.96"/>
      <stop offset="45%" stop-color="#FFFFFF" stop-opacity="0.35"/>
      <stop offset="100%" stop-color="#000000" stop-opacity="0.11"/>
    </linearGradient>
    <linearGradient id="cobaltBridge" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#7094FF"/>
      <stop offset="50%" stop-color="#4A6CF6"/>
      <stop offset="100%" stop-color="#3453D8"/>
    </linearGradient>
    <filter id="markDrop" filterUnits="userSpaceOnUse" x="100" y="100" width="824" height="824">
      <feDropShadow dx="0" dy="16" stdDeviation="18" flood-color="#191B24" flood-opacity="0.22"/>
      <feDropShadow dx="0" dy="4" stdDeviation="5" flood-color="#191B24" flood-opacity="0.14"/>
    </filter>
    <clipPath id="sqClip">
      <path d="{sq}"/>
    </clipPath>
    <clipPath id="triTop">
      <polygon points="0,0 1024,0 1024,404 464,404 344,564 0,564"/>
    </clipPath>
    <clipPath id="triMid">
      <polygon points="485,420 659,444 539,604 365,580"/>
    </clipPath>
    <clipPath id="triBot">
      <polygon points="680,460 1024,460 1024,1024 0,1024 0,620 560,620"/>
    </clipPath>
  </defs>
  {tile_wrap_open}
    <path d="{sq}" fill="url(#ceramicPlate)"/>
  {tile_wrap_close}
  <g clip-path="url(#sqClip)">
    <path d="{sq}" fill="url(#ceramicDome)"/>
    <g filter="url(#markDrop)" {scale_g}>
      <path d="{MASTER_S_1024}" fill="#1E202B" clip-path="url(#triTop)"/>
      <path d="{MASTER_S_1024}" fill="url(#cobaltBridge)" clip-path="url(#triMid)"/>
      <path d="{MASTER_S_1024}" fill="#191B24" clip-path="url(#triBot)"/>
    </g>
  </g>
  {border_el}
</svg>
"""


def fg_only_svg(full_bleed: bool = False, contrast_stroke_px: float = 0.0) -> str:
    """Foreground mark + specular rim only (for compositing over 16-bit HDRI dithered ceramic plate)."""
    sq = FLAT_SQUIRCLE if full_bleed else MAC_SQUIRCLE
    sq_in = FLAT_SQUIRCLE_INNER if full_bleed else MAC_SQUIRCLE_INNER
    scale_g = 'transform="translate(512,512) scale(1.12) translate(-512,-512)"' if full_bleed else ""
    extra_border = (
        f'<path d="{sq_in}" fill="none" stroke="#181A24" stroke-opacity="0.22" stroke-width="{contrast_stroke_px:.1f}"/>'
        if contrast_stroke_px > 0
        else ""
    )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <linearGradient id="ceramicRim" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.96"/>
      <stop offset="45%" stop-color="#FFFFFF" stop-opacity="0.35"/>
      <stop offset="100%" stop-color="#000000" stop-opacity="0.11"/>
    </linearGradient>
    <linearGradient id="cobaltBridge" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#7094FF"/>
      <stop offset="50%" stop-color="#4A6CF6"/>
      <stop offset="100%" stop-color="#3453D8"/>
    </linearGradient>
    <filter id="markDrop" filterUnits="userSpaceOnUse" x="100" y="100" width="824" height="824">
      <feDropShadow dx="0" dy="16" stdDeviation="18" flood-color="#191B24" flood-opacity="0.22"/>
      <feDropShadow dx="0" dy="4" stdDeviation="5" flood-color="#191B24" flood-opacity="0.14"/>
    </filter>
    <clipPath id="sqClip">
      <path d="{sq}"/>
    </clipPath>
    <clipPath id="triTop">
      <polygon points="0,0 1024,0 1024,404 464,404 344,564 0,564"/>
    </clipPath>
    <clipPath id="triMid">
      <polygon points="485,420 659,444 539,604 365,580"/>
    </clipPath>
    <clipPath id="triBot">
      <polygon points="680,460 1024,460 1024,1024 0,1024 0,620 560,620"/>
    </clipPath>
  </defs>
  <g clip-path="url(#sqClip)">
    <g filter="url(#markDrop)" {scale_g}>
      <path d="{MASTER_S_1024}" fill="#1E202B" clip-path="url(#triTop)"/>
      <path d="{MASTER_S_1024}" fill="url(#cobaltBridge)" clip-path="url(#triMid)"/>
      <path d="{MASTER_S_1024}" fill="#191B24" clip-path="url(#triBot)"/>
    </g>
  </g>
  <path d="{sq_in}" fill="none" stroke="url(#ceramicRim)" stroke-width="3.5"/>
  {extra_border}
</svg>
"""


def tray_svg(color: str = "#000000", symbolic: bool = False) -> str:
    """Monochrome Magnetic Tri-Fold system tray silhouette (crisp even at 16px / 18pt)."""
    if symbolic:
        # Standard GNOME/KDE Freedesktop 16x16 symbolic icon with ColorScheme-Text CSS support
        return f"""<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24">
  <style type="text/css">
    .ColorScheme-Text {{ color: #2e3436; }}
  </style>
  <defs>
    <mask id="triMask">
      <rect width="24" height="24" fill="#FFFFFF"/>
      <polygon points="9.9,8.2 11.4,9.2 7.5,14.4 6.0,13.4" fill="#000000"/>
      <polygon points="16.5,9.6 18.0,10.6 14.1,15.8 12.6,14.8" fill="#000000"/>
    </mask>
  </defs>
  <path class="ColorScheme-Text" d="{MASTER_S_24}" fill="currentColor" style="fill:#2e3436" mask="url(#triMask)"/>
</svg>
"""
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
  <defs>
    <mask id="triMask">
      <rect width="24" height="24" fill="#FFFFFF"/>
      <polygon points="9.9,8.2 11.4,9.2 7.5,14.4 6.0,13.4" fill="#000000"/>
      <polygon points="16.5,9.6 18.0,10.6 14.1,15.8 12.6,14.8" fill="#000000"/>
    </mask>
  </defs>
  <path d="{MASTER_S_24}" fill="{color}" mask="url(#triMask)"/>
</svg>
"""


def render_ceramic_1024(tmp: Path, out_png: Path, full_bleed: bool = False, contrast_stroke_px: float = 0.0) -> None:
    """Render 1024x1024 Ceramic Tri-Fold using 16-bit HDRI dithered ceramic plate + crisp vector foreground."""
    sq = FLAT_SQUIRCLE if full_bleed else MAC_SQUIRCLE
    tag = f"{'flat' if full_bleed else 'mac'}_{int(contrast_stroke_px)}"
    mask_svg = tmp / f"mask_{tag}.svg"
    mask_png = tmp / f"mask_{tag}.png"
    plate_png = tmp / f"plate_{tag}.png"
    fg_svg_path = tmp / f"fg_{tag}.svg"
    fg_png = tmp / f"fg_{tag}.png"

    mask_svg.write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024"><path d="{sq}" fill="#FFFFFF"/></svg>',
        encoding="utf-8",
    )
    run(["resvg", "-w", "1024", "-h", "1024", str(mask_svg), str(mask_png)])

    # 16-bit HDRI warm ceramic gradient + subtle top dome sheen + 0.10% invisible micro-dither
    run([
        "magick",
        "-depth", "16",
        "-size", "512x512",
        "gradient:#FCFBF8-#E6E2D9",
        "(",
        "-size", "512x512",
        "-define", "gradient:center=256,70",
        "-define", "gradient:radii=320,260",
        "radial-gradient:#FFFFFF-#000000",
        "-evaluate", "Multiply", "0.0800",
        ")",
        "-compose", "Screen", "-composite",
        "-resize", "1024x1024",
        "-attenuate", "0.10",
        "+noise", "Gaussian",
        str(mask_png),
        "-alpha", "off",
        "-compose", "CopyOpacity", "-composite",
        "-depth", "8",
        str(plate_png),
    ])

    fg_svg_path.write_text(fg_only_svg(full_bleed=full_bleed, contrast_stroke_px=contrast_stroke_px), encoding="utf-8")
    run(["resvg", "-w", "1024", "-h", "1024", str(fg_svg_path), str(fg_png)])

    if full_bleed:
        run([
            "magick",
            str(plate_png),
            str(fg_png), "-compose", "Over", "-composite",
            "-depth", "8",
            f"PNG32:{out_png}",
        ])
    else:
        shadow_svg = tmp / "mac_shadow.svg"
        shadow_png = tmp / "mac_shadow.png"
        shadow_svg.write_text(
            f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">'
            f'<defs><filter id="ts" x="-16%" y="-14%" width="132%" height="138%">'
            f'<feDropShadow dx="0" dy="22" stdDeviation="24" flood-color="#000000" flood-opacity="0.32"/>'
            f'<feDropShadow dx="0" dy="5" stdDeviation="7" flood-color="#000000" flood-opacity="0.20"/>'
            f'</filter></defs><g filter="url(#ts)"><path d="{MAC_SQUIRCLE}" fill="#000000"/></g></svg>',
            encoding="utf-8",
        )
        run(["resvg", "-w", "1024", "-h", "1024", str(shadow_svg), str(shadow_png)])
        run([
            "magick",
            str(shadow_png),
            str(plate_png), "-compose", "Over", "-composite",
            str(fg_png), "-compose", "Over", "-composite",
            "-depth", "8",
            f"PNG32:{out_png}",
        ])


def write_icns(png_by_size: dict[int, Path], out_icns: Path) -> None:
    """Write a standards-compliant Apple ICNS bundle with all 10 macOS 12+ PNG chunks."""
    # Apple ICNS OSType -> pixel size mapping (standard + @2x Retina slots)
    chunk_spec = [
        (b"icp4", 16),   # 16x16 @1x
        (b"ic11", 32),   # 16x16 @2x
        (b"icp5", 32),   # 32x32 @1x
        (b"ic12", 64),   # 32x32 @2x
        (b"ic07", 128),  # 128x128 @1x
        (b"ic13", 256),  # 128x128 @2x
        (b"ic08", 256),  # 256x256 @1x
        (b"ic14", 512),  # 256x256 @2x
        (b"ic09", 512),  # 512x512 @1x
        (b"ic10", 1024), # 512x512 @2x
    ]
    payload = bytearray()
    for tag, sz in chunk_spec:
        png_bytes = png_by_size[sz].read_bytes()
        assert png_bytes.startswith(b"\x89PNG\r\n\x1a\n"), f"Expected PNG for {sz}px"
        payload += struct.pack(">4sI", tag, 8 + len(png_bytes))
        payload += png_bytes
    header = struct.pack(">4sI", b"icns", 8 + len(payload))
    out_icns.write_bytes(bytes(header) + bytes(payload))


def verify_icns(icns_path: Path) -> None:
    data = icns_path.read_bytes()
    magic, total = struct.unpack_from(">4sI", data, 0)
    assert magic == b"icns" and total == len(data), f"Invalid ICNS header in {icns_path}"
    tags = []
    off = 8
    while off < len(data):
        tag, sz = struct.unpack_from(">4sI", data, off)
        assert sz >= 16 and off + sz <= len(data), f"Truncated ICNS chunk {tag!r}"
        assert data[off + 8 : off + 16] == b"\x89PNG\r\n\x1a\n", f"Non-PNG payload in {tag!r}"
        tags.append(tag.decode("ascii"))
        off += sz
    assert set(tags) == {"icp4", "ic11", "icp5", "ic12", "ic07", "ic13", "ic08", "ic14", "ic09", "ic10"}, (
        f"Unexpected ICNS chunks: {tags}"
    )


def write_png_ico(frames: list[tuple[int, Path]], out_ico: Path) -> None:
    """Pack explicit multi-size PNG-encoded 32-bit RGBA frames into a standards-compliant Win32 ICO file.
    Windows Vista+ (including Windows 10/11 Shell_NotifyIconW, Explorer, NSIS, and LoadImageW) natively
    decodes PNG-compressed ICO entries with full 8-bit alpha at exact DPI sizes."""
    # Wait: NSIS MUI_ICON and older Win32 resource tools prefer DIB (BMP) for <= 64px and PNG for 256px!
    # ImageMagick writes standard BMP DIB + AND mask for <= 64px and PNG for 256px when given explicit PNG frames!
    cmd = ["magick"]
    for _, png in frames:
        cmd.append(str(png))
    cmd.append(str(out_ico))
    run(cmd)


def verify_ico(ico_path: Path, expected_sizes: list[int]) -> None:
    data = ico_path.read_bytes()
    reserved, icon_type, count = struct.unpack_from("<HHH", data, 0)
    assert reserved == 0 and icon_type == 1, f"Invalid ICO header in {ico_path}"
    sizes = []
    for i in range(count):
        w, h, _, _, _, bpp, _, _ = struct.unpack_from("<BBBBHHII", data, 6 + i * 16)
        w = 256 if w == 0 else w
        h = 256 if h == 0 else h
        assert w == h, f"Non-square ICO frame {w}x{h} in {ico_path}"
        sizes.append(w)
    assert sorted(sizes) == sorted(expected_sizes), (
        f"ICO sizes mismatch in {ico_path}: got {sizes}, expected {expected_sizes}"
    )


def data_uri(png_path: Path) -> str:
    return f"data:image/png;base64,{base64.b64encode(png_path.read_bytes()).decode('ascii')}"


def build_design_exports(tmp: Path, mac_1024: Path, win_frames: dict[int, Path]) -> None:
    """Refresh design/exports/01-Logo.png, logo-256.png, taskbar-dpi-strip.png, logo.svg, scratchpad.ico."""
    run(["magick", str(mac_1024), "-filter", "Lanczos", "-resize", "256x256", str(DESIGN_EXPORTS / "logo-256.png")])
    shutil.copy2(APP_ASSETS / "scratchpad.svg", DESIGN_EXPORTS / "logo.svg")
    shutil.copy2(APP_ASSETS / "scratchpad.ico", DESIGN_EXPORTS / "scratchpad.ico")

    # 1) Refreshed taskbar-dpi-strip.png (dark & light Windows 11 tray strips: Fluent mono + color ICO)
    strip_svg = tmp / "taskbar-dpi-strip.svg"
    c16, c20, c24, c32 = (data_uri(win_frames[s]) for s in (16, 20, 24, 32))
    md16 = data_uri(TRAY_DIR / "linux-tray-dark-16.png")
    md24 = data_uri(TRAY_DIR / "linux-tray-dark-24.png")
    ml16 = data_uri(TRAY_DIR / "linux-tray-light-16.png")
    ml24 = data_uri(TRAY_DIR / "linux-tray-light-24.png")

    strip_svg.write_text(
        f"""<svg xmlns="http://www.w3.org/2000/svg" width="560" height="176" viewBox="0 0 560 176">
  <rect width="560" height="176" fill="#121318"/>
  <rect x="16" y="16" width="528" height="66" rx="12" fill="#202020" stroke="#FFFFFF" stroke-opacity="0.08"/>
  <text x="32" y="36" fill="#9A9FA8" font-family="-apple-system, sans-serif" font-size="11">Windows 11 Dark (#202020) · Fluent Tray (16/24) + App ICO (16/20/24/32)</text>
  <image x="36" y="48" width="16" height="16" href="{md16}"/>
  <image x="72" y="44" width="24" height="24" href="{md24}"/>
  <line x1="120" y1="44" x2="120" y2="70" stroke="#FFFFFF" stroke-opacity="0.14"/>
  <image x="148" y="48" width="16" height="16" href="{c16}"/>
  <image x="206" y="46" width="20" height="20" href="{c20}"/>
  <image x="272" y="44" width="24" height="24" href="{c24}"/>
  <image x="348" y="40" width="32" height="32" href="{c32}"/>

  <rect x="16" y="94" width="528" height="66" rx="12" fill="#F3F3F3" stroke="#000000" stroke-opacity="0.08"/>
  <text x="32" y="114" fill="#5A606D" font-family="-apple-system, sans-serif" font-size="11">Windows 11 Light (#F3F3F3) · Fluent Tray (16/24) + App ICO (16/20/24/32)</text>
  <image x="36" y="126" width="16" height="16" href="{ml16}"/>
  <image x="72" y="122" width="24" height="24" href="{ml24}"/>
  <line x1="120" y1="122" x2="120" y2="148" stroke="#000000" stroke-opacity="0.12"/>
  <image x="148" y="126" width="16" height="16" href="{c16}"/>
  <image x="206" y="124" width="20" height="20" href="{c20}"/>
  <image x="272" y="122" width="24" height="24" href="{c24}"/>
  <image x="348" y="118" width="32" height="32" href="{c32}"/>
</svg>
""",
        encoding="utf-8",
    )
    run(["resvg", "-w", "560", "-h", "176", str(strip_svg), str(DESIGN_EXPORTS / "taskbar-dpi-strip.png")])

    # 2) Refreshed 01-Logo.png brand sheet
    logo_sheet_svg = tmp / "01-Logo.svg"
    hero_uri = data_uri(DESIGN_EXPORTS / "logo-256.png")
    mac_dark = data_uri(TRAY_DIR / "linux-tray-dark-32.png")
    mac_light = data_uri(TRAY_DIR / "linux-tray-light-32.png")
    logo_sheet_svg.write_text(
        f"""<svg xmlns="http://www.w3.org/2000/svg" width="840" height="520" viewBox="0 0 840 520">
  <rect width="840" height="520" fill="#111217"/>
  <text x="36" y="48" fill="#F5F7FC" font-family="-apple-system, BlinkMacSystemFont, 'SF Pro Display', sans-serif" font-size="24" font-weight="650">Scratchpad — Ceramic Tri-Fold Identity &amp; System Tray Pack</text>
  <text x="36" y="74" fill="#8E96AA" font-family="-apple-system, sans-serif" font-size="13">Warm Ceramic Alabaster (#FCFBF8→#E6E2D9) · Obsidian (#1E202B) · Brand Cobalt (#4A6CF6) · 16-bit Zero-Banding</text>

  <!-- Hero Icon Card -->
  <rect x="36" y="102" width="268" height="268" rx="22" fill="#181A22" stroke="#FFFFFF" stroke-opacity="0.08"/>
  <image x="58" y="124" width="224" height="224" href="{hero_uri}"/>

  <!-- Dark OS Tray Card -->
  <rect x="328" y="102" width="476" height="124" rx="18" fill="#1C1E26" stroke="#FFFFFF" stroke-opacity="0.08"/>
  <text x="352" y="132" fill="#98A0B3" font-family="-apple-system, sans-serif" font-size="12" font-weight="600">DARK BARS (macOS Template · Windows 11 Dark · Linux Symbolic)</text>
  <image x="356" y="156" width="16" height="16" href="{md16}"/>
  <text x="353" y="196" fill="#7D8599" font-family="ui-monospace, Menlo, monospace" font-size="10">16px</text>
  <image x="414" y="155" width="18" height="18" href="{mac_dark}"/>
  <text x="411" y="196" fill="#7D8599" font-family="ui-monospace, Menlo, monospace" font-size="10">18pt</text>
  <image x="476" y="153" width="22" height="22" href="{mac_dark}"/>
  <text x="475" y="196" fill="#7D8599" font-family="ui-monospace, Menlo, monospace" font-size="10">22px</text>
  <image x="542" y="152" width="24" height="24" href="{md24}"/>
  <text x="542" y="196" fill="#7D8599" font-family="ui-monospace, Menlo, monospace" font-size="10">24px</text>
  <line x1="604" y1="148" x2="604" y2="200" stroke="#FFFFFF" stroke-opacity="0.10"/>
  <image x="632" y="156" width="16" height="16" href="{c16}"/>
  <image x="676" y="152" width="24" height="24" href="{c24}"/>
  <image x="728" y="148" width="32" height="32" href="{c32}"/>
  <text x="632" y="196" fill="#7D8599" font-family="ui-monospace, Menlo, monospace" font-size="10">App ICO 16 · 24 · 32</text>

  <!-- Light OS Tray Card -->
  <rect x="328" y="246" width="476" height="124" rx="18" fill="#F2F3F6" stroke="#000000" stroke-opacity="0.08"/>
  <text x="352" y="276" fill="#545B6B" font-family="-apple-system, sans-serif" font-size="12" font-weight="600">LIGHT BARS (macOS Template · Windows 11 Light · Linux Adwaita)</text>
  <image x="356" y="300" width="16" height="16" href="{ml16}"/>
  <text x="353" y="340" fill="#646B7D" font-family="ui-monospace, Menlo, monospace" font-size="10">16px</text>
  <image x="414" y="299" width="18" height="18" href="{mac_light}"/>
  <text x="411" y="340" fill="#646B7D" font-family="ui-monospace, Menlo, monospace" font-size="10">18pt</text>
  <image x="476" y="297" width="22" height="22" href="{mac_light}"/>
  <text x="475" y="340" fill="#646B7D" font-family="ui-monospace, Menlo, monospace" font-size="10">22px</text>
  <image x="542" y="296" width="24" height="24" href="{ml24}"/>
  <text x="542" y="340" fill="#646B7D" font-family="ui-monospace, Menlo, monospace" font-size="10">24px</text>
  <line x1="604" y1="292" x2="604" y2="344" stroke="#000000" stroke-opacity="0.10"/>
  <image x="632" y="300" width="16" height="16" href="{c16}"/>
  <image x="676" y="296" width="24" height="24" href="{c24}"/>
  <image x="728" y="292" width="32" height="32" href="{c32}"/>
  <text x="632" y="340" fill="#646B7D" font-family="ui-monospace, Menlo, monospace" font-size="10">App ICO 16 · 24 · 32</text>

  <!-- Footer Spec -->
  <rect x="36" y="394" width="768" height="92" rx="16" fill="#161820" stroke="#FFFFFF" stroke-opacity="0.07"/>
  <text x="60" y="424" fill="#8C94A8" font-family="-apple-system, sans-serif" font-size="11" font-weight="600" letter-spacing="0.6">PRODUCTION ASSET PAYLOAD</text>
  <text x="60" y="448" fill="#E8ECF5" font-family="ui-monospace, Menlo, monospace" font-size="11.5">macOS: scratchpad.icns (16–1024px) + 18pt @1x/@2x/@3x NSImage template</text>
  <text x="60" y="468" fill="#9FB6FF" font-family="ui-monospace, Menlo, monospace" font-size="10.8">Windows: scratchpad.ico (16–256px) + Fluent Tray ICO (ID 2/3)  |  Linux: hicolor + -symbolic.svg</text>
</svg>
""",
        encoding="utf-8",
    )
    run(["resvg", "-w", "840", "-h", "520", str(logo_sheet_svg), str(DESIGN_EXPORTS / "01-Logo.png")])


def main() -> None:
    APP_ASSETS.mkdir(parents=True, exist_ok=True)
    PLATFORM_ASSETS.mkdir(parents=True, exist_ok=True)
    TRAY_DIR.mkdir(parents=True, exist_ok=True)
    DESIGN_EXPORTS.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(dir="/tmp", prefix="scratchpad-icons-") as tmp_str:
        tmp = Path(tmp_str)

        # 1. Master scalable SVGs
        (APP_ASSETS / "scratchpad.svg").write_text(standalone_master_svg(full_bleed=False), encoding="utf-8")

        # 2. Render 16-bit HDRI zero-banding masters:
        #    - mac_1024: Apple HIG 824/1024 squircle + soft ambient drop shadow
        #    - flat_1024: Windows/Linux 91% fill squircle (large sizes 48..512)
        #    - flat_small_1024: Windows/Linux 91% fill squircle + subtle contrast hairline (16..32px)
        mac_1024 = tmp / "mac_1024.png"
        flat_1024 = tmp / "flat_1024.png"
        flat_small_1024 = tmp / "flat_small_1024.png"

        render_ceramic_1024(tmp, mac_1024, full_bleed=False, contrast_stroke_px=0.0)
        render_ceramic_1024(tmp, flat_1024, full_bleed=True, contrast_stroke_px=0.0)
        render_ceramic_1024(tmp, flat_small_1024, full_bleed=True, contrast_stroke_px=24.0)

        # 3. macOS .icns (all 10 Apple HIG standard + Retina PNG chunks)
        mac_pngs: dict[int, Path] = {1024: mac_1024}
        for sz in (16, 32, 64, 128, 256, 512):
            dst = tmp / f"mac_{sz}.png"
            run(["magick", str(mac_1024), "-filter", "Lanczos", "-resize", f"{sz}x{sz}", "-strip", f"PNG32:{dst}"])
            mac_pngs[sz] = dst
        write_icns(mac_pngs, APP_ASSETS / "scratchpad.icns")
        verify_icns(APP_ASSETS / "scratchpad.icns")

        # 4. Windows multi-DPI App Icon (scratchpad.ico: 16, 20, 24, 32, 48, 64, 256px)
        win_sizes = [16, 20, 24, 32, 48, 64, 256]
        win_frames: dict[int, Path] = {}
        for sz in win_sizes:
            src = flat_small_1024 if sz <= 32 else flat_1024
            dst = tmp / f"win_app_{sz}.png"
            run(["magick", str(src), "-filter", "Lanczos", "-resize", f"{sz}x{sz}", f"PNG32:{dst}"])
            win_frames[sz] = dst
        write_png_ico([(sz, win_frames[sz]) for sz in win_sizes], APP_ASSETS / "scratchpad.ico")
        verify_ico(APP_ASSETS / "scratchpad.ico", win_sizes)

        # 5. Cross-platform System Tray SVGs & PNGs
        tray_black_svg = TRAY_DIR / "macos-tray-template.svg"
        tray_white_svg = tmp / "tray-white.svg"
        tray_obsidian_svg = tmp / "tray-obsidian.svg"
        tray_symbolic_svg = TRAY_DIR / "scratchpad-tray-symbolic.svg"

        tray_black_svg.write_text(tray_svg("#000000"), encoding="utf-8")
        tray_white_svg.write_text(tray_svg("#FFFFFF"), encoding="utf-8")
        tray_obsidian_svg.write_text(tray_svg("#181A22"), encoding="utf-8")
        tray_symbolic_svg.write_text(tray_svg("#2e3436", symbolic=True), encoding="utf-8")

        # macOS 18pt template PNGs (@1x=18px, @2x=36px, @3x=54px) in both scratchpad-platform & app assets
        for label, sz in (("1x", 18), ("2x", 36), ("3x", 54)):
            p_platform = PLATFORM_ASSETS / f"macos-tray-template@{label}.png"
            p_app = TRAY_DIR / f"macos-tray-template@{label}.png"
            run(["resvg", "-w", str(sz), "-h", str(sz), str(tray_black_svg), str(p_platform)])
            shutil.copy2(p_platform, p_app)

        # Windows 11 Fluent monochrome tray ICOs (Dark taskbar = white glyph, Light taskbar = obsidian glyph)
        win_tray_sizes = [16, 20, 24, 32, 48]
        for variant, svg_src in (("dark", tray_white_svg), ("light", tray_obsidian_svg)):
            frames = []
            for sz in win_tray_sizes:
                out_p = tmp / f"win_tray_{variant}_{sz}.png"
                run(["resvg", "-w", str(sz), "-h", str(sz), str(svg_src), str(out_p)])
                frames.append((sz, out_p))
            ico_out = TRAY_DIR / f"windows-tray-{variant}.ico"
            write_png_ico(frames, ico_out)
            verify_ico(ico_out, win_tray_sizes)

        # Linux StatusNotifierItem dark & light raster tray PNGs (16, 22, 24, 32, 44px)
        for variant, svg_src in (("dark", tray_white_svg), ("light", tray_obsidian_svg)):
            for sz in (16, 22, 24, 32, 44):
                run(["resvg", "-w", str(sz), "-h", str(sz), str(svg_src), str(TRAY_DIR / f"linux-tray-{variant}-{sz}.png")])

        # 6. Linux Freedesktop hicolor app icons (scalable SVG + 16..512px PNGs)
        scalable_dir = LINUX_HICOLOR / "scalable" / "apps"
        scalable_dir.mkdir(parents=True, exist_ok=True)
        (scalable_dir / "com.scratchpad.app.svg").write_text(
            standalone_master_svg(full_bleed=True, contrast_border=False),
            encoding="utf-8",
        )
        for sz in (16, 24, 32, 48, 64, 128, 256, 512):
            out_dir = LINUX_HICOLOR / f"{sz}x{sz}" / "apps"
            out_dir.mkdir(parents=True, exist_ok=True)
            src = flat_small_1024 if sz <= 32 else flat_1024
            run(["magick", str(src), "-filter", "Lanczos", "-resize", f"{sz}x{sz}", str(out_dir / "com.scratchpad.app.png")])

        # 7. Refreshed Design Exports
        build_design_exports(tmp, mac_1024, win_frames)

    print("All production Ceramic Tri-Fold assets generated and verified successfully.")


if __name__ == "__main__":
    main()
