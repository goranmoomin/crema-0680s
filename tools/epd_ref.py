#!/usr/bin/env python3
"""Reference model of the stock Onyx sepdc per-pixel stages (notes/epdc-engine.md).

Buffers are numpy arrays of shape (1072, 1448) (panel rows x columns, same layout
as the RGBA extbuf; the kernel does not rotate). Gray bytes hold the 4-bit level
in the high nibble (0x00 black .. 0xf0 white); the 8-bit working buffer holds
(new << 4) | old.

usage:
  epd_ref.py gray IN.rgba OUT.gray [--mask 0xff]
  epd_ref.py pipe IN.rgba OUT.gray [--flags F] [--gamma TAB]   gray fed to the merge
  epd_ref.py dither {y1,y4,flyd} IN.gray OUT.gray               8-bit gray in
  epd_ref.py aa {v2,v3} WB16 RECT(t,l,w,h) OUT [--gray G]      16-bit working buffer
  epd_ref.py region WB8 GRAY T L W H                            refined partial rect
  epd_ref.py cmp A B [--dtype u1|u2]                           count differing pixels
"""
import argparse
import sys

import numpy as np

W, H = 1448, 1072
IDLE = 0x7F

# Update flags (onyxfb_update_data.flags)
F_WAIT = 0x1000
F_Y1 = 0x2000
F_Y4 = 0x4000
F_FLYD = 0x800
F_FORCE_FULL = 0x8000
F_CLEAR = 0x10000
F_EXTBUF = 0x20000
F_HANDWRITE = 0x40000
F_GU = 0x80000
F_DEEP_PRE = 0x100000


def load(path, dtype=np.uint8, shape=(H, W)):
    return np.fromfile(path, dtype).reshape(shape)


# The kernel does not rotate: extbuf pixel (x, y) is working-buffer (and panel) row y,
# source pixel x. SurfaceFlinger renders portrait content rotated by
# ro.sf.hwrotation = 270; a 1072x1448 portrait image p maps to the extbuf as
# panel[r][c] = p[c][1071 - r] (notes/display-bringup.md, Geometry).
def portrait_to_panel(p):
    return np.ascontiguousarray(p[:, ::-1].swapaxes(0, 1))


# Gray conversion: rgb32_to_4bit_32_neon 0xffffff800849ed00 (identical to the C
# onyx_rgb888_to_4bit): byte 0 (R) * 77 + byte 1 (G) * 151 + byte 2 (B) * 28,
# u16 sum, >> 8 truncating, AND mask. mask is 0xff when any of 0x2000/0x4000/0x800
# is set, else 0xf0. Byte 3 is ignored.
def gray(rgba, mask=0xF0):
    a = rgba.astype(np.uint32)
    g = (77 * a[..., 0] + 151 * a[..., 1] + 28 * a[..., 2]) >> 8
    return (g & mask).astype(np.uint8)


# onyx_gamma_correction 0xffffff8008495bb4: g = tab[g], 256-byte table, whole frame.
def gamma(g, tab):
    return np.asarray(tab, np.uint8)[g]


# do_dithering_processing_Y1_v1_0 0xffffff800849a07c: Atkinson, 2 levels.
# Whole frame, row-major, error buffer zeroed per update.
def dither_y1(g):
    return _atkinson(g, True)


# do_dithering_processing_Y4_v1_0 0xffffff800849a57c: Atkinson-shaped, 16 levels,
# but the error is taken from the original pixel, not the corrected one.
def dither_y4(g):
    return _atkinson(g, False)


def _atkinson(g, y1):
    h, w = g.shape
    out = np.empty_like(g)
    err = [[0] * (w + 3) for _ in range(3)]
    for r in range(h):
        cur, nxt, nx2 = err[r % 3], err[(r + 1) % 3], err[(r + 2) % 3]
        row = g[r].tolist()
        o = [0] * w
        for c in range(w):
            k = c + 1
            p = row[c]
            v = p + cur[k]
            if y1:
                if v > 127:
                    o[c] = 0xF0
                    e = (v - 255) >> 3
                else:
                    o[c] = 0
                    e = v >> 3
            else:
                v = 0 if v < 0 else 255 if v > 255 else v
                q = v & 0xF0
                o[c] = q
                e = (p - q) >> 3
            cur[k + 2] += e
            nxt[k + 1] += e
            cur[k + 1] += e
            nxt[k - 1] += e
            nxt[k] += e
            nx2[k] = e
        out[r] = o
    return out


