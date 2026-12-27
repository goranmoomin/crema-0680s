#!/bin/sh
# Suspend test: pmtest.sh <pm_test level | none> [rtc wake seconds]
# The blue LED lights after resume, as a marker when USB does not come back.
if [ -z "$1" ]; then
	echo "usage: pmtest.sh <pm_test level | none> [rtc wake seconds]" >&2
	exit 1
fi
sleep 2
echo 1 > /sys/power/pm_debug_messages
echo 1 > /sys/power/pm_print_times
echo 0 > /sys/class/leds/blue:status/brightness
if ! echo "$1" > /sys/power/pm_test; then
	echo "pmtest.sh: invalid pm_test level '$1'" >&2
	exit 1
fi
if [ -n "$2" ]; then
	echo 0 > /sys/class/rtc/rtc0/wakealarm
	if ! echo "+$2" > /sys/class/rtc/rtc0/wakealarm; then
		echo "pmtest.sh: failed to arm RTC wakealarm" >&2
		exit 1
	fi
fi
echo mem > /sys/power/state
echo "$1 ret=$? $(cat /proc/uptime)" >> /tmp/pmt.log
echo 255 > /sys/class/leds/blue:status/brightness
