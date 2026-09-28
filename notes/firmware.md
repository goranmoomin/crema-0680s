# Boot and system firmware (v1.0.17)

Static analysis of the partition dumps in `backup/partitions/`. Extracted files, Ghidra projects, decompiled C and helper scripts are in `work/firmware-re/` (layout at the end). Nothing here was tested on the device.

## Summary

- Onyx rebuilt only the boot chain pieces: XBL (UEFI, built 2021-08-02 on host `huanggq-vm-1404`), ABL (LinuxLoader, jenkins job `636-IWG`, product `CREMAS`, DEBUG build of 2022-02-15), and, on 2020-11-09, `rpm` and `pmic`; `devcfg` was re-signed on 2020-06-19. TZ, hyp, keymaster, cmnlib, storsec, mdtpsecapp and the modem/ADSP/WLAN firmware are Qualcomm prebuilts (meta `SDM636.LA.3.0.1-30051-STD.PROD-1`, 2019). Everything is signed with the Qualcomm "General Use Test Key" (OEM_ID 0).
- Onyx code: e-ink drawing in UEFI (DisplayDxe, EnvDxe splash, QcomChargerDxeLA low-battery screens, `BoardCfg.cfg`, `Panel.cfg`, `waveform.wbf`, `onyx_*.bmp`), and in ABL the power-key recovery combo, `onyx,pcbver-id` DTB matching, ` pcb_version=` on the command line and `oem rsn`/`oem wsn`/`oem cpu`. The rest is stock Qualcomm code.
- Power key: XBL sets KPDPWR S1 = 10256 ms and S2 = 2000 ms with a warm reset, so holding the key resets the SoC after 12.26 s and keeps RAM. PS_HOLD is also a warm reset. The stock kernel changes KPDPWR to shutdown after 6.72 s + 2 s; mainline keeps the firmware setting.
- No firmware image turns the blue LED on. The only LED code is in UEFI, and it only lights red while charging in UEFI. The purple LED at about 12 s coincides with the warm reset but does not come from any boot code (see "The 12 s power-button behaviour").
- The ABL does not mangle the command line. It always appends ` skip_initramfs rootwait ro init=/init` (the device is not A/B). The `_oot=`, `_nit=`, `_kip_initramfs` rewrite comes from the sdm660-mainline kernel option `CONFIG_CMDLINE_DROP_DANGEROUS_ANDROID_OPTIONS` (`drivers/of/fdt.c`).
- In the code, the ABL waits 30 s on every non-recovery boot when devinfo `verity_mode` is 0 ("logging"). This device's devinfo has 0, and its live command line says `androidboot.veritymode=logging`. Rebooting with reboot reason 5 makes the ABL set enforcing mode.
- Suspend: stock handles wakeups in vdd-min with an `mpm-v2` node (vMPM at 0x7781b8, IPC bit 1 of 0x17911008). Mainline `sdm630.dtsi` has no MPM, and its PSCI state IDs do not follow stock's encoding. This firmware has no PSCI SYSTEM_SUSPEND (only s2idle is offered).

## Inventory

Signing date is the notBefore of the attestation certificate. "Built" is from version strings.

