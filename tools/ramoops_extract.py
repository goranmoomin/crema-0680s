#!/usr/bin/env python3
# Extract ramoops zones (stock/mainline layout at 0x9f800000) from a DDR dump starting at 0x80000000.
# usage: ramoops_extract.py <DDRCS0_0.BIN>
import struct
import sys

BASE = 0x9f800000 - 0x80000000
zones = [("dmesg0", 0, 0x20000), ("dmesg1", 0x20000, 0x20000), ("console", 0x40000, 0x20000),
         ("ftrace", 0x60000, 0x10000), ("pmsg", 0x70000, 0x10000)]
with open(sys.argv[1], "rb") as f:
    for name, off, size in zones:
        f.seek(BASE + off)
        z = f.read(size)
        if len(z) < 12:
            print(f"== {name}: truncated ({len(z)} bytes)")
            continue
        sig, start, used = struct.unpack_from("<III", z)
        if sig != 0x43474244:
            print(f"== {name}: no signature ({sig:#x})")
            continue
        data = z[12:]
        if used > len(data) or start > len(data):
            print(f"== {name}: invalid bounds (start {start}, used {used}, cap {len(data)})")
            continue
        # circular buffer: oldest data starts at 'start' once it has wrapped
        text = data[start:used] + data[:start] if used == len(data) else data[:used]
        print(f"== {name}: start {start} size {used}")
        print(text.decode(errors="replace"))
