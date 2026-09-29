#!/usr/bin/env python3
"""Parse an E Ink PVI .wbf waveform file the way the Onyx sepdc kernel driver does.

Follows onyx_waveform_parse_pvi (0xffffff800849b328),
onyx_waveform_decode_frames_pvi (0xffffff800849af90),
onyx_get_waveform (0xffffff800849c33c) and
onyx_get_waveform_allframes_4bit (0xffffff800849c190).

usage: wbf_parse.py [file.wbf] [--lut MODE TEMP_C [FRAME]]
"""
import struct
import sys
import zlib

# wf_trans_info row for waveform mode_version 0x19 (index 7, 0xffffff8009f2c7b8):
# logical mode used by the driver/ioctl -> wbf mode index.
TRANS_0x19 = [0, 1, 2, -1, 6, 4, 5, 3, 7, -1, -1, -1, -1, -1]
LOGICAL = ["INIT", "DU", "GC16", "GC4", "A2", "GLR16", "GLD16", "GL16", "DU4"]
# E Ink mode set for mode_version 0x19 (inferred from frame counts, not from the driver).
WBF_NAMES_0x19 = ["INIT", "DU", "GC16", "GL16", "GLR16", "GLD16", "A2", "DU4"]


def u24(b, o):
    return b[o] | b[o + 1] << 8 | b[o + 2] << 16


def decode_frames(d, off, eb, sb):
    """RLE decode one mode/temp waveform. Returns (list of 2-bit values, checksum ok)."""
    out = []
    csum = 0
    raw = False
    i = off
    while True:
        b = d[i]
        if b == eb:
            ok = d[i + 1] == (csum + eb) & 0xff
            return out, ok
        if b == sb:
            raw = not raw
            csum += b
            i += 1
            continue
        if raw:
            vals = [b >> s & 3 for s in (0, 2, 4, 6)]
            out += vals
            csum += b
            i += 1
        else:
            n = d[i + 1]
            vals = [b >> s & 3 for s in (0, 2, 4, 6)]
            out += vals * (n + 1)
            csum += b + n
            i += 2


def parse(d):
    h = {}
    h["checksum"], h["filesize"], h["serial"] = struct.unpack_from("<III", d, 0)
    (h["run_type"], h["fpl_platform"], h["fpl_lot"], h["mode_version"], h["wf_version"],
     h["wf_subversion"], h["wf_type"], h["fpl_size"], h["mfg_code"], h["wf_revision"],
     h["frame_rate_bcd"], h["frame_rate"], h["vcom_offset"]) = struct.unpack_from("<BBHBBBBBBBBBxB", d, 0x0c)
    h["xwia"] = u24(d, 0x1c)
    h["cs1"] = d[0x1f]
    h["wmta"] = u24(d, 0x20)
    h["fvsn"], h["luts"], h["mc"], h["trc"], h["awf"], h["eb"], h["sb"] = d[0x23:0x2a]
    h["cs2"] = d[0x2f]
    # frame rate: BCD byte 0x17 if wf_revision == 2, else byte 0x18 (o_w_p_p)
    if h["wf_revision"] == 2:
        fr = h["frame_rate_bcd"]
        h["frame_rate_hz"] = (fr & 0xf) + (fr >> 4) * 10
    else:
        h["frame_rate_hz"] = h["frame_rate"]
    h["gray_num"] = 32 if h["luts"] == 4 or h["mode_version"] == 0x90 else 16
    h["cs1_ok"] = sum(d[8:0x1f]) & 0xff == h["cs1"]
    h["cs2_ok"] = sum(d[0x20:0x2f]) & 0xff == h["cs2"]
    h["crc32_ok"] = zlib.crc32(b"\0\0\0\0" + d[4:]) & 0xffffffff == h["checksum"]
    nmodes = h["mc"] + 1
    ntemps = h["trc"] + 1
    temps = list(d[0x30:0x30 + ntemps + 1])
    h["temp_cs_ok"] = sum(temps) & 0xff == d[0x30 + ntemps + 1]
    nlen = d[0x31 + ntemps + 1]
    h["name"] = d[0x32 + ntemps + 1:0x32 + ntemps + 1 + nlen].decode(errors="replace")
    modes = []
    o = h["wmta"]
    for m in range(nmodes):
        a = u24(d, o)
        if sum(d[o:o + 3]) & 0xff != d[o + 3]:
            raise ValueError("mode table checksum error, mode %d" % m)
        modes.append(a)
        o += 4
    table = []
    for m, a in enumerate(modes):
        row = []
        for t in range(ntemps):
            p = u24(d, a + 4 * t)
            if sum(d[a + 4 * t:a + 4 * t + 3]) & 0xff != d[a + 4 * t + 3]:
                raise ValueError("temp table checksum error, mode %d temp %d" % (m, t))
            row.append(p)
        table.append(row)
    return h, temps, modes, table