| Image | Version | Signed | Origin |
| --- | --- | --- | --- |
| xbl (= xblbak) | BOOT.XF.1.4-00277-S660LZB-1, UEFI 4.1 built Aug 2 2021, OEM string `huanggq-vm-1404`; contains xbl_sec TZ.BF.4.0.7-00132 | 2021-08-02 | OEM build from `/work/disk4/sdm636/mpss/sdm636_modem/BOOT.XF.1.4`, Onyx e-ink changes in UEFI |
| abl | LinuxLoader DEBUG_CLANG35, built Feb 15 2022 12:57 | 2022-02-15 | OEM build, Onyx changes |
| pmic | PSI2 register tables, no version string | 2020-11-09 | OEM build (same day as rpm) |
| rpm | RPM.BF.1.8-00052, built Nov 9 2020 16:54, OEM string `ubuntu` | 2020-11-09 | OEM rebuild of Qualcomm source (PMIC and regulator config is target-specific) |
| devcfg | TZ device config (DAL props) | 2020-06-19 | OEM-signed, content looks like Qualcomm defaults |
| tz | TZ.BF.4.0.7-00142, built Aug 8 2019 | 2019-08-22 | Qualcomm |
| hyp | TZ.BF.4.0.7-00142 | 2019-08-08 | Qualcomm |
| keymaster, cmnlib, cmnlib64, storsec, mdtpsecapp | no version strings | 2019-08-08 | Qualcomm |
| modem (FAT) | MPSS.AT.3.1-00829-SDM660_GEN_PACK-1 and ADSP.VT.4.1-00013-SDM660-2 (`ubuntu`), VIDEO.VE.4.4-00062, WDSP.9340.1.0.c1-00008, WLAN.HL.1.0.1.c2-00744; meta `SDM636.LA.3.0.1-30051`, apps `LA.UM.8.2.r1-04800-sdm660.0-1` | | Qualcomm |
| dsp (ext4), bluetooth (FAT) | ADSP dynamic modules, BT firmware (2016 to 2019) | | Qualcomm |
| devinfo | `ANDROID-BOOT!`, unlocked=1, unlock_critical=1, charger_screen=1, verity_mode=0 (0x90), serial `xxxxCREMAA21W00099` at 0x990 | | runtime data |
| ddr, ssd | DDR training data, SSD data | | runtime data |
| splash, logfs, misc, sec, apdp, msadp, dpo, dip, limits, toolsfv | all zero | | unused |

No image contains the strings "boox", "innowave" or "poke". "onyx" appears only in XBL (DisplayDxe, EnvDxe, QcomChargerDxeLA) and ABL. "crema" appears only in the ABL build path and the devinfo serial.

## XBL (xbl.bin)

The ELF contains the SBL loader (0x14015000), the XBL ramdump image (0x85e35000) and the UEFI FD (0x9fc00000). The FV has 70 DXE drivers (extracted to `work/firmware-re/xbl-dxe/`).

### Onyx changes in UEFI

- DisplayDxe: Onyx software EPDC and TPS6518x driver (see `notes/epdc.md`). It reads the PCB version from GPIO 34 (bit 0) and GPIO 48 (bit 1) and publishes it as the UEFI variable `PcbVersion`. It also publishes `DisplayPanelConfiguration`, which the ABL turns into the `mdss_mdp.panel=...nt35695b_truly...` argument.
- EnvDxe: `RenderSplashScreen` draws `logo1.bmp` (134x359, 8 bpp) through `OnyxEpdDraw`. The `splash` partition is empty, so the boot logo comes from the FV.
- QcomChargerDxeLA: the charger screens are replaced by `onyx_nopower.bmp` (1448x1072) for no battery, low battery, no charger and thermal, and by `onyx_charging.bmp` (446x300) for low battery while charging.
- Config files: `BoardCfg.cfg` (TC358762 and TPS6518x GPIOs, `panel=ED060KD1`), `Panel.cfg`, `waveform.wbf` (256003 bytes).

### Platform config (uefiplat.cfg)

- Memory map: Kernel 0x80000000 (88 MiB), SMEM 0x86000000, DXE heap 0x94000000, "Display Reserved" 0x9d400000 (36 MiB), "FV Region" 0x9f800000 (2 MiB, BsData), UEFI FD 0x9fc00000, DBI dump 0x9ffd0000, log buffer 0x9fff7000. The mainline ramoops at 0x9f800000 sits in the FV Region that UEFI uses during boot. Stock places ramoops there too, and logs survive in practice.
- Dload cookie: `DloadCookieAddr = 0x01FD3000` (TCSR_BOOT_MISC_DETECT), `DloadCookieValue = 0x10`. Shared IMEM 0x146BF000: MemoryCaptureMode at +0x1C, AbnormalResetOccurred at +0x24, GCC reset value at +0x28.
- `PSHoldOffset = 0xC000` (MPM2 0x10AC000). `PwrBtnShutdownFlag = 0`.
- `DefaultChargerApp = QcomChargerApp`, `DefaultBDSBootApp = LinuxLoader`.

### PMIC setup in the loader

The PMIC setup runs in two stages. First `pm_device_init` runs the PSI2 tables from pmic.bin (next section). Then `pm_driver_init` calls the app-level PON configuration (function at 0x140490b4):

