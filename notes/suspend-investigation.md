# Suspend investigation (stock vs mainline)

Sources: live DT `notes/live/live.dts` (lpm-levels at line 8492, MPM at 8764), stock ELF `work/boot/vmlinux.elf` (decompiled suspend path in `work/decomp-suspend/`), `work/fs/vendor/bin/init.qcom.post_boot.sh`, mainline tree `~/linux` in `crema-build` (7.2.3, `.config`), `mainline/sdm636-onyx-poke3.dts`, `mainline/initramfs/init`, sdm660-mainline PR #228.

## Summary

- The pm_test `platform` "power-off" is most likely not a power-off. In the platform stage, genpd noirq switches off `usb_30_gdsc`. The legacy dwc3-qcom glue writes QSCRATCH only at probe (`qcom,select-utmi-as-pipe-clk` PIPE_UTMI_CLK bits, and the peripheral-mode VBUS valid override), so after resume USB never comes back. The `devices` stage does not run genpd noirq callbacks, so USB survives it. With USB dead there is no ACM or NCM shell, and the one-shot check in `mainline/initramfs/init` (`sleep 300` after boot, then `reboot -f` if the UDC is not `configured`) reboots into stock. That matches "comes back in stock 1 to 5 minutes later" and "RAM lost" (a software reboot does not keep ramoops). A real s2idle attempt looks the same: the board may well resume, but nothing shows it (e-ink, no USB).
- The same bug and fix are in sdm660-mainline PR #228 (Moto X4, SDM630, 2026-09-28): `usb_30_gdsc` `.pwrsts = PWRSTS_RET_ON`, as upstream already does for msm8996/msm8998 (commits 78a2f2a04fb5, 83fddbcc8337). s2idle with USB peripheral works there after this fix. No other bound driver on this board has a late or noirq callback that touches rails.
- Stock "mem" is a much deeper state than anything mainline can reach today. Stock enters PSCI system power collapse (state 0x42000343, inferred), flushes the RPM sleep set, and programs the MPM so the RPM can do XO shutdown and vdd-min. Mainline s2idle collapses at most CPUs and L2. It never requests the system level and has no MPM driver instance, so the RPM never sees the APSS asleep. That limits power savings, but it is not the cause of the failure.
- Mainline sdm630.dtsi cluster idle-state parameters (0x400000f2/f3/f4) do not match the stock or downstream PSCI state-ID encoding; the stock-equivalent values are listed below. Check the cpuidle `usage`/`rejected` counters before relying on them.

## Stock (msm-4.4) suspend

### lpm-levels (`qcom,lpm-levels`, `qcom,use-psci`)

Tree: `system` (CCI SPM, psci shift 8) contains the `pwr` cluster (CPUs 0-3, silver L2 SPM, shift 4) and the `perf` cluster (CPUs 4-7, gold L2 SPM, shift 4). The CPU levels use shift 0.

| Level | psci mode | Flags | Composite PSCI power_state (inferred) |
| --- | --- | --- | --- |
| cpu wfi | 1 | | plain WFI (level 0 does not call PSCI) |
| cpu ret | 2 | | 0x00000002 |
| cpu pc | 3 | is-reset | 0x40000003 |
| L2 wfi | 1 | default level | adds nothing |
| L2 dynret | 2 | min-child ret | 0x01000022 |
| L2 ret | 3 | min-child pc | 0x41000033 |
| L2 pc | 4 | is-reset, min-child pc | 0x41000043 |
| system wfi | 0 | default level | adds nothing |
| system pc | 3 | is-reset, notify-rpm, min-child L2 pc | 0x42000343 |

Encoding (from `psci_enter_sleep`, `get_cluster_id`, and the msm-4.4 source): state ID = cpu mode | L2 mode << 4 | system mode << 8, plus bit 30 if the CPU level is reset, plus bits 25:24 = number of cluster levels above default. Mainline agatti uses the same format (cluster PC 0x41000043).

- `init.qcom.post_boot.sh` (sdm660 branch) clears `lpm_levels.sleep_disabled` (set on the cmdline) and disables for idle: cpu ret, L2 dynret, L2 ret. Idle therefore uses only wfi, cpu pc, L2 pc and system pc.
- `lpm_suspend_ops` (for `mem`): `lpm_suspend_prepare` sets `suspend_in_progress` and calls `msm_mpm_suspend_prepare`. `lpm_suspend_enter` picks the deepest allowed CPU level, then `cluster_prepare(from_idle=0)` picks the deepest cluster and system levels (the non-boot CPUs are offline). For a `notify-rpm` level it calls `msm_rpm_enter_sleep` then `msm_mpm_enter_sleep`. Then `clock_debug_print_enabled`, then `psci_enter_sleep` issues `CPU_SUSPEND` through `arm_cpuidle_suspend`. PSCI `SYSTEM_SUSPEND` (0xc4000021) is only used for levels with a flag that this DT does not set.
- freeze (s2idle) goes through `lpm_cpuidle_enter`; the system level is still reachable from idle when all CPUs are down.