def temp_index(temps, ntemps, t):
    # onyx_epdc_fb_get_temp_index: last i with temps[i] <= t (clamped to 0)
    idx = 0
    for i in range(ntemps):
        if temps[i] <= t:
            idx = i
        else:
            break
    return idx


def lut4(vals, gray, frame):
    """Per-frame 256-byte LUT, index (new << 4) | old, as onyx_get_waveform_allframes_4bit."""
    base = frame * gray * gray
    if gray == 16:
        return vals[base:base + 256]
    return [vals[base + (2 * n) * 32 + 2 * o] for n in range(16) for o in range(16)]


def main():
    args = sys.argv[1:]
    path = "work/fs/system/waveform/eink_waveform.wbf"
    if args and not args[0].startswith("--"):
        path = args.pop(0)
    d = open(path, "rb").read()
    h, temps, modes, table = parse(d)
    ntemps = h["trc"] + 1
    g = h["gray_num"]

    print("file: %s (%d bytes)" % (path, len(d)))
    print("name: %s" % h["name"])
    for k in ("checksum", "filesize", "serial", "run_type", "fpl_platform", "fpl_lot",
              "mode_version", "wf_version", "wf_subversion", "wf_type", "fpl_size", "mfg_code",
              "wf_revision", "frame_rate_hz", "vcom_offset", "xwia", "wmta", "fvsn", "luts",
              "mc", "trc", "awf", "eb", "sb", "gray_num"):
        v = h[k]
        print("  %-14s %s" % (k, ("0x%x (%d)" % (v, v)) if isinstance(v, int) else v))
    print("  cs1 %s, cs2 %s, temp table cs %s, crc32 %s" % (
        "ok" if h["cs1_ok"] else "BAD", "ok" if h["cs2_ok"] else "BAD",
        "ok" if h["temp_cs_ok"] else "BAD", "ok" if h["crc32_ok"] else "mismatch"))

    print("temperature ranges (%d):" % ntemps)
    for i in range(ntemps):
        print("  [%2d] %2d <= T < %2d C" % (i, temps[i], temps[i + 1]))

    names = WBF_NAMES_0x19 if h["mode_version"] == 0x19 else [""] * len(modes)
    print("modes (%d), frame counts per temperature range:" % len(modes))
    print("  mode  name   " + " ".join("%4d" % t for t in temps[:ntemps]))
    decoded = {}
    for m, row in enumerate(table):
        counts = []
        for t, p in enumerate(row):
            vals, ok = decode_frames(d, p, h["eb"], h["sb"])
            if not ok:
                raise ValueError("data checksum error mode %d temp %d" % (m, t))
            if len(vals) % (g * g):
                raise ValueError("size not multiple of %d, mode %d temp %d" % (g * g, m, t))
            decoded[m, t] = vals
            counts.append(len(vals) // (g * g))
        print("  %4d  %-6s " % (m, names[m] if m < len(names) else "")
              + " ".join("%4d" % c for c in counts))

    if h["mode_version"] == 0x19:
        print("driver logical mode -> wbf mode (wf_trans_info[7]):")
        for i, w in enumerate(TRANS_0x19):
            if w >= 0:
                print("  logical %d (%s) -> wbf %d" % (i, LOGICAL[i], w))

    if "--lut" in args:
        i = args.index("--lut")
        m = int(args[i + 1])
        t = temp_index(temps, ntemps, int(args[i + 2]))
        vals = decoded[m, t]
        nfr = len(vals) // (g * g)
        frames = [int(args[i + 3])] if len(args) > i + 3 else range(nfr)
        print("4-bit LUT, wbf mode %d, temp index %d, %d frames; rows new 0..15, cols old 0..15"
              % (m, t, nfr))
        for f in frames:
            lut = lut4(vals, g, f)
            print("frame %d:" % f)
            for n in range(16):
                print("  " + "".join(str(v) for v in lut[n * 16:n * 16 + 16]))


if __name__ == "__main__":
    main()
