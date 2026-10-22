# Unattended sleep measurement on battery: sleeptest.sh [log]
# Unplug USB when the blue LED turns off; replug when it lights again.
# Logs the RPM sleep counters, the system domain and the battery current
# while idle, across two RTC-woken s2idle cycles and one woken by the power key.
log=${1:-/tmp/sleeptest.log}
led=/sys/class/leds/blue:status/brightness
touch /tmp/no-usb-reboot
modprobe qcom_stats
modprobe rpm_master_stats
mount -t debugfs none /sys/kernel/debug 2>/dev/null
bat=$(grep -l Battery /sys/class/power_supply/*/type | head -n1)
bat=${bat%/type}
snap() {
	echo "== $1 $(cat /proc/uptime)" >> $log
	echo "current_now $(cat $bat/current_now) voltage_now $(cat $bat/voltage_now) status $(cat $bat/status)" >> $log
	for f in /sys/kernel/debug/qcom_stats/*; do
		echo "$(basename $f) $(grep -E 'Count|Accumulated' $f | tr '\n' ' ')" >> $log
	done
	tail -n1 /sys/kernel/debug/pm_genpd/power-domain-system/idle_states >> $log
	for m in /sys/kernel/debug/qcom_rpm_master_stats/*; do
		echo "$(basename $m) $(grep -E 'XO shutdown count|Shutdown count|Active cores' $m | tr -s '\t\n' '  ')" >> $log
	done
}
: > $log
echo 0 > $led
sleep 30
snap unplugged
for i in 1 2 3 4 5 6; do
	sleep 30
	snap idle$i
done
for i in 1 2; do
	echo +60 > /sys/class/rtc/rtc0/wakealarm
	echo mem > /sys/power/state
	snap rtc$i
	sleep 5
done
echo mem > /sys/power/state
snap powerkey
echo "wakeup irq $(cat /sys/power/pm_wakeup_irq)" >> $log
echo 255 > $led
