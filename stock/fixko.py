#!/usr/bin/env python3
"""Adapt a module built against vanilla 4.4.194 to the stock Onyx kernel.

Stock's struct module has exit at 0x2e8 (vanilla: 0x2a0), and the stock kernel
is patched to accept any module ending in the signature marker.
usage: fixko.py in.ko out.ko
"""
import struct
import sys

d = bytearray(open(sys.argv[1], 'rb').read())
shoff, = struct.unpack_from('<Q', d, 0x28)
shentsize, shnum, shstrndx = struct.unpack_from('<HHH', d, 0x3a)
secs = [struct.unpack_from('<IIQQQQIIQQ', d, shoff + i * shentsize) for i in range(shnum)]
stroff = secs[shstrndx][4]
name = lambda s: d[stroff + s[0]:d.index(b'\0', stroff + s[0])].decode()
for s in secs:
    if name(s) == '.rela.gnu.linkonce.this_module':
        for off in range(s[4], s[4] + s[5], 24):
            r_offset, = struct.unpack_from('<Q', d, off)
            if r_offset == 0x2a0:
                struct.pack_into('<Q', d, off, 0x2e8)
                print('moved exit relocation to 0x2e8')
d += b'~Module signature appended~\n'
open(sys.argv[2], 'wb').write(d)
