#!/bin/sh
# On-device verification of the stock update engine against tools/epd_ref.py.
# Needs a rooted stock Android with SurfaceFlinger stopped (adb shell su -c stop).
# usage: run_tests.sh OUTDIR {build,dither,merge,collision}...
set -e
R=$(cd "$(dirname "$0")/../.." && pwd)
O=$1
shift
mkdir -p "$O/pat"
D=/data/local/tmp

dev() {
	printf 'cd %s\n%s\n' "$D" "$1" > "$O/run.sh"
	adb push "$O/run.sh" $D/run.sh > /dev/null 2>&1
	adb shell "su -c 'sh $D/run.sh'"
}

pull() {
	rm -rf "$O/$1"
	mkdir -p "$O/$1"
	for f in $(adb shell "ls $D/cap-*.bin" | tr -d '\r'); do
		adb pull "$f" "$O/$1/$(basename "$f" | sed 's/^cap-//')" > /dev/null 2>&1
	done
}

# ebctest capture sequence: types 0 (gray), 1 (16-bit working buffer), 6 (merge input)
cap() {
	dev "rm -f cap-*.bin; ./ebctest capstart 0x43 10 , $1 , capget 0 $2 cap-s0 , capget 1 $2 cap-s1 , capget 6 $2 cap-s6 , capstop"
}

for t in "$@"; do
	case $t in
	build)
		orb -m crema-build bash -c "cd $R && gcc -O2 -Wall -static -o $O/ebctest stock/ebctest/ebctest.c"
		adb push "$O/ebctest" $D/ebctest > /dev/null
		dev "chmod 755 ebctest"
		python3 "$R/stock/ebctest/patterns.py" "$O/pat"
		python3 -c "import numpy as np; np.array([255 - i for i in range(256)], np.uint8).tofile('$O/pat/ginv.tab')"
		for f in "$O"/pat/*; do adb push "$f" $D/ > /dev/null 2>&1; done
		;;
	dither)
		# Y1 (DU), Y4 (GC16), gamma without and with Y4; all full-screen
		cap "load grad.rgba , upd 0 0 1448 1072 1 1 0x22000 3001 , wait 3001 , upd 0 0 1448 1072 2 1 0x24000 3002 , wait 3002 , gamma ginv.tab , upd 0 0 1448 1072 2 1 0x20000 3003 , wait 3003 , upd 0 0 1448 1072 2 1 0x24000 3004 , wait 3004 , gamma off" 4
		pull dither
		python3 "$R/stock/ebctest/check_dither.py" "$O/pat" "$O/dither"
		;;
	merge)
		cap "load white.rgba , upd 0 0 1448 1072 2 1 0x20000 4001 , wait 4001 , load p1.rgba , upd 100 103 50 40 2 0 0x20000 4002 , wait 4002 , load p2.rgba , upd 300 203 60 30 1 0 0xa0000 4003 , wait 4003 , load p3.rgba , upd 500 500 16 8 4 0 0x20000 4004 , wait 4004 , upd 500 500 16 8 4 0 0x20000 4005 , wait 4005" 5
		pull merge
		python3 "$R/stock/ebctest/check_merge.py" merge "$O/pat" "$O/merge"
		;;
	collision)
		cap "load white.rgba , upd 0 0 1448 1072 2 1 0x20000 5001 , wait 5001 , load c1.rgba , upd 600 600 200 100 2 0 0x20000 5002 , sleep 60 , load c2.rgba , upd 650 700 200 100 2 0 0x20000 5003 , wait 5003 , wait 5002" 4
		pull collision
		python3 "$R/stock/ebctest/check_merge.py" collision "$O/pat" "$O/collision"
		;;
	reagl)
		# GC16 full (capture a), GLR16 partial with capture off, GC16 partial elsewhere
		dev "rm -f cap-*.bin; ./ebctest capstart 0x2 4 , load white.rgba , upd 0 0 1448 1072 2 1 0x20000 6001 , wait 6001 , capget 1 1 cap-s1-a , capstop , load text.rgba , upd 100 103 50 40 5 0 0x20000 6002 , wait 6002 , capstart 0x2 4 , upd 900 1300 16 16 2 0 0x20000 6003 , wait 6003 , capget 1 1 cap-s1-b , capstop"
		pull reagl
		python3 "$R/stock/ebctest/check_reagl.py" "$O/pat" "$O/reagl"
		;;
	frames)
		# scanout frames of a GC16 partial update (legacy capture type 2)
		dev "rm -f cap-*.bin; ./ebctest capstart 0x2 4 , load white.rgba , upd 0 0 1448 1072 2 1 0x20000 7101 , wait 7101 , sleep 800 , load fr.rgba , upd 10 0 1448 60 2 0 0x20000 7102 , sleep 20 , fstart , wait 7102 , sleep 800 , fget 80 cap-fr , fstop , capget 1 2 cap-cap-w , capstop"
		pull frames
		python3 "$R/stock/ebctest/check_frames.py" "$R/work/fs/system/waveform/eink_waveform.wbf" "$O/pat" "$O/frames" 2 24 10 0 1448 60 | tail -3
		;;
	esac
done
