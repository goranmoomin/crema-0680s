#!/usr/bin/env python3
# Export one waveform (wbf mode, temperature) as 4-bit LUTs for epdtest:
# frames * 256 bytes, byte (new << 4) | old = drive code (0 none, 1 black, 2 white).
# usage: wbf_export.py <wbf> <wbf mode> <temp C> <out>
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from wbf_parse import decode_frames, lut4, parse, temp_index

path, mode, temp, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
d = open(path, "rb").read()
h, temps, modes, table = parse(d)
g = h["gray_num"]
t = temp_index(temps, h["trc"] + 1, temp)
vals, ok = decode_frames(d, table[mode][t], h["eb"], h["sb"])
if not ok:
    sys.exit("checksum error")
if len(vals) == 0 or len(vals) % (g * g) != 0:
    sys.exit("invalid decoded waveform length %d" % len(vals))
frames = len(vals) // (g * g)
with open(out, "wb") as f:
    for i in range(frames):
        f.write(bytes(lut4(vals, g, i)))
print("mode %d temp %d C (index %d): %d frames -> %s" % (mode, temp, t, frames, out))
