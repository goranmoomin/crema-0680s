#!/usr/bin/env python3
# Check captured scanout frames (ebctest fget, first 1448*1072/4 bytes of each frame)
# against the working buffer and the wbf LUTs.
# usage: check_frames.py WBF PATDIR CAPDIR WBFMODE TEMP_C T L W H
# CAPDIR holds fr-<i>-<frame>.bin and cap-w-{0,1}-*.bin (working buffer before/after).
import glob
import os
import sys

import numpy as np

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "../../tools"))
import epd_ref as e  # noqa: E402
from wbf_parse import decode_frames, lut4, parse, temp_index  # noqa: E402

wbf, pat, cap, mode, temp = sys.argv[1:6]
rect = tuple(int(v) for v in sys.argv[6:10])
d = open(wbf, "rb").read()
h, temps, modes, table = parse(d)
vals, ok = decode_frames(d, table[int(mode)][temp_index(temps, h["trc"] + 1, int(temp))], h["eb"], h["sb"])
if not ok:
    sys.exit("wbf checksum mismatch")
g = h["gray_num"]
nframes = len(vals) // (g * g)
luts = [np.array(lut4(vals, g, f), np.uint8) for f in range(nframes)]
# partial LUT: new == old forced to 0 (onyx_get_waveform_allframes_4bit)
part = [l.copy() for l in luts]
for p in part:
    p[[n * 16 + n for n in range(16)]] = 0


def wbcap(i):
    return e.wb16_to_wb8(e.load(glob.glob(os.path.join(cap, "cap-w-%d-*.bin" % i))[0], np.uint16))


wb0, wb1 = wbcap(0), wbcap(1)
g = e.pipe(e.load(os.path.join(pat, "fr.rgba"), np.uint8, (e.H, e.W, 4)))
seg = e.Segments()
want_wb = wb0.copy()
ok, r2 = e.region_cal(wb0, g, rect)
seg.merge_block(want_wb, g, r2, 0)
print("working buffer after merge:", "bit-exact" if (want_wb == wb1).all() else "MISMATCH")
active = seg.lut_map() != e.IDLE

# frame layout (notes/epdc.md): word fdl_pos + ldl_pos + r * 417 + x / 4, after the
# per-frame byte swap the data is the high byte, first pixel in bits 7:6
LT, FIRST = 417, 2925 + 28
files = sorted(glob.glob(os.path.join(cap, "fr-*.bin")), key=lambda f: int(f.split("-")[-2]))
rows = (len(np.fromfile(files[0], "<u2")) - FIRST) // LT
tmpl = None
bad = 0
for f in files:
    fi = int(f.split("-")[-1].split(".")[0])
    w = np.fromfile(f, "<u2")
    data = w[FIRST:FIRST + rows * LT].reshape(rows, LT)[:, :362]
    hi = (data >> 8).astype(np.uint8)
    codes = np.stack([(hi >> s) & 3 for s in (6, 4, 2, 0)], axis=2).reshape(rows, 1448)
    want = np.where(active[:rows], part[fi][wb1[:rows]], 0)
    n = int((codes != want).sum())
    ctrl = (w & 0xFF).astype(np.uint8)
    if tmpl is None:
        tmpl = ctrl
    bad += n
    print("frame %2d: %d of %d drive codes differ, control bytes %s" % (
        fi, n, codes.size, "same" if (ctrl == tmpl).all() else "differ"))
print("frames checked %d (wbf frames %d): %s" % (len(files), nframes, "bit-exact" if not bad else "MISMATCH"))
