#!/usr/bin/env python3
"""Convert the PPM frames written by `winter-city --snapshot DIR` to PNG,
scaled up with nearest-neighbour so single pixels stay crisp.

Usage: tools/ppm2png.py DIR [SCALE]   (needs Pillow: pip install pillow)
"""
import glob
import os
import sys

try:
    from PIL import Image
except ImportError:
    sys.exit("ppm2png: Pillow is not installed (pip install pillow); the .ppm files are still in place")

directory = sys.argv[1] if len(sys.argv) > 1 else "snapshots"
scale = int(sys.argv[2]) if len(sys.argv) > 2 else 4
files = sorted(glob.glob(os.path.join(directory, "*.ppm")))
for path in files:
    im = Image.open(path)
    out = path[:-4] + ".png"
    im.resize((im.width * scale, im.height * scale), Image.NEAREST).save(out)
    print(out)
if not files:
    sys.exit(f"ppm2png: no .ppm files in {directory}")