# do_dithering_processing_flyd 0xffffff800849a688 (unreachable on stock: only
# called when 0x800 is set without 0x2000/0x4000, but the caller requires 0x6000).
# In-place Floyd-Steinberg on bytes with wrap-around adds, error from the high nibble.
def dither_flyd(g):
    h, w = g.shape
    b = g.astype(np.int64).ravel().tolist()
    for r in range(h):
        for c in range(w):
            i = r * w + c
            v = b[i] & 0xFF
            q = v & 0xF0
            if v >= 0x80:
                e, b[i] = q - 0xF0, 0xF0
            else:
                e, b[i] = q, 0
            if c != 0 and r != h - 1 and c != w - 1:
                b[i + 1] = (b[i + 1] + ((e * 7) >> 4)) & 0xFF
                b[i + w + 1] = (b[i + w + 1] + (e >> 4)) & 0xFF
                b[i + w] = (b[i + w] + ((e * 5) >> 4)) & 0xFF
                b[i + w - 1] = (b[i + w - 1] + ((e * 3) >> 4)) & 0xFF
    return np.array(b, np.uint8).reshape(h, w)


# Gray fed to the merge for an update with these flags (put_queue + update_wb_sg).
def pipe(rgba, flags=F_EXTBUF, tab=None):
    mask = 0xFF if flags & (F_Y1 | F_Y4 | F_FLYD) else 0xF0
    g = gray(rgba, mask)
    if tab is not None:
        g = gamma(g, tab)
    if flags & F_Y1:
        g = dither_y1(g)
    elif flags & F_Y4:
        g = dither_y4(g)
    if mask == 0xFF:
        g = g & 0xF0
    return g


# REAGL anti-aliasing, 16-bit working buffer: bits 9..5 new5, 4..0 old5.
# onyx_do_aa_processing_v2 0xffffff80084986f8 (used on this device, par+0x258c = 0):
# inside the rect, a pixel whose new5 is 30 and that has an 8-neighbour (inside the
# rect) with new5 < 29 gets new5 = 31. Runs before the direct merge, so it marks the
# currently displayed image; the merge then moves new5 into old5.
def aa_v2(wb16, rect):
    t, l, w, h = rect
    if w < 2 or h < 2:
        return wb16
    wb16 = wb16.copy()
    n = (wb16[t:t + h, l:l + w] >> 5) & 0x1F
    dark = np.pad(n < 29, 1)
    near = np.zeros_like(n, bool)
    for dy in (-1, 0, 1):
        for dx in (-1, 0, 1):
            if dy or dx:
                near |= dark[1 + dy:1 + dy + h, 1 + dx:1 + dx + w]
    sub = wb16[t:t + h, l:l + w]
    sub[(n == 30) & near] += 0x20
    return wb16


# onyx_do_aa_processing_v3 0xffffff8008498cb4 (not used here): sequential row-major
# scan; for each pixel P (8-neighbourhood clipped to the rect):
#   new5(P) < 29: every neighbour with new5 == 30 gets +1;
#   new5(P) == 30 and gray(P) >> 4 == 15 and some neighbour N has new5 == 30 and
#   gray(N) < 0xe8: P gets +1.
# gray is indexed with stride (rect width + 7) & ~7 from (top * stride + left).
def aa_v3(wb16, rect, g):
    t, l, w, h = rect
    if w < 2 or h < 2:
        return wb16
    wb = wb16.copy()
    gs = g.ravel()
    stride = (w + 7) & ~7
    base = t * stride + l

    def nv(y, x):
        return (int(wb[t + y, l + x]) >> 5) & 0x1F

    for y in range(h):
        for x in range(w):
            nb = [(y + dy, x + dx) for dy in (-1, 0, 1) for dx in (-1, 0, 1)
                  if (dy or dx) and 0 <= y + dy < h and 0 <= x + dx < w]
            c = nv(y, x)
            if c < 29:
                for (yy, xx) in nb:
                    if nv(yy, xx) == 30:
                        wb[t + yy, l + xx] += 0x20
            elif c == 30 and gs[base + y * stride + x] >> 4 == 15:
                if any(nv(yy, xx) == 30 and gs[base + yy * stride + xx] < 0xE8 for (yy, xx) in nb):
                    wb[t + y, l + x] += 0x20
    return wb