### RPM

- rpm-smd over GLINK. Sleep-set requests are buffered in the kernel (`tr_root`). `msm_rpm_enter_sleep` masks the GLINK RX interrupt and sends every dirty sleep-set request with the noirq API, checking acks every 24 messages. This happens only when a `notify-rpm` level is entered.
- Mainline sends sleep-set votes immediately (rpmpd, clk-smd-rpm, icc-rpm), so nothing needs flushing. qcom_smd-regulator votes only the active set. Not verified: whether the RPM applies active-set votes during sleep when there is no sleep-set vote.
- Stats: `qcom,rpm-stats` (base 0x200000, offset from 0x290014), `qcom,rpm-master-stats` at 0x778150 (APSS, MPSS, ADSP, CDSP, TZ).

### MPM (`qcom,mpm-v2`)

- vMPM at 0x7781b8 (RPM MSG RAM + 0x1b8), IPC through APCS GLB 0x17911008 bit 1, 96 pins, XO clock, IRQ SPI 171.
- `qcom,gic-map` (MPM pin, GIC SPI): (2, 216), (52, 275), (61, 209), (79, 379), (80, 380), (81, 379), (82, 380), (87, 358), (91, 519). The rest, including SPMI `periph_irq` SPI 326 and the TLMM summary SPI 208, is 0xff ("bypassed"). `msm_mpm_enable_irq_exclusive` ignores 0xff entries completely. A wake IRQ with no entry at all goes into an "unlisted" bitmap.
- `qcom,gpio-map` (MPM pin, GPIO): the same table as mainline `sdm660_mpm_map` in `pinctrl-sdm660.c`. Board-relevant entries: hall GPIO 105 = pin 85, touch IRQ GPIO 67 = pin 55.
- `msm_mpm_suspend_prepare`: if every wake IRQ is either mapped or bypassed, it drops the MPM XO clock vote so the RPM may do XO shutdown; otherwise it keeps XO on.
- `msm_mpm_enter_sleep`: writes the wake timer (the next timer, converted to 32 kHz ticks), the enable/edge/polarity bitmaps for the wake or enabled pins, then the IPC doorbell.
- So stock wake sources in `mem`: power key, RTC and charger over SPMI (MPM-bypassed; the hardware wakes on the PMIC interrupt without the MPM tracking it), hall GPIO 105 through MPM pin 85, USB QUSB2 DP/DM through pins 79-82.

### SPM/SAW

`qcom,spm-v2` at 0x17812000 (gold L2) and 0x17912000 (silver L2) are used for AVS and CPU rail control. Their low-power sequences are run by TZ in PSCI mode. There is also `qcom,mpm2-sleep-counter` at 0x10a3000. Mainline has no equivalent node and needs none (CPR/OSM handle the CPU rails).

### Late/noirq hooks in stock

`onyx_suspend_late`/`onyx_resume_early` (pad and LDO forcing, `notes/stock-kernel.md`), `sdhci_msm_suspend_noirq`, `i2c_msm_pm_sys_suspend_noirq`, `msm_hs_pm_sys_suspend_noirq`, `icnss_pm_suspend_noirq`, `qpnp_adc_tm_suspend_noirq`, `qpnp_vadc_suspend_noirq`. None of them has a mainline counterpart that matters here. The stock kernel has no genpd GDSCs (GDSCs are regulators there), so it never powers off the USB GDSC in noirq.

## Mainline (sdm660-mainline 7.2.3)

- Idle states: flat PSCI states in `sdm630.dtsi`: cpu ret 0x40000002, cpu pc 0x40000003, cluster 0x400000f2/f3/f4. No `power-domains` hierarchy, so the kernel runs in PSCI PC mode and CPU PM domains would be ALWAYS_ON. The cluster values put 0xf in the L2 nibble and have no affinity bits, which is not the stock encoding. Also, cpu ret has bit 30 set where stock does not. Whether TZ accepts them is unknown.
- `/sys/power/mem_sleep` shows only s2idle: TZ does not advertise PSCI `SYSTEM_SUSPEND` (`/sys/kernel/debug/psci` shows this).
- MPM: `CONFIG_QCOM_MPM` is not set and there is no node. `pinctrl-sdm660` already carries `sdm660_mpm_map`. `irq-qcom-mpm` (`qcom,mpm`, used by agatti and sm6375) only programs the MPM from its genpd `power_off`, which runs when the parent cluster PD powers off. That only happens in PSCI OSI mode, so on a PC-mode TZ it would never program anything. The binding values for sdm660 would be: vMPM `qcom,rpm-msg-ram` at 0x7781b8 size 0x1000, `mboxes = <&apcs_glb 1>`, IRQ SPI 171 rising, `qcom,mpm-pin-count = <96>`, and the gic-map pairs above.
- Stats: `sram@290000` `qcom,rpm-stats` (qcom_stats, `=m`, not in the initramfs). No rpm-master-stats node. Mainline's base 0x290000 plus a dynamic offset may not match stock's layout (base 0x200000); check the output for sanity.
- `CONFIG_QCOM_SPM=m` is for SAW regulators on older SoCs and is irrelevant here.

