#!/usr/bin/env python3
# Replay an ebctest sequence from run_tests.sh on tools/epd_ref.py and compare the
# captured working buffers (capture type 1) with the model.
# usage: check_merge.py {merge,collision} PATDIR CAPDIR
import glob
import os
import sys

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../tools"))
import epd_ref as e  # noqa: E402

test, pat, cap = sys.argv[1:4]


def img(name):
    return e.load(os.path.join(pat, name + ".rgba"), np.uint8, (e.H, e.W, 4))


def wbcap(i):
    f = sorted(glob.glob(os.path.join(cap, "s1-%d-*.bin" % i)))[0]
    return e.wb16_to_wb8(e.load(f, np.uint16))


def report(name, got, want):
    d = np.argwhere(got != want)
    print("%-30s %s (%d differ)" % (name, "bit-exact" if not len(d) else "MISMATCH", len(d)))
    for y, x in d[:8]:
        print("   [%d,%d] got %#04x want %#04x" % (y, x, got[y, x], want[y, x]))


def merge():
    seg = e.Segments()
    wb = wbcap(0)
    report("full GC16 white (new nibble)", wb & 0xF0, np.full_like(wb, 0xF0))

    # GC16 partial, block merge
    g = e.pipe(img("p1"))
    ok, rect = e.region_cal(wb, g, (100, 103, 50, 40))
    print("  refined rect", rect)
    want = wb.copy()
    seg.merge_block(want, g, rect, 0)
    report("GC16 partial (block)", wbcap(1), want)
    seg.free(0)
    wb = wbcap(1)

    # DU partial with 0x80000, pixel merge
    g = e.pipe(img("p2"), e.F_EXTBUF | e.F_GU)
    ok, rect = e.region_cal(wb, g, (300, 203, 60, 30))
    print("  refined rect", rect)
    want = wb.copy()
    seg.merge_pixel(want, g, rect, 0)
    report("DU partial 0x80000 (pixel)", wbcap(2), want)
    seg.free(0)
    wb = wbcap(2)

    # A2 partial twice: forced full merge of the runs under the rect, no region_cal
    for i in (3, 4):
        g = e.pipe(img("p3"))
        want = wb.copy()
        seg.merge_full(want, g, (500, 500, 16, 8), 0)
        report("A2 partial (full merge) %d" % (i - 2), wbcap(i), want)
        seg.free(0)
        wb = wbcap(i)


def collision():
    # U1 GC16 partial, 60 ms later U2 overlapping it
    seg = e.Segments()
    wb = wbcap(0)
    g1, g2 = e.pipe(img("c1")), e.pipe(img("c2"))
    ok, r1 = e.region_cal(wb, g1, (600, 600, 200, 100))
    want = wb.copy()
    seg.merge_block(want, g1, r1, 0)
    report("U1 partial", wbcap(1), want)
    ok, r2 = e.region_cal(want, g2, (650, 700, 200, 100))
    claimed, coll = seg.merge_block(want, g2, r2, 1)
    print("  U2 rect", r2, "claimed", claimed, "collision mask %#x" % coll)
    report("U2 first merge (collision)", wbcap(2), want)
    seg.free(0)
    ok, r3 = e.region_cal(want, g2, r2)
    print("  U2 resubmitted rect", r3)
    seg.merge_block(want, g2, r3, 0)
    report("U2 resubmission", wbcap(3), want)


{"merge": merge, "collision": collision}[test]()
