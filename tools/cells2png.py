#!/usr/bin/env python3
"""Render the `*.cells` files written by `winter-city --snapshot DIR` to PNG,
drawing each character cell with a monospace font, the way a terminal would.

Usage: tools/cells2png.py DIR   (needs Pillow and a monospace TTF font)
"""
import glob
import os
import sys

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:
    sys.exit("cells2png: Pillow is not installed (pip install pillow)")

FONTS = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/Library/Fonts/Menlo.ttc",
]
CELL_W, CELL_H = 8, 16
DEFAULT_FG = (204, 204, 204)
DEFAULT_BG = (0, 0, 0)
# Block characters are drawn as rectangles so they fill the cell exactly.
SHADES = {"░": 0.25, "▒": 0.5, "▓": 0.75}


def colour(s, default):
    return default if s == "-" else tuple(int(s[i : i + 2], 16) for i in (0, 2, 4))


def mix(a, b, t):
    return tuple(int(x * (1 - t) + y * t) for x, y in zip(a, b))


def render(path, font):
    with open(path) as f:
        cols, rows = map(int, f.readline().split())
        im = Image.new("RGB", (cols * CELL_W, rows * CELL_H), DEFAULT_BG)
        d = ImageDraw.Draw(im)
        for i, line in enumerate(f):
            code, fg, bg = line.split()
            ch = chr(int(code, 16))
            fg, bg = colour(fg, DEFAULT_FG), colour(bg, DEFAULT_BG)
            x, y = (i % cols) * CELL_W, (i // cols) * CELL_H
            box = [x, y, x + CELL_W - 1, y + CELL_H - 1]
            if ch in SHADES:
                d.rectangle(box, fill=mix(bg, fg, SHADES[ch]))
            elif ch == "█":
                d.rectangle(box, fill=fg)
            elif ch in "▀▄":
                d.rectangle(box, fill=bg)
                half = y + CELL_H // 2
                top, bottom = (y, half - 1) if ch == "▀" else (half, y + CELL_H - 1)
                d.rectangle([x, top, x + CELL_W - 1, bottom], fill=fg)
            else:
                d.rectangle(box, fill=bg)
                if ch != " ":
                    d.text((x, y), ch, font=font, fill=fg)
    out = path[: -len(".cells")] + ".png"
    im.save(out)
    print(out)


def main():
    directory = sys.argv[1] if len(sys.argv) > 1 else "snapshots"
    font_path = next((p for p in FONTS if os.path.exists(p)), None)
    if not font_path:
        sys.exit("cells2png: no monospace font found; edit FONTS in this script")
    font = ImageFont.truetype(font_path, 13)
    files = sorted(glob.glob(os.path.join(directory, "*.cells")))
    if not files:
        sys.exit(f"cells2png: no .cells files in {directory}")
    for path in files:
        render(path, font)


main()