### Late/noirq callbacks of drivers bound on this board

Found by grepping the tree for `LATE_SYSTEM_SLEEP_PM_OPS`, `NOIRQ_SYSTEM_SLEEP_PM_OPS`, `.suspend_late`, `.suspend_noirq`.

| Phase | Driver | Effect |
| --- | --- | --- |
| late | `qcom-wdt` | stops the APSS watchdog if open (busybox `watchdog`), restarts it in resume_early |
| late | `bam_dma` (BLSP1/2 BAM) | `pm_runtime_force_suspend`: gates the BAM clock |
| noirq | genpd (`pmdomain/core.c`) | powers off domains whose devices are all suspended: `usb_30_gdsc` (a8f8800.usb glue, not wakeup, gdsc sets no ACTIVE_WAKEUP), `mdss` (already off), rpmpd cx/mx (sdhc_1, mdp, dsi0, mss virtual devices; already off-0 at runtime) |
| noirq | core | `suspend_device_irqs()` for all non-wakeup IRQs |

No late/noirq callbacks in: gdsc, rpmpd, qcom_smd-regulator, icc-rpm, clk-smd-rpm, gcc/mmcc, pinctrl-msm, spmi-gpio, spmi-pmic-arb, dwc3-qcom(-legacy), dwc3 core, sdhci-msm (`pm_runtime_force_suspend` in the normal phase), arm-smmu (normal phase), rtc-pm8xxx, pm8941-pwrkey, q6v5 remoteprocs, qcom_smbx, pmi8998_fg, leds-qcom-lpg, ath10k_snoc.

- The regulator core ignores `regulator-state-mem` for s2idle (`regulator_get_suspend_state` returns NULL for `PM_SUSPEND_TO_IDLE`), and qcom_smd-regulator has no set_suspend ops. The always-on list in our DTS is not touched by suspend.
- Nothing in this path writes PS_HOLD or PMIC PON registers. `qcom,pshold` and `qcom-pon` act only on restart and poweroff.
- `cpuidle_pause()` is not called for suspend-to-idle, so during the pm_test platform wait the CPUs keep using the normal cpuidle states.

## Explaining the observed symptoms

