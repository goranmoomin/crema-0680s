#!/usr/bin/env python3
# Convert an image to epdtest's raw panel layout: 1072 rows x 1448 columns,
# one byte per pixel, 4-bit gray levels (0 black, 15 white).
# The reader in portrait (USB at the bottom) shows panel row r, column c at
# portrait pixel x = 1071 - r, y = c.
# usage: img2epd.py <image> <out.raw> [preview.png]
import sys

import numpy as np
from PIL import Image, ImageOps

W, H = 1072, 1448

img = ImageOps.fit(Image.open(sys.argv[1]).convert("RGB"), (W, H))
rgb = np.asarray(img, dtype=np.float64)
# Stock's rgb888 to gray conversion
gray = (77 * rgb[..., 0] + 151 * rgb[..., 1] + 28 * rgb[..., 2]) / 256 / 255 * 15

# Floyd-Steinberg down to 16 levels
pal = Image.new("P", (1, 1))
pal.putpalette([v * 17 for v in range(16) for _ in range(3)])
q = Image.fromarray(np.uint8(gray / 15 * 255 + 0.5)).convert("RGB")
out = np.asarray(q.quantize(palette=pal, dither=Image.Dither.FLOYDSTEINBERG), dtype=np.uint8)

if len(sys.argv) > 3:
    Image.fromarray(out * 17).save(sys.argv[3])

# panel[r][c] = portrait[y = c][x = 1071 - r]
panel = out[:, ::-1].T
open(sys.argv[2], "wb").write(np.ascontiguousarray(panel).tobytes())
print("%dx%d panel image -> %s" % (panel.shape[1], panel.shape[0], sys.argv[2]))