# 8-bit working buffer <-> 16-bit (onyx_epdc_wb_convert 0xffffff800848d1a0, and the
# GLR16 exit conversion in onyx_epdc_update_wb_sg).
def wb8_to_wb16(wb8):
    b = wb8.astype(np.uint16)
    return ((b & 0xF) << 1) | ((b & 0xF0) << 2)


def wb16_to_wb8(wb16, reagl_exit=False):
    u = wb16.astype(np.uint16)
    lo = (u >> 1) & 0xF
    hi = (u >> 2) & 0xF0
    if reagl_exit:
        hi = np.where((u & 0x3E0) == 0x3A0, 0xF0, hi)
    return (hi | lo).astype(np.uint8)


# _epdc_update_wb_direct 0xffffff800848d2c8 (REAGL path, par+0x6b8 = 1):
# u16 = (u16 >> 5 & 0x1f) | (gray & 0xf8) << 2 over the rect.
def merge_direct(wb16, g, rect):
    t, l, w, h = rect
    wb16 = wb16.copy()
    s = wb16[t:t + h, l:l + w]
    s[:] = ((s >> 5) & 0x1F) | ((g[t:t + h, l:l + w].astype(np.uint16) & 0xF8) << 2)
    return wb16


# epdc_update_region_cal_block_4bit 0xffffff80084a49fc for partial updates.
# Returns (changed, rect). Compares gray with the high nibble of the working buffer.
def region_cal(wb, g, rect):
    t, l, w, h = rect
    b, r = t + h - 1, l + w - 1
    d = ((wb ^ g) & 0xF0) != 0
    top_hit, bot_hit, left_hit, right_hit = b, t, r, l
    for y in range(t, b + 1):
        first = y == t
        if first or y == b:
            u12, u14 = bot_hit, top_hit
            if d[y, l]:
                u14 = y
                left_hit = l
                if not first:
                    u12, u14 = y, top_hit
            for x in range(l + 1, r):
                u11 = u12
                if d[y, x]:
                    u11 = y
                    if first:
                        u11, u14 = u12, y
                u12 = u11
            bot_hit, top_hit = u12, u14
            if d[y, r]:
                bot_hit = y
                right_hit = r
                if first:
                    bot_hit, top_hit = u12, y
        else:
            if d[y, l]:
                left_hit = l
            if d[y, r]:
                right_hit = r
    if t == top_hit and l == left_hit and r == right_hit and b == bot_hit:
        return True, rect
    bl, br = l >> 3, r >> 3
    blk = d[:, :(W // 8) * 8].reshape(H, W // 8, 8).any(axis=2)
    maxb, minb, last, firstrow, found = bl, br, t, b, False
    for y in range(t, b + 1):
        hits = np.nonzero(blk[y, bl:br + 1])[0]
        if len(hits):
            minb = min(minb, bl + hits[0])
            maxb = max(maxb, bl + hits[-1])
            last = y
            if not found:
                found, firstrow = True, y
    if last < firstrow or maxb < minb:
        return False, rect
    x0, x1 = minb * 8, maxb * 8
    lo, hi = x0 + 7, x1
    for y in range(firstrow, last + 1):
        for x in range(x0, x0 + 8):
            if d[y, x] and x < lo:
                lo = x
        for x in range(x1, x1 + 8):
            if d[y, x] and x > hi:
                hi = x
    if lo <= hi:
        return True, (firstrow, lo, hi + 1 - lo, last + 1 - firstrow)
    return False, rect


class Segments:
    """Per-row run table (segmentTable, initSegments 0xffffff80084a1220): runs of
    [x, len, lut], lut IDLE = not driven. merge_* mutate wb (8-bit working buffer)
    and return (claimed, collision_mask)."""

    def __init__(self, w=W, h=H):
        self.w, self.h = w, h
        self.rows = [[[0, w, IDLE]] for _ in range(h)]

    def clean(self):
        # cleanSegmentTable 0xffffff80084a1494: merge adjacent idle runs
        for y in range(self.h):
            out = [list(self.rows[y][0])]
            for run in self.rows[y][1:]:
                if run[2] == IDLE and out[-1][2] == IDLE:
                    out[-1][1] += run[1]
                else:
                    out.append(list(run))
            self.rows[y] = out

    def free(self, lut):
        # frame writer: runs of a finished LUT go idle, then clean
        for row in self.rows:
            for run in row:
                if run[2] == lut:
                    run[2] = IDLE
        self.clean()

    def lut_map(self):
        m = np.full((self.h, self.w), IDLE, np.uint8)
        for y, row in enumerate(self.rows):
            for x, n, lut in row:
                m[y, x:x + n] = lut
        return m

    # mergeWbBySgFullUpdate_4bit 0xffffff80084a2e64
    def merge_full(self, wb, g, rect, lut):
        t, l, w, h = rect
        claimed, coll = False, 0
        for y in range(t, t + h):
            p = 0
            out = []
            for x, n, lu in self.rows[y]:
                if l < x + n and not (l + w - 1 < x):
                    if lu == IDLE:
                        for _ in range(n // 8):
                            _full_blk(wb[y], g[y], p)
                            p += 8
                        out.append([x, n, lut])
                        claimed = True
                    else:
                        p += n
                        coll |= 1 << lu
                        out.append([x, n, lu])
                else:
                    if l >= x + n:
                        p += n
                    out.append([x, n, lu])
            self.rows[y] = out
        return claimed, coll

    # mergeWbBySgPartUpdateBlock_4bit 0xffffff80084a16ec (8-pixel blocks)
    def merge_block(self, wb, g, rect, lut):
        t, l, w, h = rect
        a0 = (l // 8) * 8
        a1 = ((l + w + 7) // 8) * 8
        aw, alast = a1 - a0, a1 - 1
        claimed, coll = False, 0
        for y in range(t, t + h):
            p = 0
            cur = 0
            out = []
            for x, n, lu in self.rows[y]:
                end = x + n
                if a0 < end and n > 7:
                    if alast < x:
                        out.append([x, n, lu])
                        continue
                    if lu != IDLE:
                        cur = end
                        p += n
                        coll |= 1 << lu
                        out.append([x, n, lu])
                        continue
                    if x < a0:
                        pre = a0 - x
                        out.append([cur, pre, IDLE])
                        cur += pre
                        p += (pre // 8) * 8
                        cnt = aw if not (end < cur + aw) else n - pre
                    else:
                        cnt = n if not (alast < end) else a1 - x
                    state = 1 if _blk(wb[y], g[y], p) else 2
                    seg = 8
                    i = 1
                    while i < cnt // 8:
                        q = p + 8 * i
                        if state == 1:
                            if not _differs(wb[y], g[y], q):
                                out.append([cur, seg, lut])
                                cur += seg
                                seg = 8
                                claimed = True
                                state = 2
                            else:
                                seg += 8
                                _blk(wb[y], g[y], q)
                        else:
                            if not _differs(wb[y], g[y], q):
                                seg += 8
                            else:
                                out.append([cur, seg, IDLE])
                                cur += seg
                                seg = 8
                                _blk(wb[y], g[y], q)
                                state = 1
                        i += 1
                    p += 8 * max(1, cnt // 8)
                    if seg > 0:
                        out.append([cur, seg, lut if state == 1 else IDLE])
                        cur += seg
                        if state == 1:
                            claimed = True
                    if cur < end:
                        tail = end - cur
                        out.append([cur, tail, IDLE])
                        p += (tail // 8) * 8
                        cur = end
                else:
                    cur = end
                    p += n
                    out.append([x, n, lu])
            self.rows[y] = out
        return claimed, coll

    # mergeWbBySgPartUpdatePixel_4bit 0xffffff80084a23bc (single pixels)
    def merge_pixel(self, wb, g, rect, lut):
        t, l, w, h = rect
        r = l + w - 1
        claimed, coll = False, 0
        for y in range(t, t + h):
            wr, gr = wb[y], g[y]
            p = 0
            u21 = 0
            rem = w
            pos = l
            out = []
            for x, n, lu in self.rows[y]:
                end = x + n
                if not (l < end):
                    u21 = end
                    p += n
                    out.append([x, n, lu])
                    continue
                if r < x:
                    out.append([x, n, lu])
                    continue
                if lu != IDLE:
                    p += n
                    u21 = end
                    rem += pos - end
                    coll |= 1 << lu
                    out.append([x, n, lu])
                    pos = end
                    continue
                if x < pos:
                    skip = pos - x
                    seg, done, ln, state = skip, 0, n - skip, 2
                    q = p + skip
                else:
                    if (int(wr[p]) & 0xF0) == gr[p]:
                        state = 2
                    else:
                        state = 1
                        wr[p] = gr[p] | (wr[p] >> 4)
                    ln, seg, done = n, 1, 1
                    q = p + 1
                cnt = min(ln, rem)
                i = 0
                while done + i < cnt:
                    gv = gr[q + i]
                    if state == 1:
                        if (int(wr[q + i]) & 0xF0) == gv:
                            out.append([u21, seg, lut])
                            u21 += seg
                            seg = 1
                            claimed = True
                            state = 2
                        else:
                            seg += 1
                            wr[q + i] = gv | (wr[q + i] >> 4)
                    else:
                        if gv == (int(wr[q + i]) & 0xF0):
                            seg += 1
                        else:
                            out.append([u21, seg, IDLE])
                            u21 += seg
                            seg = 1
                            state = 1
                            wr[q + i] = gv | (wr[q + i] >> 4)
                    i += 1
                p = q + i
                if seg > 0:
                    out.append([u21, seg, lut if state == 1 else IDLE])
                    u21 += seg
                    if state == 1:
                        claimed = True
                if r < x + n - 1:
                    tail = x + n - 1 - r
                    out.append([u21, tail, IDLE])
                    p += tail
                    continue
                pos += cnt
                rem -= cnt
            self.rows[y] = out
        if not claimed and not coll:
            self.clean()
        return claimed, coll


def _differs(wr, gr, p):
    return bool(((wr[p:p + 8] & 0xF0) != gr[p:p + 8]).any())


def _blk(wr, gr, p):
    # (wb >> 4 & 0x0f..) | gray for one 8-pixel u64; returns whether it differed
    d = _differs(wr, gr, p)
    if d:
        wr[p:p + 8] = ((wr[p:p + 8] >> 4) & 0x0F) | gr[p:p + 8]
    return d


def _full_blk(wr, gr, p):
    wr[p:p + 8] = ((wr[p:p + 8] >> 4) & 0x0F) | gr[p:p + 8]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd")
    ap.add_argument("args", nargs="*")
    ap.add_argument("--mask", type=lambda s: int(s, 0), default=0xF0)
    ap.add_argument("--flags", type=lambda s: int(s, 0), default=F_EXTBUF)
    ap.add_argument("--gamma")
    ap.add_argument("--gray")
    ap.add_argument("--dtype", default="u1")
    a = ap.parse_args()
    c, x = a.cmd, a.args
    if c == "gray":
        gray(load(x[0], np.uint8, (H, W, 4)), a.mask).tofile(x[1])
    elif c == "pipe":
        tab = np.fromfile(a.gamma, np.uint8) if a.gamma else None
        pipe(load(x[0], np.uint8, (H, W, 4)), a.flags, tab).tofile(x[1])
    elif c == "dither":
        f = {"y1": dither_y1, "y4": dither_y4, "flyd": dither_flyd}[x[0]]
        f(load(x[1])).tofile(x[2])
    elif c == "aa":
        wb = load(x[1], np.uint16)
        rect = tuple(int(v, 0) for v in x[2].split(","))
        out = aa_v2(wb, rect) if x[0] == "v2" else aa_v3(wb, rect, load(a.gray))
        out.tofile(x[3])
    elif c == "region":
        ok, rect = region_cal(load(x[0]), load(x[1]), tuple(int(v, 0) for v in x[2:6]))
        print(ok, rect)
    elif c == "cmp":
        dt = {"u1": np.uint8, "u2": np.uint16}[a.dtype]
        p, q = np.fromfile(x[0], dt), np.fromfile(x[1], dt)
        n = min(p.size, q.size)
        diff = np.nonzero(p[:n] != q[:n])[0]
        print("%d of %d differ" % (len(diff), n))
        for i in diff[:10]:
            print("  [%d,%d] %#x %#x" % (i // W, i % W, p[i], q[i]))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