| Setting | Registers (PM660, SID 0) | Value |
| --- | --- | --- |
| PS_HOLD reset | 0x85A/0x85B | warm reset (type 1), enabled |
| KPDPWR reset | S1 timer 0x840, S2 timer 0x841, S2 ctl 0x842/0x843 | S1 10256 ms, S2 2000 ms, warm reset (type 1). While the timer is written, KPDPWR is removed from PON_TRIGGER_EN (0x880 bit 7) and then restored. |
| KPDPWR+RESIN reset | 0x848 to 0x84B | S1 10256 ms, S2 2000 ms, DVDD hard reset (type 8) |
| S3 reset | 0x874/0x875 | not programmed: the DAL prop 0x45 is {16 s, KPDPWR, enable=0}, so the PMIC default applies |
| PMIC watchdog | 0x854 to 0x857 | not configured by XBL (only an exported API) |

- The type values follow `FUN_14052060`: 1 warm, 4 shutdown, 5 DVDD shutdown, 7 hard reset, 8 DVDD hard reset.
- Timer tables: S1 is {0, 32, 56, 80, 128, 184, 272, 408, 608, 904, 1352, 2048, 3072, 4480, 6720, 10256} ms and S2 is {0, 10, 50, 100, 250, 500, 1000, 2000} ms.
- Boot dload check (`boot_dload.c`, around 0x14023fa8):
  - A USB D+ line grounded at boot forces PBL EDL (TCSR 0x1FD3000 bits [3:0] = 1, then reset).
  - TCSR 0x1FD3000 bits 0x30 set means the XBL ramdump (Sahara) is entered, unless the UEFI ramdump magic is set.
  - If PON 0x88D bit 0 (the warm-reset flag) is set, the loader sets AbnormalResetOccurred in shared IMEM and clears the bit.
- SBL charger config (DAL prop 0x36): USBIN input current limit 500 mA is enabled. FCC 1000 mA, precharge 250 mA and float 4200 mV are present but marked disabled (not written). The thresholds include 3300 mV and 2800 mV. The loader never touches the RGB or LPG blocks.

### pmic.bin (PSI2 tables)

`pmic.bin` is almost all data. Its 16-byte entries have the layout {sid, data, addr, mask 0xff, op, cond}, where op 0 is a write and op 1 is a delay in microseconds (the delay is in the address field). There are 970 entries, dumped to `work/firmware-re/pmic-psi.txt` by `scripts/psi.py`. The ones that matter here:

- PON (PM660 SID 0):
  - PON_TRIGGER_EN 0x880 = 0x74, then KPDPWR S2_CTL 0x842 = 0x08 (DVDD hard reset), S2 enable 0x843 = 0x80, then 0x880 = 0xF4.
  - PS_HOLD 0x85A = 0x08 (DVDD hard reset), enabled.
  - SMPL_CTL 0x87F = 0x80 (SMPL enabled).
  - PM660L (SID 2) PS_HOLD reset is disabled (0x85B = 0).
  - The SBL stage later rewrites KPDPWR and PS_HOLD to warm reset.
- No writes to the RGB/TRILED block (SID 3, 0xD000) or to the LPG channels (0xB100 to 0xB400). SID 3 writes go to regulators, BOB (0xA000), WLED, IBB/LAB, LCDB and OLEDB.

### UEFI charging

This is `QcomChargerCfg.cfg`, the stock Qualcomm file (`CfgVersion 25`):

- `BootToHLOSThresholdInMv = 3400`: below this, `QcomChargerApp` charges in UEFI with the `onyx_charging` screen. Without a charger it shows `onyx_nopower` and powers off.
- `EmergencyShutdownVbatt = 3200`, `NoChargeAndWait = TRUE`, `EnableChargerWdog = 1`, `ChargingTermCurrent = 200`.
- `[PlatformMTP]` (this board reports MTP): `ChgFvMax = 4400`, `ChgFccMax = 2000`. These are Qualcomm defaults and exceed the battery's 4.35 V and 750 mA, but they only apply while UEFI charges up to 3.4 V.
- `ChargerLedConfig = 1`: `ChargerLib` turns on only the red channel (RGB mask 4) while charging in UEFI.

### Watchdog

