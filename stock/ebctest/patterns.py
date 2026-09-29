#!/usr/bin/env python3
# Test images for ebctest (1448x1072 RGBA, panel layout). usage: patterns.py OUTDIR
import os
import sys

import numpy as np

W, H = 1448, 1072
out = sys.argv[1]


def save(name, g):
    a = np.empty((H, W, 4), np.uint8)
    a[..., 0] = a[..., 1] = a[..., 2] = g
    a[..., 3] = 255
    a.tofile(os.path.join(out, name + ".rgba"))


# Gray ramp over the top half, RGB noise over the bottom half (gray and dither tests)
rng = np.random.default_rng(2)
a = np.zeros((H, W, 4), np.uint8)
a[..., :3] = (np.arange(W) * 255 // (W - 1))[None, :, None]
a[H // 2:, :, :3] = rng.integers(0, 256, (H - H // 2, W, 3))
a[..., 3] = 255
a.tofile(os.path.join(out, "grad.rgba"))

rng = np.random.default_rng(3)
white = np.full((H, W), 255, np.uint8)
save("white", white)

# Partial block test: rect (100, 103, 50, 40); changes in and around it
p1 = white.copy()
p1[110:120, 120:130] = 0      # inside
p1[105, 97] = 0               # outside the rect, inside its 8-pixel block
p1[105, 90] = 0               # outside the aligned range
p1[95, 120] = 0               # row above the rect
p1[130, 160] = 0              # first column after the aligned range
p1[130, 155] = 0x80           # inside, right part
save("p1", p1)

# Pixel-mode test on top of p1: rect (300, 203, 60, 30)
p2 = p1.copy()
p2[305, 205:215] = 0
p2[310, 201] = 0              # left of the rect, same block
p2[320:325, 250:262] = 0x40
save("p2", p2)

# A2 test: small rect (500, 500, 16, 8) in a copy of p2
p3 = p2.copy()
p3[502:506, 504:510] = 0
p3[503, 900] = 0              # same row, far outside the rect
save("p3", p3)

# Collision test: U1 rect (600, 600, 200, 100) then U2 rect (650, 700, 200, 100)
c1 = p3.copy()
c1[600:700, 600:800] = 0
save("c1", c1)
c2 = c1.copy()
c2[650:750, 700:900] = 0x80
save("c2", c2)

# Frame capture test: random 4-bit levels in rows 10..49, black/white in 60..69
# (captured frames only cover panel rows 0..457)
fr = white.copy()
r5 = np.random.default_rng(5)
fr[10:50] = r5.integers(0, 16, (40, W)) * 17
fr[60:70] = r5.integers(0, 2, (10, W)) * 255
save("fr", fr)

# Text-like edges and random noise for dithering and AA experiments
t = white.copy()
for i in range(40):
    y, x = 20 + 25 * (i % 40), 20 + 35 * (i // 1)
    t[y:y + 12, x:x + 2] = 0
    t[y:y + 2, x:x + 10] = 0
t[:, 1200:] = rng.integers(0, 256, (H, W - 1200))
save("text", t)
