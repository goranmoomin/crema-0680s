# Power management

Stock details are in `notes/stock-kernel.md` (drivers, suspend lists) and `notes/stock-userspace.md` (sleep policy). This note is the summary plus the mainline state.

## Battery and charger

- Battery: 1500 mAh Li-ion, profile `4616355_idea_h6630_cholipow_1500mah_pm660_averaged_masterslave_jul8th2020`, ID resistor 100 kOhm.
- Stock limits: float 4.35 V, cutoff 3.4 V, recharge 4.3 V, charge termination 100 mA, fast charge current 750 mA (`qcom,fcc-max-ua`).
- PM660 SMB2 charger, PM660 FG gen3 fuel gauge, RRADC.
- Stock registers while charging from the Mac (a USB-PD source, 3 A input vote):
  - `0x1061` FAST_CHARGE_CURRENT_CFG 0x1e (750 mA, 25 mA steps)
  - `0x1070` FLOAT_VOLTAGE_CFG 0x73 (4.35 V)
  - `0x1370` USBIN_CURRENT_LIMIT_CFG 0x78 (3 A)
- Stock's FCC votable is broken (`BATT_PROFILE_VOTER v=-22000`), so the 750 mA comes from elsewhere in its init.
- Onyx additions: `onyx,hold-wakeup-in-charging` (wake lock `onyx_charging_lock` while USB is in, so it never sleeps while charging), and a bad-HVDCP workaround that forces 5 V.