The UEFI `WatchdogTimer` is the EDK2 software watchdog. The XBL does not touch the APSS watchdog (0x17817000), so nothing is armed when Linux starts.

## ABL (abl.bin, LinuxLoader)

Extracted PE: `work/firmware-re/abl/LinuxLoader.pe`, decompiled to `work/firmware-re/decomp/LinuxLoader.c`, disassembled to `abl/LinuxLoader.asm`. It is a DEBUG build, so all log strings are present.

### Boot flow

1. Read the PON reason and warm-reset status through the PmicPwrOn protocol.
2. Read a key through SimpleTextIn. ButtonsDxe maps the keys this way:

   | Key(s) | Scan code |
   | --- | --- |
   | power | 0x102 |
   | vol up | 1 |
   | vol down | 2 |
   | vol down + power | 8 |
   | vol up + vol down | 0x17 |

   This device only has the power key.
   - 0x17: reboot to EDL (`ResetSystem(EfiResetPlatformSpecific, "EDL")`).
   - 1: recovery.
   - 2 or 8: a timed hold, where 10 s gives fastboot, or dload/recovery if the PON reason was USB.
   - 0x102 (power held when the ABL starts): Onyx's "GetBootIntoModeRecovery", described below.
3. Reboot reason: `ResetRuntimeDxe` reads PMIC PON spare register type 3 (`PON_SOFT_RB_SPARE`), value >> 1. The ABL clears it after reading.

   | Reason | Action |
   | --- | --- |
   | 1 | recovery |
   | 2 | fastboot |
   | 3 | alarm boot |
   | 4 | set verity logging |
   | 5 | set verity enforcing |
   | 6 | reset verified-boot device state |
4. Unless fastboot was requested, `LoadImageAndAuth` loads and verifies `boot` (AVB/VB1, orange state because the device is unlocked). If this fails, the ABL enters fastboot.

GetBootIntoModeRecovery (power key, Onyx code at 0x1de8):
- It polls every 100 ms. The key must be held for at least 3 s (30 polls) after the ABL starts and released before 10 s.
- It then waits for 5 press/release cycles, each press and each release within 2 s. If they complete, the device boots recovery. Otherwise it boots normally.

### Verified-boot delays

- Boot state yellow: wait 5 s.
- Boot state red: shut down after 30 s.
- Orange (unlocked): only a log line, no wait.
- If devinfo `verity_mode` (offset 0x90) is 0 and this is not recovery, the ABL logs "The dm-verity is not started in restart mode" and waits 30 s (`MicroSecondDelay(30000000)`). The display menu is compiled out, so the delay is always taken. This devinfo has 0, which matches `androidboot.veritymode=logging` in `notes/live/cmdline.txt`. Reboot reason 5 sets it to enforcing.

### DTB selection and fixups

- The DTB must be appended to the kernel (there is no dtbo). The ABL matches `qcom,msm-id`, `qcom,board-id` and `qcom,pmic-id`. As an Onyx addition, a DTB whose `onyx,pcbver-id` equals the `PcbVersion` variable gets a match bonus. The property is optional.
- The ABL fills `/memory` from the UEFI RAM partitions (plus `ddr_device_type`) and `/chosen` (`bootargs`, `kaslr-seed`, `linux,initrd-start/end`).
- It also updates `/reserved-memory/splash_region` if present, `/firmware/android/fstab` if present, and `mem-offline` granule. A partial-goods fuse check can disable GPU, video, camera, display or CPU nodes (none are expected to be defective).

### Command line

This is `UpdateCmdLine` at 0x14d80. In order:

1. The boot image command line.
2. The VB command line: ` root=/dev/dm-0 dm="system none ro,0 1 android-verity /dev/mmcblk0pN"`, `androidboot.verifiedbootstate=orange`, `androidboot.keymaster=1`, `androidboot.veritymode=...`.
3. ` androidboot.bootdevice=c0c4000.sdhci`, ` androidboot.serialno=`.
4. The mode: `androidboot.mode=charger`, `alarm` or `recovery`, if any.
5. ` androidboot.baseband=apq` and the `DisplayPanelConfiguration` string.
6. ` skip_initramfs rootwait ro init=/init`, always on this non-A/B device except in recovery. It does not depend on the ramdisk.
7. ` androidboot.dtbo_idx=` and ` androidboot.dtb_idx=` (stock shows the uninitialised value -1347440721 = 0xAFAFAFAF) and ` pcb_version=N` (Onyx).

