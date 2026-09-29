#!/usr/bin/env python3
# Check run_tests.sh "dither" captures against tools/epd_ref.py.
# usage: check_dither.py PATDIR CAPDIR
import glob
import os
import sys

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../tools"))
import epd_ref as e  # noqa: E402

pat, cap = sys.argv[1:3]
a = e.load(os.path.join(pat, "grad.rgba"), np.uint8, (e.H, e.W, 4))
tab = np.fromfile(os.path.join(pat, "ginv.tab"), np.uint8)


def capf(t, i, dtype=np.uint8):
    f = sorted(glob.glob(os.path.join(cap, "s%d-%d-*.bin" % (t, i))))[0]
    return np.fromfile(f, dtype)


def report(name, got, want):
    n = int((got != want).sum())
    print("%-34s %s (%d of %d differ)" % (name, "bit-exact" if not n else "MISMATCH", n, got.size))


cases = [("Y1 (DU)", e.F_EXTBUF | e.F_Y1, None), ("Y4 (GC16)", e.F_EXTBUF | e.F_Y4, None),
         ("gamma, no dither", e.F_EXTBUF, tab), ("gamma + Y4", e.F_EXTBUF | e.F_Y4, tab)]
for i, (name, flags, t) in enumerate(cases):
    mask = 0xFF if flags & (e.F_Y1 | e.F_Y4) else 0xF0
    g = e.gray(a, mask)
    if t is not None:
        g = e.gamma(g, t)
    c0 = capf(0, i).reshape(e.H, e.W)
    report(name + ": gray (type 0)", c0, g)
    # dither from the captured gray, so an extbuf sync from fb0 cannot hide a model error
    if flags & e.F_Y1:
        d = e.dither_y1(c0)
    elif flags & e.F_Y4:
        d = e.dither_y4(c0)
    else:
        d = c0
    s6 = capf(6, i)
    report(name + ": merge input (type 6)", s6, d.ravel()[:s6.size])
    wb = e.wb16_to_wb8(capf(1, i, np.uint16).reshape(e.H, e.W))
    report(name + ": wb new nibble (type 1)", wb & 0xF0, d & 0xF0)
