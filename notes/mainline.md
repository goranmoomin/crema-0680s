# Mainline bring-up

Kernel: sdm660-mainline `qcom-sdm660-7.2.y` (Linux 7.2.3), cloned in the OrbStack machine `crema-build` at `~/linux`.

- Device tree: `mainline/sdm636-onyx-poke3.dts`. Config fragment on top of `sdm660_defconfig`: `mainline/poke3.config`.
- Build: `orb -m crema-build sh mainline/build.sh` (kernel + DTB) or `... build.sh dtb` (DTB and initramfs only). Output: `work/mainline/boot-mainline.img` (boot image v0, `Image.gz` + appended DTB, busybox initramfs from `mainline/initramfs/init`).
- Boot: `tools/poke-boot` (reboots from stock Android or our initramfs into fastboot, then `fastboot boot`). Nothing is flashed.
- No `earlycon`/serial console: nothing is connected to the UART, and earlycon racing `msm_serial` probe caused an SError reset.
- Shell: `tools/pokesh '<cmd>'` over the USB ACM serial port (`/dev/cu.usbmodemCREMA*`). NCM network: reader 172.16.42.1, Mac gets 172.16.42.2 by DHCP.
- macOS asks to allow the new USB accessory the first time.
- If no host has configured the gadget for 5 minutes, init reboots back to stock (`touch /tmp/no-usb-reboot` disables that, for suspend tests).
- When the ACM serial shell hangs (a stuck command), telnet to 172.16.42.1 still works: `echo b > /proc/sysrq-trigger` reboots. `tools/push <local> <remote>` copies a file over the network.
- Patches in `mainline/patches/`: 0002 LM3630A full-scale current, 0003 qcom_smbx charge current cap, 0004 USB GDSC retention, 0005 ath10k WCN3990 vdev down after stop, 0006 TPS65185 wait after WAKEUP, 0007 `mdp_clk_src` with `clk_rcg2_shared_ops` (the DPU sets its rate before enabling it). 0001 (stock DSI PHY timings from DT) was dropped: mainline's own timings work.

## Stock reference

- `notes/stock-kernel.md`: Onyx kernel drivers outside the EPD path (hall, suspend GPIO/regulator lists, sleep depths, charging wake lock, LM3630A current).
- `notes/stock-userspace.md`: Android side (e-ink update requests and ioctls, frontlight sysfs, sleep policy, LEDs, panel SPI flash layout).
- `notes/connectivity.md`: WCN3990 WiFi and Bluetooth on stock and mainline.
- `notes/epdc-engine.md`: stock e-ink update engine (gray conversion, gamma, dithering, merge and collision rules, REAGL), verified bit-exact against stock captures; model in `tools/epd_ref.py`, test harness in `stock/ebctest/`.
- `notes/epd-driver-design.md`: prior art and architecture options for the e-ink driver; `notes/epd-ecosystem.md`: what KOReader, FBInk, the vendor APIs and Wayland compositors need from it.
- `notes/firmware.md`: XBL/ABL/RPM/TZ/PMIC survey (boot keys, reset timings, off-mode charging, SPMI ownership).
- `notes/power.md`: battery, charger, LEDs, keys, frontlight and sleep; `notes/suspend-investigation.md`: stock suspend path and mainline s2idle.

## Debugging

- The stock ABL picks our DTB via `qcom,msm-id = <345 0>`, `qcom,board-id = <8 0>` and the stock `qcom,pmic-id`.
- ABL always appends ` skip_initramfs rootwait ro init=/init root=/dev/dm-0 dm=...` to the command line. The sdm660-mainline kernel option `CONFIG_CMDLINE_DROP_DANGEROUS_ANDROID_OPTIONS` rewrites those to `_oot=`, `_nit=`, `_kip_initramfs`, so avoid parameter names containing `init` or `root` (`notes/firmware.md`).
- ramoops at 0x9f800000 uses the same layout as stock. After a hang, a power-button reset keeps RAM and stock Android shows the log in `/sys/fs/pstore/console-ramoops-0`. Software reboots and panic reboots are cold resets (PON: 'Hard Reset and cold boot') and lose RAM, even with `reboot=warm` on the command line (tested; the restart goes through PSCI/TZ or `msm-restart`). Boot with `panic=0` to keep a crashed kernel in place for a long-press reset.

## Status