The ABL does not rewrite any argument. The `_oot=`, `_nit=`, `_kip_initramfs` seen on mainline come from the kernel's `CONFIG_CMDLINE_DROP_DANGEROUS_ANDROID_OPTIONS`, which replaces the first character of the first `skip_initramfs`, `root=` and `init=` with `_`.

### Off-mode charging

`androidboot.mode=charger` is added when all of these hold:
- charger screen enabled (devinfo);
- a cold boot;
- the PON reason includes neither KPDPWR nor HARD_RESET (0x81), but does include USB or DC (0x30);
- a charger is present;
- not recovery or alarm.

So plugging in USB while the device is off boots the `boot` partition in charger mode. Before `flash` or `erase`, fastboot checks the battery voltage against the charger protocol's threshold ("Warning: battery's capacity is very low").

### Fastboot

- Standard commands: `flash:`, `erase:`, `set_active`, `flashing lock/unlock/unlock_critical/lock_critical/get_unlock_ability`, `boot`, `continue`, `reboot`, `reboot-bootloader`, `getvar:`, `download:`.
- OEM commands:
  - `oem enable-charger-screen`, `oem disable-charger-screen`, `oem off-mode-charge 0/1`.
  - `oem select-display-panel`.
  - `oem device-info`: sends 4 INFO lines, each followed by a busy wait for the IN-endpoint completion event. That wait loop (0x2acf8) drops any other USB event and spins forever if it misses one, which explains the hang.
  - Onyx: `oem rsn` (read serial), `oem wsn` (write serial, stored in devinfo at 0x990 with an `xxxx` tag), `oem cpu` (chip ID).
- The ABL draws nothing on the panel (the display menu is not enabled). The panel keeps the UEFI logo until Linux draws.

## RPM (rpm.bin)

- RPM.BF.1.8-00052, rebuilt by the OEM (see the inventory). It contains the SMD/GLINK `rpm_requests` server, NPA, clock and ICB drivers, PMIC arbiter access, the `vdd_lpi_cx`/`vdd_lpi_mx` LPI rails, `HAL_MPM_V2` and `HAL_MPMINT_V1`, and the "RPM External Log".
- The RPM puts the system into XO shutdown or vdd-min only when every master (APSS, MPSS, ADSP, TZ) votes for sleep. The stock `qcom,system-stats` node lists the masters as "APSS", "MPSS", "ADSP", "CDSP", "TZ".
- In vdd-min the GIC is off, so wakeups must go through the MPM. On stock, APSS programs the vMPM table in RPM message RAM:
  - Node `qcom,mpm-v2`: `vmpm` at 0x7781b8 (size 0x1000), `ipc` at 0x17911008 bit 1, wakeup interrupt GIC SPI 171 (0xab) rising, 96 pins.
  - GIC map, MPM pin to GIC SPI (the kernel numbers include +32): 2 -> 216 (TSENS), 52 -> 275, 61 -> 209, 79 and 81 -> 379, 80 and 82 -> 380 (QUSB2 DM/DP), 87 -> 358 (`ee0_krait_hlos_spmi_periph_irq`, which carries the power key, RTC alarm and charger), 91 -> 519.
  - GPIO map, MPM pin to TLMM GPIO, for GPIOs on this board: 85 -> 105 (hall), 65 -> 113 (TPS WAKEUP), 76 -> 107, 83 -> 109, 84 -> 103. The full table is in the stock DT.
- The stock `lpm-levels` PSCI state ID puts the CPU mode in [3:0] (1 wfi, 2 ret, 3 pc), the cluster mode in [7:4] (1 wfi, 2 dynret, 3 ret, 4 pc) and the system mode in [11:8] (3 means system power collapse with `notify-rpm`). Bit 30 marks reset states.

## TZ, hyp and devcfg

