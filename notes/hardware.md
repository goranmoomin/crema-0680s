# Crema S (CREMA-0680S) hardware, from live dmesg

Source: `notes/live/dmesg.txt`, `notes/live/config.txt`, firmware v1.0.17, Android 10, kernel `4.4.194-perf-g4294a15-dirty` (onyx@onyxUbuntu, 2021-11-16).

| Block | Part | Bus / address | Mainline |
| --- | --- | --- | --- |
| SoC | Qualcomm SDM636 (`sdm660` platform) | | yes (`sdm636.dtsi`) |
| Storage | eMMC 4X6KMB 29.1 GiB, HS400 | `c0c4000.sdhci` | yes |
| DSI to DPI bridge | Toshiba TC358762, rev 0x6200 | i2c-8 @ 0x0b | yes (`toshiba,tc358762`) |
| EPD panel | 1448x1072, 8-bit data (4 px/clk), 417x1083 "lcd" timing, 90 Hz | via TC358762 | no |
| EPD controller | Onyx software EPDC inside `mdss_mdp` (`ONYX_SEPDC_VERSION 798b484`) | MDSS DSI0 | no |
| EPD PMIC | TI TPS6518x rev 0x66 | i2c-8 @ 0x68, GPIOs wakeup 113, vcom_ctrl 106, powerup 93, pwrgood 52 | no |
| Frontlight | TI LM3630A | i2c-6 @ 0x38 | yes |
| Touch | FocalTech FT5436 (device id 0x5422) | i2c-4 @ 0x38 | probably `edt-ft5x06` |
| Pen | Wacom I2C (probe fails, not populated) | i2c-6 @ 0x09 | n/a |
| Audio amp | none fitted (stock DT `onyx,audio-no-spk` replaces the Awinic AW881xx with stub codecs); no speaker, no headphone jack | | n/a |
| Hall sensor | GPIO (`onyx,onyx-hall`) | | `gpio-keys` |
| WiFi/BT | WCN3990 (icnss, qca_cld3 out-of-tree module), BT on BLSP2 UART1 | | yes (`ath10k_snoc`, `hci_uart` QCA); see `notes/connectivity.md` |
| Fuel gauge / charger | PM660 FG gen3, SMB2; battery 1500 mAh 4.35 V (`idea_h6630_cholipow_1500mah` profile, ID 100 kOhm), 750 mA charge limit | SPMI | yes |
| Button LED | PM660L RGB/LPG: red (ch 3) and blue (ch 1) in the power button, green not fitted | SPMI | yes (`leds-qcom-lpg`) |
| Keys | power (PM660 PON KPDPWR, s2 reset after 6.7 s + 2 s) and hall cover sensor (GPIO 105); no page or volume buttons; reset pinhole | | yes |

## From the firmware dump

- Backup: `backup/partitions/*.bin` (all 47 partitions except `userdata`), checksums in `backup/SHA256SUMS`. EDL works with `tools/Loaders/qualcomm/factory/sdm636/000cc0e100000000_7be49b72f9e43372_fhprg_bqx2_peek.bin` (OEM_ID 0, generic Qualcomm PK hash, so secure boot is off).
- `boot` is a v0 boot image, no ramdisk, `Image.gz` with one appended DTB. Model string `Qualcomm Technologies, Inc. SDM 636 PM660 + PM660L MTP Poke3 V01`, `qcom,board-id = <8 0>`. Extracted to `work/boot/` (`Image`, `dtb0.dts`, `vmlinux.elf` with 143k kallsyms).
- Panel SPI flash (`onyx,epd_spi_flash`, BLSP1 QUP1 SPI at 0xc175000, pins GPIO 0 to 3, vddio from GPIO 13): stock's driver fails to detect it on this unit at every boot (`spi flash detect data error`, first word 0 or 0xffffffff), so `/dev/spi_flash`, `wf_init` and `pviwf_parser` do nothing. The waveform and VCOM below are the ones actually used.
- EPD waveform: `/system/waveform/eink_waveform.wbf` (256003 bytes, standard E Ink `.wbf`, panel `ED060KD1`, `320_R110_AE4D21_ED060KD1C3_TC`). The panel also has an SPI flash (`onyx,epd_spi_flash` on `spi@c175000`).
- VCOM: `onyxconfig/com.android.vcom` = `223` (-2.23 V, also in the TPS65185 EEPROM: VCOM1 0xdf).
- TPS6518x DT: pwr_seq0 0xe1, pwr_seq1 0x30, pwr_seq2 0x33, upseq0 0xe4, upseq1 0x00, dwnseq0 0x1e, dwnseq1 0x00; GPIOs pwrgood 52, vcom_ctrl 106, wakeup 113, v3p3 93.

## Root and boot

- Rooted with Magisk v30.7, flashed to `boot` (`work/root/magisk-adb-boot.img`). Needs `LEGACYSAR=true` when patching: the bootloader passes `skip_initramfs`, and Magisk patches the kernel string to `want_initramfs`. The ramdisk has `overlay.d/crema-adb.rc` to re-enable ADB after boot. Stock boot: `backup/partitions/boot.bin`.
- `fastboot boot` works (max-download-size 597590016). `fastboot oem device-info` hangs the bootloader; avoid it.
- ABL passes `mdss_mdp.panel=1:dsi:0:qcom,mdss_dsi_nt35695b_truly_fhd_cmd:config0:1:none:cfg:single_dsi`, fills `/memory` (0x80000000, 0x7efc0000) and the initrd range. Live DT: `notes/live/live.dts`.
- UART console: `ttyMSM0` at 0xc170000 (BLSP1 UART2), 115200.
- `/dev/ebc` exists; `spi1.0` (EPD SPI flash) has no driver bound.

TC358762 bridge GPIOs: io_mode0 43, power_1v2 45, reset 42 (active low), osc_enable 55.
DSI panel node in DT is named `nt35695b truly fhd command mode dsi panel` (reused Qualcomm reference name).
