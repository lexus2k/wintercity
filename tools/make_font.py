#!/usr/bin/env python3
"""Draw the characters used by the 3D window into a small font atlas:
assets/font.bin (8-bit coverage, 16 cells per row) and assets/font.txt (the
characters in atlas order). Only needed again when a new character is used.

Usage: tools/make_font.py   (needs Pillow and DejaVu Sans Mono)
"""
import os

from PIL import Image, ImageDraw, ImageFont

W, H, COLS = 18, 36, 16  # keep in step with src/gpu/ui.rs
CHARS = "".join(map(chr, range(32, 127))) + "│┌┐└┘─↑↗→↘↓↙←↖♥·★☆●"
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"

font = ImageFont.truetype(FONT, 30)
rows = (len(CHARS) + COLS - 1) // COLS
im = Image.new("L", (W * COLS, H * rows))
for i, ch in enumerate(CHARS):
    cell = Image.new("L", (W, H))
    ImageDraw.Draw(cell).text((0, 0), ch, font=font, fill=255)
    im.paste(cell, (i % COLS * W, i // COLS * H))
out = os.path.join(os.path.dirname(__file__), "..", "assets")
with open(os.path.join(out, "font.bin"), "wb") as f:
    f.write(im.tobytes())
with open(os.path.join(out, "font.txt"), "w", encoding="utf-8") as f:
    f.write(CHARS)
print(im.size, len(CHARS))