- TZ.BF.4.0.7-00142 is a stock Qualcomm release build with almost no strings. Its FIQ/interrupt names include "SPI WDOG NS Bite", "SPI WDog Bark", "SPI RPM WDOG Bite" and "SGI Reset". By Qualcomm design, an APSS (non-secure) watchdog bite goes to TZ, which saves the CPU context for the ramdump and resets through PS_HOLD. With the XBL setting that reset is warm, so RAM survives. After it the XBL enters the ramdump only if the dload cookie (0x10 in TCSR 0x1FD3000) is set; otherwise the device boots normally.
- The PSCI SYSTEM_SUSPEND and SYSTEM_RESET2 function IDs do not appear as constants. The observed "s2idle only" on mainline fits a firmware without SYSTEM_SUSPEND.
- devcfg `/tz/oem`: `OEM_sec_wdog_bark_time` 6000 ms and `OEM_sec_wdog_bite_time` 22000 ms (the secure watchdog, petted by TZ itself), PIL subsystem region 0x8ac00000 (size 0xa400000), secure app region size 0x2200000, `OEM_enablecrashdumps_before_arb = 0`, `/ac/xpu disable_xpu_ac = 0`, `/ac/smmu disable_smmu_ac = 0`.
- devcfg bus configs: the TZ per-QUP "GPIO protection" lists are Qualcomm defaults. BLSP1 QUP1 is GPIO 0 to 3 and QUP3 is GPIO 8 to 11; mainline reserves `<8 4>`. The fingerprint secure SPI is QUP id 4, but `fingerprint_oem_config_enable = 0`.
- Hyp SPMI channel ownership (devcfg `/pmic/hyp/cfg spmi_channel_cfg`, 189 entries, decoded in `work/firmware-re/spmi-channel-cfg.txt`). Owner 0 is APPS, 2 is MPSS, 4 is RPM.
  - APPS: PM660 PON, the fuel gauge (0x40 to 0x4B), the RTC alarm (0x61), GPIOs, and the PM660 S1 to S3 CPU rails on SID 1. On PM660L: PON, GPIOs, LPG 0xB0 to 0xB4, RGB 0xD0, flash, WLED, IBB/LAB, LCDB, OLEDB and haptics.
  - RPM: most SMPS and LDOs, BOB (SID 3 0xA0), and clock blocks 0x51 to 0x5B.
  - MPSS: the RTC read/write block (PM660 0x60), RF clocks 0x54/0x55, PM660 GPIO1 (0xC0) and PM660L 0x48/0x49.

## The 12 s power-button behaviour

- With Linux hung, nothing on the application side reprograms PON. Holding the key reaches the XBL setting: S1 10.256 s + S2 2.0 s = 12.256 s, then a warm reset. That matches the observed "about 12 s".
- A warm reset keeps DDR, which is why ramoops survives a power-button reset.
- The e-ink panel keeps its last image, so the reset is not visible until the UEFI logo is redrawn.
- If the key is still held after the reset, the ABL takes the power-key path: holding past 10 s does nothing, and the boot continues. A continued hold may also trigger another S1+S2 cycle.
- LED: no boot code turns the blue channel on.
  - The PSI tables and the XBL loader never write the TRILED or LPG blocks.
  - In UEFI, only `QcomChargerDxeLA` uses the RGB protocol, for red while charging.
  - The ABL uses no LED protocol.

  So purple (red and blue) at the moment of the reset must come from the PM660L TRILED/LPG state across the warm reset, or from PMIC hardware, not from firmware code. To find out, dump PM660L SID 3 0xD045 to 0xD047 and 0xB140 to 0xB146 and 0xB340 to 0xB346 early in the next boot, before `leds-qcom-lpg` loads.
- Stock differs: its kernel sets KPDPWR to S1 6720 ms + S2 2000 ms with type 4 (shutdown), so on stock an 8.7 s hold powers off.

## What matters for mainline

- Reset and reboot:
  - PS_HOLD and KPDPWR are warm resets from firmware, so ramoops survives a hang and a 12.26 s power-key hold.
  - `pm8941-pwrkey` rewrites PS_HOLD in its reboot notifier: hard reset for a normal reboot, shutdown for poweroff, warm only with `reboot=warm`. That explains why a software reboot loses ramoops. Add `reboot=warm` to keep logs across `reboot`. `sysrq-b` skips the notifier.
  - To get a shorter power-key reset, set the PON KPDPWR S1/S2 registers from userspace or a driver. Mainline's pwrkey driver does not program them.
