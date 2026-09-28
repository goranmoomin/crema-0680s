#!/bin/sh
# Build an out-of-tree module for the stock Onyx 4.4 kernel inside crema-build.
# usage: orb -m crema-build sh stock/build.sh <dir under stock/>
set -e
R=$(cd "$(dirname "$0")/.." && pwd)
B=/tmp/stockmod-$1
rm -rf "$B"
cp -r "$R/stock/$1" "$B"
cp "$R/work/stockmod/Module.symvers" ~/linux-4.4.194/Module.symvers
make -s -C ~/linux-4.4.194 ARCH=arm64 HOSTCFLAGS="-std=gnu89 -fcommon" KCFLAGS="-mcmodel=large -Wno-error" M="$B" modules
for ko in "$B"/*.ko; do
	n=$(basename "$ko" .ko)
	strip --strip-debug -o "$B/$n-nodebug.ko" "$ko"
	python3 "$R/stock/fixko.py" "$B/$n-nodebug.ko" "$R/work/stockmod/$n-stock.ko"
done
for c in "$B"/*.c; do
	grep -q 'int main' "$c" && gcc -O2 -Wall -static -o "$R/work/stockmod/$(basename "$c" .c)" "$c"
done
ls -l "$R"/work/stockmod/*-stock.ko
