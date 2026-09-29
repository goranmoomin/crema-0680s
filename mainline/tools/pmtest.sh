# Suspend test: pmtest.sh <pm_test level | none> [rtc wake seconds]
# The blue LED lights after resume, as a marker when USB does not come back.
sleep 2
echo 1 > /sys/power/pm_debug_messages
echo 1 > /sys/power/pm_print_times
echo 0 > /sys/class/leds/blue:status/brightness
echo $1 > /sys/power/pm_test
[ -n "$2" ] && echo +$2 > /sys/class/rtc/rtc0/wakealarm
echo mem > /sys/power/state
echo "$1 ret=$? $(cat /proc/uptime)" >> /tmp/pmt.log
echo 255 > /sys/class/leds/blue:status/brightness
