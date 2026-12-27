#!/usr/bin/env python3
# Print device tree nodes whose path matches a regex, annotating phandle references.
# usage: dtnode.py <file.dts> <path regex>...
import re
import sys

lines = open(sys.argv[1]).read().split('\n')
stack = []
phandles = {}
for line in lines:
    s = line.strip()
    m = re.match(r'(?:[\w]+:\s+)?([\w,@.+-]+|/) \{', s)
    if m:
        stack.append(m[1])
        continue
    if s == '};':
        if stack:
            stack.pop()
        continue
    m = re.match(r'phandle = <(0x[0-9a-f]+)>', s)
    if m:
        phandles[int(m[1], 16)] = '/'.join(stack[1:])


def annotate(line):
    names = []
    for h in re.findall(r'0x[0-9a-f]+', line):
        p = phandles.get(int(h, 16))
        if p and int(h, 16) > 2:
            names.append(f'{h}={p.split("/")[-1]}')
    return line + ('    // ' + ' '.join(names) if names and ('supply' in line or 'gpio' in line or 'pinctrl-' in line or 'clocks' in line or '-parent' in line) else '')


patterns = [re.compile(p) for p in sys.argv[2:]]
stack = []
depth_printing = None
for line in lines:
    s = line.strip()
    m = re.match(r'(?:[\w]+:\s+)?([\w,@.+-]+|/) \{', s)
    if m:
        stack.append(m[1])
        path = '/'.join(stack[1:])
        if depth_printing is None and any(p.search(path) for p in patterns):
            depth_printing = len(stack)
            print(f'// {path}')
    if depth_printing is not None:
        print(annotate(line))
    if s == '};' and stack:
        if depth_printing == len(stack):
            depth_printing = None
            print()
        stack.pop()
