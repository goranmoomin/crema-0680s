#!/usr/bin/env python3
"""Read data from work/boot/vmlinux.elf by virtual address or symbol.

usage: elfread.py <sym|0xaddr> [len] [u8|u32|u64|str]
"""
import struct
import subprocess
import sys

ELF = __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "work/boot/vmlinux.elf")


def load():
    data = open(ELF, "rb").read()
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3a)
    secs = []
    for i in range(shnum):
        off = shoff + i * shentsize
        _, typ, _, addr, foff, size = struct.unpack_from("<IIQQQQ", data, off)
        if addr and typ != 8:
            secs.append((addr, foff, size))
    return data, secs


DATA, SECS = load()


def read(va, n):
    for addr, foff, size in SECS:
        if addr <= va < addr + size:
            return DATA[foff + va - addr:foff + va - addr + n]
    raise ValueError(hex(va))


def sym(name):
    out = subprocess.run(["nm", ELF], capture_output=True, text=True).stdout
    for line in out.splitlines():
        p = line.split()
        if len(p) == 3 and p[2] == name:
            return int(p[0], 16)
    raise KeyError(name)


if __name__ == "__main__":
    a = sys.argv[1]
    va = int(a, 16) if a.startswith("0x") else sym(a)
    n = int(sys.argv[2], 0) if len(sys.argv) > 2 else 64
    fmt = sys.argv[3] if len(sys.argv) > 3 else "u32"
    b = read(va, n)
    if fmt == "str":
        print(b.split(b"\0")[0].decode(errors="replace"))
    else:
        w = {"u8": 1, "u32": 4, "u64": 8}[fmt]
        c = {"u8": "B", "u32": "I", "u64": "Q"}[fmt]
        vals = struct.unpack("<%d%s" % (n // w, c), b[:n // w * w])
        for i in range(0, len(vals), 8 // w * 2 if w < 8 else 2):
            chunk = vals[i:i + (8 // w * 2 if w < 8 else 2)]
            print("%x: %s" % (va + i * w, " ".join("%0*x" % (w * 2, v) for v in chunk)))