| Block | Status | Notes |
| --- | --- | --- |
| Boot, SMP (8 CPUs), RAM (1683 MiB usable) | works | |
| CPU frequency | none | no CPU clock or cpufreq driver: Silver cores (cpu0, 5-7) stay at 1.38 GHz and Gold cores (cpu1-4) at 600 MHz as the bootloader leaves them (dependent-add loop per core) |
| RPM regulators | works | pm660l l4 must not be a fixed 2.95 V (probe fails with -EINVAL) |
| eMMC | works | `mmcblk1`, 48 partitions |
| USB gadget | works | peripheral only, ACM + NCM |
| Power key | works | KEY_POWER press/release via `pm8941_pwrkey` (tested) |
| Hall sensor | probes | `gpio-keys` SW_LID on GPIO 105, reads high (open); not tested with a magnet. Stock sends KEY_POWER on close and KEY_WAKEUP on open instead |
| I2C buses 4, 6, 8 | works | |
| LM3630A frontlight | works | `ti,lm3630a`, enable GPIO 76; bank A (`frontlight-a`) is warm, bank B (`frontlight-b`) is cool; full-scale current 12.5 mA like stock via `led-max-microamp` (patch 0002; mainline hardcodes 28.25 mA) |
| FT5436 touch | works | `edt-ft5x06` as `focaltech,ft5426`; supplies via GPIO 61/62 load switches. In portrait raw X is left to right (0..1448), raw Y top to bottom (0..1072); measured with edge drags: X 0..1447, Y 8..1068 |
| TC358762 | works | `panel-onyx-epd` (`mainline/drivers/`) powers it up and writes stock's I2C init table; epdtest sleeps and wakes it (SYSPMCTRL) around updates; IDREG 0x6200 |
| TPS65185 | works | mainline `ti,tps65185` (patch 0006: wait after WAKEUP before the first I2C access); outputs switched from userspace through `regulator-output` nodes `/sys/devices/platform/epd-{v3p3,vposneg,vcom}-output/state`; VCOM -2.23 V from EEPROM (VCOM1 0xdf); temperature in hwmon `tps65185` (200 ms per read, no nINT); UPSEQ1/DWNSEQ1 at chip defaults, see `notes/display-bringup.md` |
| DSI to TC358762 | works | bridge receives HS data once the DSI clock is non-continuous; see `notes/display-bringup.md` |
| E-ink display | works (userspace frames) | `epdtest` plays INIT and GC16 (full-screen images, test card) at 85 Hz with a software TE on GPIO 53; frame words need the control signals in the low byte; see `notes/display-bringup.md`. The Rust library `userspace/epd` runs partial and full updates with any waveform, and `hwdemo` draws with touch on it; see `notes/epd-library.md` |
| Charger (PM660 SMB2) | works | `qcom,pm660-charger` (module `qcom_smbx`), detects SDP/CDP/DCP; fast charge current 750 mA like stock (patch 0003; the driver wrote 1.95 A); no USB-PD or HVDCP |
| Fuel gauge (PM660 FG gen3) | works | `qcom,pmi8998-fg` (module `pmi8998_fg`), battery 1500 mAh, 3.4 to 4.35 V (`simple-battery` node from stock's profile) |
| Power button LED | works | PM660L LPG: `red:charging` (channel 3, trigger `qcom-battery-charging`), `blue:status` (channel 1); green (channel 2) not populated |
| WiFi (WCN3990) | works | modem remoteproc + ath10k_snoc; needs `diagsink`; `wifi-up <ssid> <psk>`; about 230 Mbit/s; disconnect crash fixed (patch 0005); suspend needs WoWLAN (firmware crashes restoring the association otherwise); see `notes/connectivity.md` |
| Bluetooth (WCN3990) | works | needs ath10k up first (`wifi-up`, then `modprobe hci_uart`), address from DT `local-bd-address`; see `notes/connectivity.md` |
| Watchdog | added | APSS watchdog at 0x17817000 (`qcom,kpss-wdt`), petted by busybox `watchdog` from init; soft lockup and hung task panic |
| Suspend (s2idle) | works | wakes on RTC alarm and power key, USB resumes (patch 0004, USB GDSC retention); idle states as stock's lpm-levels (L2 power collapse 0x41000043, 99 % residency when idle); no system power collapse yet; see `notes/power.md` |
| Audio | none | no speaker on this model (stock DT `onyx,audio-no-spk`); only USB-C audio |

## Next steps

- E-ink: Stage 0 of `notes/epd-driver-design.md` is done (GPIO 43 once per update, GPIO 53 software TE per frame), and the engine exists as a Rust library (`notes/epd-library.md`); next the daemon around it, then optionally the kernel (`notes/epd-driver-design.md`, spec in `notes/epdc-engine.md`). The TPS65185 outputs are still switched from userspace, so nothing turns them off if the process is killed with SIGKILL; the display driver or daemon should own them.
- CPU clocks and cpufreq (Gold cores are stuck at 600 MHz); the e-ink engine budget depends on it.
- Deeper sleep: OSI CPU/cluster power domains plus the MPM for stock's system power collapse; stock's `mem` pin and rail cuts (`notes/power.md`, `notes/suspend-investigation.md`).
- WLAN firmware crash when mac80211 restores an association after restart or resume without WoWLAN (`notes/connectivity.md`).
- Hall sensor with a magnet; decide between SW_LID and stock's KEY_POWER/KEY_WAKEUP.
- A proper postmarketOS device package: rootfs instead of the busybox initramfs, the modules and firmware, the diag sink as a service.