- Reboot modes: the ABL reads PON_SOFT_RB_SPARE >> 1, which matches `qcom,pm8998-pon` (`mode-bootloader = <2>`, `mode-recovery = <1>` in `pm660.dtsi`). Adding a mode with value 5 (for example `mode-dm-verity-enforcing = <5>`) lets one `reboot dm-verity-enforcing` flip devinfo to enforcing and remove the 30 s ABL delay, assuming the delay is observed.
- Command line: expect ` skip_initramfs rootwait ro init=/init`, `root=/dev/dm-0 dm=...`, `androidboot.*` and `pcb_version=0` on every boot. Keep `CMDLINE_DROP_DANGEROUS_ANDROID_OPTIONS` or put the needed arguments in the image's own command line.
- Off-mode charging: plugging USB into a powered-off device boots `boot` with `androidboot.mode=charger`. Below 3.4 V, UEFI charges first and never reaches Linux until the battery is above that.
- EDL and ramdump:
  - Hardware EDL: ground USB D+ at power-on.
  - From Linux: write TCSR_BOOT_MISC_DETECT (0x1FD3000) bits [3:0] = 1, then warm reset. Bit 0x10 instead selects the XBL ramdump. The register is in TCSR (0x1fc0000 + 0x13000), which mainline `sdm630.dtsi` does not describe, and writes normally go through SCM (`qcom,dload-mode`).
- Suspend:
  - Add an MPM node for the mainline `qcom,mpm` driver, using stock's vMPM (0x7781b8), IPC (APCS global + 8, bit 1), the SPI 171 wake interrupt and the pin maps above. The SPMI arbiter interrupt (MPM pin 87) and GPIO 105 (pin 85) are the wake sources that matter.
  - Without the MPM, a vdd-min entry cannot be woken by the power key, RTC or hall sensor, which matches "s2idle never wakes".
  - Check the PSCI parameters. Mainline `sdm630.dtsi` uses 0x400000f2/f3/f4 for cluster states, which do not follow stock's CPU/cluster/system nibble encoding. Stock would use cluster l2-pc 0x43 at level 1 and system-pc 0x343 with RPM notify. `qcom,rpm-stats` (present in mainline) shows whether the RPM ever reaches XO shutdown or vdd-min.
- RTC: the RTC read/write peripheral (PM660 0x6000) belongs to the modem EE, so Linux can read the time and use alarms (0x6100) but should not expect to set the time (`rtc-pm8xxx` without `allow-set-time`).
- The UEFI charger defaults (4.4 V, 2 A) and the SBL charger config (500 mA ICL) do not limit Linux. The stock limits (4.35 V, 750 mA) have to come from the kernel, as in patch 0003.
- DTB: `onyx,pcbver-id` is optional. `qcom,msm-id <345 0>`, `qcom,board-id <8 0>` and the stock `qcom,pmic-id` are enough.

## Files in work/firmware-re

- `abl/LinuxLoader.pe`, `abl/LinuxLoader.asm`, `abl/LinuxLoader.strings.txt`
- `xbl-dxe/`: all DXE drivers and FV files from XBL by UI name (`*.pe`, `*.cfg.raw`, `*.bmp.raw`)
- `elf/`: copies of `xbl`, `pmic`, `rpm` and `devcfg` as ELF, plus raw segments
- `decomp/`: Ghidra C for LinuxLoader, `xbl.elf`, `pmic.elf`, PmicDxe, QcomChargerDxeLA, QcomChargerApp, ChargerExDxe, ButtonsDxe, ResetRuntimeDxe, QcomBds, WatchdogTimer, TzDxe
- `strings/`: ASCII and UTF-16 strings with offsets per image
- `pmic-psi.txt`: the PSI2 register writes; `devcfg-props.txt`: TZ devcfg DAL props; `spmi-channel-cfg.txt`: SPMI ownership
- `scripts/`: `DecompileAll*.java` (Ghidra headless), `psi.py`, `dalprops.py` (XBL DAL props, e.g. `/pmic/target`), `tzdevcfg.py`, `ustrings.py`, `pedis.py` (capstone PE disassembler)
- `ghidra/`: Ghidra projects `abl`, `dxe`, `pmic`, `xbl`