Mainline:
- `pm660_charger` (`qcom_smbx`) and `pm660_fg` (`pmi8998_fg`), with a `simple-battery` node carrying stock's limits. Both are modules, loaded by init.
- Patch 0003: `qcom_smbx` always wrote 1.95 A into `0x1061` at the end of probe. It now caps that at `constant-charge-current-max-microamp` (750 mA), and verified `0x1061` = 0x1e. The driver also uses that value as the DCP input limit.
- The float voltage register reads 0x74 (4.3575 V, 7.5 mV above stock's 0x73): the driver's formula rounds up.
- No USB-PD or HVDCP: SDP 500 mA, CDP 1.5 A (the Mac port), DCP 750 mA input.
- A spurious FG interrupt (`spmi cleanup_irq ... per=0x40`) appears a few minutes after boot; the arbiter disables it.

## LEDs and keys

- The power button LED is the PM660L RGB block: red on LPG channel 3, blue on channel 1, green (channel 2) not fitted. Stock caps the LED PWM duty at 5 %.
- Stock policy: red while charging, red blinking when low, blue when full.
- Mainline: `red:charging` with trigger `qcom-battery-charging`, and `blue:status`.
- Keys: power only (PM660 KPDPWR), plus the hall cover sensor on GPIO 105. Stock turns cover close into KEY_POWER and cover open into KEY_WAKEUP, both wrapped in Alt; the sensor is powered by PM660L BOB.
- Mainline: `pm8941_pwrkey` works (tested); hall is a `gpio-keys` SW_LID; BOB is always-on (3.6 V, see `notes/connectivity.md`).

## Frontlight

- Stock programs the LM3630A full-scale current to 0x0a (12.5 mA), boost 0x58, exponential mapping.
- The framework writes 0 to 255 per channel to `/sys/class/backlight/warm` and `/sys/class/backlight/white`, using 75 to 255 in the UI.
- Mainline hardcoded 0x1f (28.25 mA). Patch 0002 adds `led-max-microamp` per bank; the DT sets 12500, and the chip's registers 0x05/0x06 read 0x0a like stock.

## Sleep

Stock (patched framework writes `/sys/power/autosleep` itself):
- `freeze` 3 s after the last input: the image stays on the panel, the frontlight stays on, and touch can wake it.
- `mem` on the power key or the screen-off timeout: frontlight off first, optionally Wi-Fi/BT off. Onyx's `onyx_power_hs` then forces pins and LDOs off: onyx-vsys (GPIO 40), frontlight enable (76), the touch load switches (61/62), pm660 L10/L11 and pm660l L3. See the tables in `notes/stock-kernel.md`.
- Only the power key, the cover and alarms wake it.

Mainline (only s2idle is offered): works.
- `pm_test` `freezer`, `devices` and `platform` pass. `processors` and `core` do not apply to s2idle.
- A real `echo mem > /sys/power/state` suspends and resumes. Note that dmesg time does not advance during s2idle; `/proc/uptime` (boottime) does. With Wi-Fi up it needs WoWLAN enabled (`notes/connectivity.md`); without it the WLAN firmware crashes while restoring the association after resume. The PM660 RTC alarm (IRQ 105 `pm8xxx_rtc_alarm`) and the power key (IRQ 109 `pm8941_pwrkey`) both wake it, and USB comes back. The hall sensor is untested (no magnet).
- The fix was patch 0004: `usb_30_gdsc` in retention (`PWRSTS_RET_ON`, as msm8996/msm8998 and sdm660-mainline PR #228). Before it:
  - genpd powered the USB GDSC off in the noirq phase, which lost dwc3-qcom's probe-time QSCRATCH setup, so USB never came back after resume.
  - Init's old "no USB host after 300 s, reboot" check then rebooted to stock (a cold reset, so no ramoops), which looked like a power-off.
  - The first real suspend attempt hung for the same reason.
- Init's USB check is now "5 minutes without a configured host"; `touch /tmp/no-usb-reboot` disables it.
- CPU idle: TZ rejected the `sdm630.dtsi` cluster parameters (0x400000f2/f3/f4). `cluster-sleep-0` had about 3.5 million rejections, and during s2idle the gold cluster state was "entered" 588k times, bouncing straight back out. The board DTS now mirrors stock's lpm-levels:
  - CPU retention and L2 (dynamic) retention are disabled.
  - The remaining cluster state uses stock's composite state 0x41000043 (L2 power collapse).
  - Result: CPU0 and CPU4 spend about 29.8 of every 30 s idle in cluster power collapse with no rejections, and s2idle still wakes on the RTC alarm.
  - CPU-only power collapse (0x40000003) is still rejected now and then; it falls back to WFI.
- s2idle only reaches L2 power collapse, not stock's system power collapse (0x42000343: XO shutdown and VDD min through the RPM sleep set and the MPM). The boot log says `psci: OSI mode supported`, so the upstream route (OSI CPU/cluster power domains plus a `qcom,mpm` node, as agatti) looks possible; see `notes/suspend-investigation.md`. `/sys/kernel/debug/psci`: PSCI 1.0, OSI supported, extended StateID format, SET_SUSPEND_MODE supported; the kernel's switch to PC mode fails (`failed to set PC mode: -3`), so TZ stays in OSI mode, which explains rejected cluster requests from non-last CPUs.
- Nothing yet applies stock's `mem` pin and rail cuts (onyx-vsys, frontlight, touch switches, L10/L11); the drivers' own suspend paths only partly cover them.
- Tools: `mainline/tools/pmtest.sh <level|none> [rtc seconds]` (lights the blue LED after resume); the kernel has `PM_DEBUG`, `PM_SLEEP_DEBUG` and `no_console_suspend`. With `panic=0` a crashed kernel stays put, and a long power press (warm reset) keeps ramoops.

## Hangs and recovery

- Init arms the APSS watchdog (`qcom,kpss-wdt` at 0x17817000), petted by busybox `watchdog`.
- The kernel panics on soft lockups and hung tasks (`panic=5`).
- A hang in s2idle is not covered, because the watchdog is stopped during suspend.
- Long-pressing the power button: after about 12 s the button LED turns purple (red and blue, set outside Linux), and holding on resets (PMIC keypad reset, warm: RAM and ramoops survive).
- When the ACM serial shell dies, the telnet shell on 172.16.42.1 may still work (`echo b > /proc/sysrq-trigger` reboots).