- devices stage OK: genpd noirq does not run, so the USB GDSC stays on.
- platform stage "power-off, RAM lost, stock 1 to 5 min later": USB dies at `usb_30_gdsc` off. Init's one-shot `sleep 300` check fires at 5 minutes after boot and runs `reboot -f`, which loses RAM. Predicted: the delay is 300 s minus the time the test started after boot, and if the test starts after 5 minutes of uptime, the board just stays up without USB.
- "hangs with USB still enumerated": after resume the controller runs but ep0 cannot be enabled (PR #228: "core fails to enable endpoint 0"). The host sees a device that no longer answers.
- Real `mem` with an RTC alarm, no response to the power key: same USB failure. Whether it actually woke is unknown, because nothing was observable.

## Web

- sdm660-mainline PR #228 ("sdm660: fix USB across system suspend and two suspend-time errors", open): 1) `usb_30_gdsc` `PWRSTS_RET_ON`, 2) dwc3-qcom: check HS-PHY L2 only for a host with wakeup (removes a false "HS-PHY not in L2" error per suspend), 3) u_serial: dequeue the console request only when queued (removes the "request ... was not queued" error). The maintainer (minlexx) confirms "the issue with USB dying after suspend is known". Tested with three s2idle cycles per change on the Moto X4. The companion board PR #225 has no MPM or idle-state changes.
- sdm660-mainline issue #96 (hangs) is GPU related, not suspend.
- GitHub searches for sdm660/sdm630 plus MPM, cpuidle or s2idle found nothing else. No exa tool was available in this session. The postmarketOS wiki, lore.kernel.org and pmOS GitLab were not readable (Anubis bot walls), so the whyred, lavender and tulip wiki pages were not checked.

## Experiments for the main session (in order)

1. Read-only baseline, no suspend:
   - `cat /sys/kernel/debug/psci`: OSI support and `SYSTEM_SUSPEND` support.
   - For each state: `grep . /sys/devices/system/cpu/cpu{0,4}/cpuidle/state*/{name,usage,rejected,time}` twice, 10 s apart. If the cluster states show zero usage or growing `rejected`, TZ rejects the 0x4000000fX params.
   - `cat /sys/kernel/debug/pm_genpd/pm_genpd_summary`: confirm that a8f8800.usb sits in `usb_30_gdsc`.
   - `cat /sys/kernel/debug/wakeup_sources` and `grep . /sys/bus/*/devices/*/power/wakeup 2>/dev/null | grep enabled`.
2. Confirm the USB explanation without rebuilding:
   - Kill init's 5-minute reboot: `pkill -f 'sleep 300'`, or check uptime is past 300 s.
   - Arm a heartbeat and a USB revival script:
     `(sleep 20; echo 255 > /sys/class/leds/blue:status/brightness; echo a8f8800.usb > /sys/bus/platform/drivers/dwc3-qcom-legacy/unbind; sleep 1; echo a8f8800.usb > /sys/bus/platform/drivers/dwc3-qcom-legacy/bind; sleep 3; g=/sys/kernel/config/usb_gadget/g1; echo "" > $g/UDC; echo $(ls /sys/class/udc | head -n1) > $g/UDC) &`
   - Then run `pmtest.sh platform`.
   - Signal: the LED turns on means the kernel resumed. The shell coming back means the USB GDSC was the only problem. If neither happens, long-press power (RAM is kept) and read `/sys/fs/pstore/console-ramoops-0` from stock. Needs `no_console_suspend` so the suspend-time prints reach pstore.
3. Build with the PR #228 GDSC change (`gcc-sdm660.c`: `usb_30_gdsc.pwrsts = PWRSTS_RET_ON`), optionally with its two log-noise fixes. Then repeat `pmtest.sh platform` with the reboot timer still disabled. Expected: USB comes back by itself.
4. Real s2idle with a minimal device set:
   - Stop the modem (`echo stop > /sys/class/remoteproc/remoteprocN/state`) and unload `ath10k_snoc`/`hci_uart`.
   - Keep the LED heartbeat after resume.
   - Arm the RTC alarm: `echo +15 > /sys/class/rtc/rtc0/wakealarm; echo mem > /sys/power/state`.
   - With USB plugged in, charger IRQs are wake sources and may abort or end the sleep early. Check `/sys/power/suspend_stats` and `/sys/power/pm_wakeup_irq` afterwards. Then test the power key and the hall sensor as wake sources.
   - Then add the modem and WiFi back one at a time.
5. Watchdog interplay: the watchdog is stopped from suspend_late to resume_early, which is fine. Only if a hang appears inside suspend, run a test with busybox `watchdog` killed (it writes the magic close) to tell a watchdog bite from a hang.
6. Idle-state sanity, only if step 1 showed the cluster states unused or rejected:
   - Override the sdm630 cluster states in the board DTS with stock encodings: cpu ret 0x00000002, L2 ret 0x41000033, L2 pc 0x41000043 (drop dynret; stock disables ret and dynret for idle).
   - Check the counters again, then check s2idle again.
   - Recovery if a state hangs the CPU: long-press power.
7. Measure power only after s2idle works:
   - Include `qcom_stats` in the initramfs and read the vmin/xosd counters before and after a suspend. They are expected to stay at 0 on mainline.
   - Battery current from the FG `current_now` across a long s2idle.

## Changes to try later (deeper sleep, riskier)

- System power collapse (stock `mem` equivalent): an s2idle-only deepest state with param 0x42000343. It is only safe with the MPM programmed (wake pins, and the wake timer so the RTC or next timer can wake it). Otherwise, after XO shutdown only bypassed sources could wake it, if any. mainline `irq-qcom-mpm` needs OSI mode (a cluster genpd with `power-domains = <&mpm>`, as in agatti.dtsi).
- If step 1 shows "OSI is supported": add `cpu_pdN` and `cluster_pd` domains with a cluster `domain-idle-state` of 0x41000043 and a system state of 0x42000343 under the MPM genpd, plus the `qcom,mpm` node with the values above. Then set `wakeup-parent = <&mpm>` on the TLMM and turn on `CONFIG_QCOM_MPM`.
- If OSI is not supported: the MPM would need a different trigger. For example, program it from a CPU PM `CPU_CLUSTER_PM_ENTER` notifier on the last CPU, or from s2idle `prepare_late`. That is new driver work.
- Also compare RPM behavior for regulators voted only in the active set, and add `qcom,rpm-master-stats` (0x778150) to see whether the APSS master reaches sleep.
- Not needed for suspend to work: deleting idle states, keeping rpmpd or regulators always on, or stubbing other noirq callbacks. Nothing found points at them.
