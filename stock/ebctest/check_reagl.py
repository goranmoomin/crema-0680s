#!/usr/bin/env python3
# Check run_tests.sh "reagl": GC16 full (capture a), GLR16 partial without capture
# (the type 1 capture would overwrite the 16-bit buffer), GC16 partial elsewhere
# (capture b, after the GLR16 exit conversion). usage: check_reagl.py PATDIR CAPDIR
import glob
import os
import sys

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../tools"))
import epd_ref as e  # noqa: E402

pat, cap = sys.argv[1:3]
g = e.pipe(e.load(os.path.join(pat, "text.rgba"), np.uint8, (e.H, e.W, 4)))


def wbcap(n):
    f = glob.glob(os.path.join(cap, "s1-%s-*.bin" % n))[0]
    return e.wb16_to_wb8(e.load(f, np.uint16))


wb16 = e.wb8_to_wb16(wbcap("a"))
r = (100, 103, 50, 40)
wb16 = e.aa_v2(wb16, r)
wb16 = e.merge_direct(wb16, g, r)
wb = e.wb16_to_wb8(wb16, reagl_exit=True)
ok, r2 = e.region_cal(wb, g, (900, 1300, 16, 16))
e.Segments().merge_block(wb, g, r2, 0)
got = wbcap("b")
n = int((got != wb).sum())
print("GLR16 direct merge + exit + GC16 block merge: %s (%d differ)" % ("bit-exact" if not n else "MISMATCH", n))
