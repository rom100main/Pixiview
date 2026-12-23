#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow", "resvg-py"]
# ///
"""Regenerate the checked-in application icons (`uv run scripts/generate-icons.py`)."""

from io import BytesIO
from pathlib import Path
import xml.etree.ElementTree as ET

from PIL import Image
import resvg_py

SIZE = 1024
TILE_MARGIN = 40
TILE_SIZE = SIZE - TILE_MARGIN * 2
TILE_RADIUS = 220

# Concentric viewfinder brackets: corner radius = TILE_RADIUS - BRACKET_INSET
# so the bracket curves run parallel to the outer tile corners.
BRACKET_INSET = 144
BRACKET_RADIUS = TILE_RADIUS - BRACKET_INSET  # 76
BRACKET_ARM = 78
BRACKET_STROKE = 36
BRACKET_COLOR = "#9ca3af"

# Lowercase 'p' glyph placement inside the viewfinder (optically centered).
GLYPH_HEIGHT = 496.0
GLYPH_OPTICAL_OFFSET_X = 0.0
GLYPH_OPTICAL_OFFSET_Y = 2.0

ICO_SIZES = [(s, s) for s in (16, 32, 48, 64, 128, 256)]


def load_glyph_svg(path: Path) -> tuple[float, float, str]:
    root = ET.parse(path).getroot()
    view_box = root.attrib["viewBox"].split()
    width = float(view_box[2])
    height = float(view_box[3])
    for elem in root.iter():
        if elem.tag.endswith("path") and "d" in elem.attrib:
            return width, height, elem.attrib["d"]
    raise ValueError(f"No <path> element found in {path}")


def build_bracket_paths() -> list[str]:
    lo = TILE_MARGIN + BRACKET_INSET
    hi = SIZE - TILE_MARGIN - BRACKET_INSET
    r = BRACKET_RADIUS
    arm = BRACKET_ARM
    # Four corner viewfinder brackets (TL, TR, BR, BL) with concentric arc radii.
    return [
        f"M {lo} {lo + r + arm} L {lo} {lo + r} A {r} {r} 0 0 1 {lo + r} {lo} L {lo + r + arm} {lo}",
        f"M {hi - r - arm} {lo} L {hi - r} {lo} A {r} {r} 0 0 1 {hi} {lo + r} L {hi} {lo + r + arm}",
        f"M {hi} {hi - r - arm} L {hi} {hi - r} A {r} {r} 0 0 1 {hi - r} {hi} L {hi - r - arm} {hi}",
        f"M {lo + r + arm} {hi} L {lo + r} {hi} A {r} {r} 0 0 1 {lo} {hi - r} L {lo} {hi - r - arm}",
    ]


def build_icon_svg(glyph_w: float, glyph_h: float, glyph_path: str) -> str:
    scale = GLYPH_HEIGHT / glyph_h
    scaled_w = glyph_w * scale
    scaled_h = glyph_h * scale
    tx = (SIZE - scaled_w) / 2 + GLYPH_OPTICAL_OFFSET_X
    ty = (SIZE - scaled_h) / 2 + GLYPH_OPTICAL_OFFSET_Y

    brackets = "\n".join(
        f'    <path d="{d}"/>' for d in build_bracket_paths()
    )

    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" viewBox="0 0 {SIZE} {SIZE}">
  <defs>
    <linearGradient id="tile-bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#16171d"/>
      <stop offset="100%" stop-color="#09090c"/>
    </linearGradient>
    <linearGradient id="glyph-blue" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#1ca6ff"/>
      <stop offset="100%" stop-color="#0086ec"/>
    </linearGradient>
  </defs>

  <!-- Rounded dark tile with subtle rim highlight -->
  <rect x="{TILE_MARGIN}" y="{TILE_MARGIN}" width="{TILE_SIZE}" height="{TILE_SIZE}" rx="{TILE_RADIUS}" ry="{TILE_RADIUS}" fill="url(#tile-bg)"/>
  <rect x="{TILE_MARGIN + 2}" y="{TILE_MARGIN + 2}" width="{TILE_SIZE - 4}" height="{TILE_SIZE - 4}" rx="{TILE_RADIUS - 2}" ry="{TILE_RADIUS - 2}" fill="none" stroke="#ffffff" stroke-opacity="0.09" stroke-width="4"/>

  <!-- Concentric viewfinder brackets -->
  <g fill="none" stroke="{BRACKET_COLOR}" stroke-width="{BRACKET_STROKE}" stroke-linecap="round" stroke-linejoin="round" stroke-opacity="0.88">
{brackets}
  </g>

  <!-- Drafting* Mono Medium (500) lowercase 'p' -->
  <g transform="translate({tx:.2f} {ty:.2f}) scale({scale:.6f})">
    <path fill="url(#glyph-blue)" fill-rule="evenodd" d="{glyph_path}"/>
  </g>
</svg>
"""


def main() -> None:
    repo_root = Path(__file__).resolve().parent.parent
    glyph_svg = repo_root / "assets" / "fonts" / "drafting-mono-p.svg"
    output = repo_root / "packaging" / "icons"
    output.mkdir(parents=True, exist_ok=True)

    glyph_w, glyph_h, glyph_path = load_glyph_svg(glyph_svg)
    svg_content = build_icon_svg(glyph_w, glyph_h, glyph_path)
    (output / "pixiview.svg").write_text(svg_content, encoding="utf-8")

    png_bytes = resvg_py.svg_to_bytes(svg_string=svg_content, width=SIZE, height=SIZE)
    image = Image.open(BytesIO(png_bytes)).convert("RGBA")
    image.save(output / "pixiview.png")
    image.save(output / "pixiview.ico", sizes=ICO_SIZES)
    image.save(output / "pixiview.icns")


if __name__ == "__main__":
    main()
