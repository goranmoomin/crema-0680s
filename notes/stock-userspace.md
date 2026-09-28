# Crema S stock Android 10 userspace: hardware-facing Onyx/Inno components

Sources: `work/fs/{system,vendor,onyxconfig,persist}`, `work/android/*`, `notes/live/*`. Decompiled output lives in `work/userspace-re/`: `jadx-framework`, `jadx-services`, `jadx-<apk>` (Java), `dec/` (Ghidra C for pviwf_parser, libonyx_epd_listener, libsurfaceflinger, hwcomposer, libsdmcore, charger), `native/` (binaries plus extracted MiniDebugInfo symbol tables `*.mdi`), `framework-res`/`jadx-framework-res` (device JSON configs, resources).

## Summary

- There is no Onyx HAL and no Onyx daemon. Lights, power, health and thermal HALs are stock Qualcomm. All Onyx hardware logic sits in four places: the patched graphics stack (SurfaceFlinger, HWC, libsdmcore, libgui/libui), the patched framework (`android.onyx.*` in framework.jar, patched PowerManagerService in services.jar), init scripts (`init.target.rc`, `init.onyx.rc`, `wf_init`) and the offline `charger`.
- E-ink refresh: apps attach (rect, update mode) lists to each frame; SurfaceFlinger merges them and passes them through the HWC to the kernel inside `MSMFB_ATOMIC_COMMIT` on fb0 (8 x 40-byte `onyxfb_update_data`). SurfaceFlinger also opens `/dev/ebc` directly for explicit refreshes, clears, standby/shutdown images and EPDC settings.
- Frontlight: two raw sysfs files, `/sys/class/backlight/warm/brightness` (LM3630A bank A) and `/sys/class/backlight/white/brightness` (bank B), 0..255 each. They are set independently; the "colour temperature" is just the warm/white mix. The UI writes 75..255, or 0 for off.
- Sleep: `/sys/power/autosleep` is written directly: `freeze` 3 s after the last input (the e-ink image stays), `mem` when the screen-off timeout expires (after frontlight off and optional Wi-Fi/BT off), `off` on wakeup. The sleep screen is a Dream (`com.onyx/.OnyxDaydreamService`) that shows `/data/local/assets/images/standby-1.png` or other images.
- Hall: the kernel turns cover close into KEY_POWER and cover open into KEY_WAKEUP. Userspace only enables or disables this through `/sys/onyx_misc/hall_ctl`.
- LEDs: only red and blue are used. Battery LED policy comes from the stock BatteryService plus the QCOM lights HAL: red while charging or low, red blinking when low and not charging, blue when full. The offline charger drives red through `vendor.onyx.red_led`.
- Panel data: `wf_init` and `pviwf_parser` read the panel SPI flash (not present on this unit), extract the .wbf and VCOM, and burn VCOM into the TPS65185 via hwmon `vcom_value`.

## 1. Init, properties, services

`/vendor/etc/init/hw/init.target.rc` (on boot):
- `mkdir /dev/onyx`, `mkfifo /dev/onyx/epdc-listener` (0666): a JSON IPC pipe between app processes and system_server (section 4). It is not hardware.
- chmod 0666 on `/sys/onyx_misc/{captp_disable,stylus_disable,key_control,hall_ctl}`, 0222 on `vibrator_ctl`, 0666 on `/sys/devices/soc/c1b8000.i2c/i2c-8/8-0068/tps6518x-sns/vcom_value`, `/sys/class/backlight/warm/brightness` and `/sys/class/backlight/white/brightness`, and 0777 on `/onyxconfig/waveform`.
- `service wf_init /system/bin/logwrapper /system/bin/wf_init` (class main, oneshot, root).
- `/onyxconfig` is mounted in first stage from the DT fstab (`android,onyxconfig`, ext4, by-name/onyxconfig). `init.onyx.rc` mounts it again in charger mode.

`init.qcom.rc`: `chmod 0777 /dev/ebc` (charger); `service touchmisc` = `TouchMisc.sh` (writes `/onyxconfig/pointercal` to `/sys/wacom_ts/caldata` if a Wacom is present; there is none here); `onyx-sh` = `init.onyx.sh` (sets `vendor.onyx_dump_enable` from the build type); `vendor.onyx-misc` = `init.onyx-misc.sh` (log saving, only with `persist.vendor.onyx.save_log=1`).

`init.onyx.rc`:
- `vendor.onyx.blue_led=0/1` writes `/sys/class/leds/blue/brightness` 0/255; `vendor.onyx.red_led=0/1` does the same for red.
- `vendor.onyx_dump_enable=0/1` writes `/sys/module/msm_poweroff/parameters/download_mode`.
- on `sys.boot_completed=1`: `rm /data/local/assets/update.zip` (OTA drop location).

Properties: `sys.onyx.idledelay=3000` (build.prop; idle delay before autosleep `freeze`), `ro.sf.hwrotation=270`, `vendor.display.lcd_density=300` (becomes `ro.sf.lcd_density`), `vendor.sys.onyx.encrypt` (`init.qcom.post_boot.sh` exits early while it is `running`), `vendor.panel.{vcom,wf_version,barcode,partno}` (set by pviwf_parser), `sys.emtp.bigpen` and `ctl.start onyx_tpd` (pen daemon; not present on this device).

SELinux types: `ebc_device` (`/dev/ebc`), `spi_flash_device` (`/dev/spi_flash`), `sysfs_epdc_file` (`/sys/devices/sepdc`), `onyxconfig_file`.

`/onyxconfig` contents: `com.android.vcom` = `223` (user-set VCOM in 10 mV, blocks wf_init from overriding), `com.onyx.android.production.test` = `DONE` (makes wf_init skip reading the SPI flash), `com.onyx.test`/`com.onyx.android.screenmanager` = `DONE`, `eac_config` (section 3.6), `mac_address` (a cache of the wlan0 MAC written by the Onyx SDK, not a source for the driver), `flash_serial_no.done`, `master_clear`, `log/`. `DeviceConfig.systemConfigPrefix` is `/onyxconfig/`, so `DeviceController.{read,save}SystemConfig(key)` stores files there. `/persist` has nothing Onyx-specific.

## 2. Native binaries and libraries

| File | Role |
| --- | --- |
| `/system/bin/wf_init` (sh) | Panel SPI flash to waveform and VCOM, see 2.1 |
| `/system/bin/pviwf_parser` | Parses the 512 KiB flash dump, see 2.1 |
| `/system/lib{,64}/libonyx_epd_listener.so` | JNI for `android.onyx.optimization.EpdEventListener`: opens the `/dev/onyx/epdc-listener` FIFO (O_RDONLY, O_NONBLOCK), polls, reads up to 1024 bytes, queues the text and calls Java `onEpdEvent(String)`. The text is JSON (`PipeMessage`). No hardware access. |
| `libsurfaceflinger.so` | Onyx additions: `FBDev` (opens `/dev/ebc`, ioctls, mmaps extbuf), `SurfaceFlingerHelper` (update-mode policy, standby images), `processOnyxRequests` (binder codes from `ViewUpdateHelper`), `TouchReader` (raw pen input from `hanvon_tp`/`Wacom I2C Digitizer`/`onyx_emp`; unused here), GL shaders for gamma/contrast, mono level and dithering, `MemoryPainter` (draws into the ebc extbuf). |
| `hwcomposer.sdm660.so`, `libsdmcore.so` | `HWCSession::CommitEpdc` collects `hwc_epdc_llist` {l,t,r,b,mode}. `PresentDisplay` converts them to `onyxfb_update_data` and `HWDevice::CommitUpd` copies them into the `MSMFB_ATOMIC_COMMIT` payload. |
| `libgui.so`, `libui.so`, `android.hardware.graphics.*`, `libandroid_runtime.so` | `EpdcWrapper` carried with each queued buffer (`Surface.nativeAddEpdc`/`nativeHookEpdc`); libgui also writes to the epdc-listener FIFO. |
| `libminui.so`, `/system/bin/charger` | Same `FBDev` code for recovery and offline charging (`/dev/ebc` refreshes). The charger sets `vendor.onyx.red_led`. |
| `libinput.so` | Adds keycode label `ONYX_SMART` (not in any .kl here). |
| `lights.sdm660.so` | Stock QCOM lights HAL: `/sys/class/leds/{red,green,blue}/{brightness,blink}`; its backlight paths (`lcd-backlight`, `panel0-backlight`) do not exist here. Not used for the frontlight. |
| `power.qcom.so`, health, thermal | Stock, no Onyx strings. |
| `audio.primary.sdm660.so` | Picks `/vendor/etc/audio_platform_info_skush_onyx.xml` and `mixer_paths_skush_onyx.xml`: speaker on `SEC_MI2S_RX` with two Awinic `aw881xx` amps (L/R, `aw881xx_mode_switch_{l,r}=spk`, `aw881xx_rx_volume_{l,r}=84`), firmware `/vendor/firmware/awinic/aw881xx_pid_03_{l,r}_spk_{cfg,fw}.bin`, `aw881xx_pid_xx_{l,r}_spk_reg.bin`; ADC1..3 volume 12. |

### 2.1 wf_init and pviwf_parser (panel SPI flash)

wf_init flow:
1. Exit if `/dev/spi_flash` is not a character device. It is not on this unit, so nothing below runs and the kernel uses `/waveform/eink_waveform.wbf`.
2. If `/onyxconfig/com.onyx.android.production.test` is absent: `dd` 512 KiB of the flash to `/onyxconfig/waveform/flashdump.tmp`. If its md5 differs from `flashdump` (the panel was changed), delete `com.android.vcom`, `waveform.wbf` and `waveform.wbf.md5`, and keep the new dump.
3. If `waveform.wbf.md5` checks out, just run `pviwf_parser` (it sets the properties). Otherwise re-dump if needed, run `pviwf_parser -o /onyxconfig/waveform/waveform.wbf` and then `-i` to verify the CRC, and md5 the result.
4. VCOM = `pviwf_parser | grep VCOM` (mV); if >= 2780 it is forced to 2560. If the user has not set `com.android.vcom` and `cat vcom_value` != VCOM/10: `echo 1 > /sys/devices/sepdc/update_disable`, sleep 2 s, write VCOM/10 to `/sys/class/hwmon/hwmon4/device/vcom_value` and read it back (5 retries, 1 s apart), then `echo 0 > update_disable`. The kernel burns this into the TPS65185 EEPROM (notes/epdc.md section 3).

Flash layout, as parsed by pviwf_parser from `/onyxconfig/waveform/flashdump` (0x80000 bytes):

| Offset | Size | Content |
| --- | --- | --- |
| 0x000000 | 0x886 | not used by the parser |
| 0x000886 | len | standard .wbf. u32 at 0x886 is the wbf CRC32 and u32 at 0x88a is the wbf length. Valid if 0 < len < 0x6f77a (the wbf must end before 0x70000). CRC32 (standard, reflected 0xedb88320) over bytes 0x88a .. 0x886+len must equal the u32 at 0x886. `-o` writes these len bytes out. |
| 0x070000 | 16 | part number (encoded string), property `vendor.panel.partno` |
| 0x070010 | 16 | VCOM string, e.g. `-2.23` (encoded), property `vendor.panel.vcom` |
| 0x070020 | 32 | waveform version string, property `vendor.panel.wf_version` |
| 0x070040 | 16 | skipped |
| 0x070050 | 48 | barcode, property `vendor.panel.barcode` |

String encoding (PVI/E Ink): 0..9 map to '0'..'9', 10 to '_', 11 to '.', 12 to '-', 0xcb..0xe4 to 'a'..'z', 0xe5..0xfe to 'A'..'Z', and 0xff or anything else to NUL. VCOM mV = (vcom[1]-'0')*1000 + atoi(&vcom[3])*10, e.g. "-2.23" gives 2230. If vcom[1] is not '1'..'3' it falls back to -2.20 V.

## 3. Framework (framework.jar, services.jar)

### 3.1 Device configuration

`android.onyx.hardware.DeviceConfig` loads a JSON raw resource from framework-res named after `Build.MODEL` (`crema_0680s`, missing) or `Build.PRODUCT` (`cremas.json`, used), with a fallback. Hardware-relevant keys in `cremas.json`: `naturalLight: true` (two-channel "CTM" frontlight, brightness type 4), `ctmDetect: true` plus `ctmDetectPath` default `/sys/devices/soc/qpnp-wled-20/leds/wled`. That path does not exist (the PM660L WLED is disabled in the DT), so the DC tables and the default paths are used: `dcWarmLightValue` and `dcColdLightValue` (33 steps, 0 then 70/75 .. 255), `dcCTM{Warm,Cold}LightDefault: 183`. Also `vcomPath: /sys/class/hwmon/hwmon%d/device/vcom_value` (scans %d = 0..9), `systemConfigPrefix: /onyxconfig/`, `contrastDefault: 30`, `tp: true`. Defaults in code: `ledRedPath` `/sys/class/leds/red/brightness`, `ledBluePath` `/sys/class/leds/blue/brightness`, `hallCTLPath` `/sys/onyx_misc/hall_ctl`.

### 3.2 OnyxDeviceService (`onyx_device_service`, system_server)

The binder behind `android.onyx.hardware.DeviceController`:

| API | Hardware access |
| --- | --- |
| `setLightValue(type,v)`, `turnOnLight`, `toggleLight`, `lightOn{Boot,Standby,Wakeup,PowerOff}` | `CTMBrightnessController`: type 2 = warm, `/sys/class/backlight/warm/brightness`; type 3 = cold, `/sys/class/backlight/white/brightness`; type 4 = both. Writes the decimal value. Stored in Settings.System `screen_warm_brightness`/`screen_cold_brightness` plus per-channel on/off state keys. Boot restores the state; standby writes 0 to both and remembers what was on; wakeup restores if "restore light on wakeup" is set; power-off writes 0. Broadcasts `onyx.action.OPEN/CLOSE_BRIGHTNESS`. (`FLBrightnessController`, single `pwm-backlight.0`, is not used here.) |
| `led(type,v)` | `LedUtils`: sets `vendor.onyx.red_led` (type 2) or `vendor.onyx.blue_led` (other types) to v; init writes 0/255. |
| `powerCTP(on)` / `isCTPPowerOn` | writes `/sys/onyx_misc/captp_disable` = !on (touch off/on) |
| `powerEMTP(on)` | `/sys/onyx_misc/stylus_disable` = !on (no pen here) |
| `enableHallSensor(b)` / `isHallSensorEnabled` | `/sys/onyx_misc/hall_ctl` = 1/0 (kernel enables/disables the hall IRQ); set from the kcb Power settings (`PowerSettingFragment`, `InitSystemConfigRequest` at boot) |
| `setVCom(v)` / `getVCom` | read directly from `vcom_value`; the write goes through SurfaceFlinger `SET_VCOM` (SF opens the given path, writes the string, then forces a GC16 refresh) |
| `get/setSystemConfig(key)` | files under `/onyxconfig/` |
| standby/power-off timeouts | Settings.System `screen_off_timeout`, `auto_poweroff_timeout` |

`/sys/onyx_misc/key_control`, `vibrator_ctl`, `onyx_reboot`, `captp_fwver`, `onyx_tp_info` are not written by any stock component (the SDK only reads the fw version and tp info).

Frontlight UI (Inno QuickSetting `UtilColdAndWarmLight`): per channel, percent p maps to raw 75 + p*180/100 (75..255), default 183; off = 0 via `closeWarmLight`/`closeColdLight`. The kernel lm3630a driver writes the raw value to LM3630A register 0x03 (bank A, "warm") or 0x04 (bank B, "white"); values < 4 disable the bank. DT: `bank_sel 6`, `bank_swap 0`, `linear_output 0` (exponential mapping), `max_current 0x0a`, `max_brightness 255`, enable GPIO 76.

### 3.3 E-ink update path

Mode word (`android.onyx.ViewUpdateHelper`), used by `View.invalidate(..., mode)`, `View.setDefaultUpdateMode`, `refreshScreen`, and so on:

| Bits | Meaning |
| --- | --- |
| 3:0 | waveform: 0 INIT, 1 DU, 2 GC16, 3 GC4, 4 A2 ("ANIM"), 5 AUTO, 6 REAGL, 11 GCC16, 12 DEEP_GC16 (13 accepted by HWC) |
| 4 | auto (0 = regional) |
| 5 | full update (0 = partial) |
| 6 | wait for completion |
| 7 | combine |
| 8 | dither |
| 9 | invert |
| 10 | convert |
| 11 | dither colour Y1 (else Y4) |
| 12 | REAGL-D (with waveform 6) |
| 16..18 | passed through as kernel flags 0x10000/0x20000/0x40000 (0x10000 = clear-colour fill and wait, 0x20000 = pixels from extbuf, 0x40000 = handwrite; `notes/epdc-engine.md` section 3) |
| 19 | handwriting GU (0x80000) |
| 24 | "X" / Onyx auto (0x1000000) |
| 25 | mono / Onyx GC (0x2000000) |

Named modes: UI_DEFAULT 5, UI_GC 98 (0x62 = GC16|full|wait, also `firstUpdateMode` for a new window), UI_DEEP_GC 108, UI_GCC 107, UI_REGAL 6, UI_DU 1, UI_DU_QUALITY 0x901, UI_A2_QUALITY 0x904, UI_X_A2 0x1000004, UI_MONO_A2 0x2000004, HAND_WRITING_REPAINT 0x80002. App/EAC refresh modes: 0 normal gives 5 (auto), 1 DU gives 0x901, 2 A2 gives 0x904, 3 REAGL gives 6, 4 X gives 0x1000004 (`EACUtils.getUpdateMode`).

Per-frame path:
1. `ViewRootImpl` builds a list of {left, top, right, bottom, mode} (5 ints per entry) from the invalidated rects and calls `Surface.addEpdc(int[])` (`nativeAddEpdc`). The list travels with the buffer (`EpdcWrapper`, flattened in libgui/bufferqueue HIDL).
2. SurfaceFlinger merges the lists by mode (`EpdcWrapper::mergeByMode`), applies system policy (fast mode, bypass, layer filters, GC on new surface, GC interval), and sends at most 99 entries per display with `Composer::commitEpdc` (an extra HWC2 command-buffer command).
3. HWC `PresentDisplay` turns each entry into `onyxfb_update_data` (max 8 per frame) and `HWDevice::Commit` copies them into `mdp_layer_commit_v1` at offset 0x68 (8 x 40 bytes), with the count at offset 0x1a8, then issues `MSMFB_ATOMIC_COMMIT` (0xc0085380) on `/dev/graphics/fb0`. The kernel side is `mdss_fb_atomic_commit_ioctl` then `onyx_epdc_put_image`.

`onyxfb_update_data` (40 bytes, NXP `mxcfb_update_data` shape, same struct as `/dev/ebc` ioctl 0x700c):

| Off | Field | HWC value | SurfaceFlinger `FBDev::refreshScreen` value |
| --- | --- | --- | --- |
| 0 | top | clamped min(t,b) | y |
| 4 | left | clamped min(l,r) | x |
| 8 | width | | clamped to the screen |
| 12 | height | | |
| 16 | waveform_mode | 1,2,3,4 unchanged; 5 becomes 0xff (auto: the kernel uses GC16, or REAGL if enabled); 6 becomes 5 (GLR16); 11, 12, 13 unchanged; anything else logs an error and stays 0 (INIT) | same, but 11/12 are not mapped (they become 0) |
| 20 | update_mode | bit 5 of the mode (0 partial, 1 full) | same |
| 24 | update_marker | global counter starting at 1 | same |
| 28 | temp | 0x14 | 0x1000 if width >= screen_width/2, else 0x28 |
| 32 | flags | 0x1000 if wait bit or REAGL; dither bit: 0x2000 (Y1) for A2/DU, else 0x4000 (Y4); A2 without dither: 0x8000; bit 19: 0x80000; REAGL-D: 0x8000 | REAGL-D: 0x8000; mode bits 16..18 map to 0x10000/0x20000/0x40000 |
| 36 | reserved | 0 | 0 |

Kernel notes: DEEP_GC16 (12) makes the kernel first queue a full-screen DU update with flag 0x100000 (inferred to be a clearing pass). Temperature is fixed at 24 C in the kernel (notes/epdc.md), so the meaning of `temp` here is unclear.

`/dev/ebc` ioctls issued by SurfaceFlinger `FBDev` (and charger/libminui):

| ioctl | Arg | Use |
| --- | --- | --- |
| mmap(size = xres*yres*bpp/8 from fb0) | | extbuf that `MemoryPainter` draws standby/shutdown images into |
| 0x700c | 40-byte update struct | `refreshScreen`/`hwScreenRefresh` |
| 0x700d | {u32 marker, u32} | wait for marker (when the wait bit is set) |
| 0x700e | 0xRRGGBB | set the clear colour, followed by a full refresh with flag 0x10000 (fill with the clear colour and wait) |
| 0x700f | none | clear all pending updates |
| 0x7010 | none | wait all updates complete (`WAIT_FOR_UPDATE_FINISHED`) |
| 0x7009 | int out | REAGL supported |
| 0x700a | int | enable REAGL |
| 0x700b | {int mode, int} | force waveform (system fast mode: A2/DU for everything; -1 resets) |
| 0x7008 | int | follows 0x700b when count > 0 |
| 0x7016 | int | update list size |
| 0x701d | NULL or int 0..15/-1 | sync fb to extbuf / colour filter |
| 0x701f | int | extbuf follows fb |
| 0x7021 | int out | CFA mode (colour panels) |
| 0x7022 | none | wait init complete |
| 0x7024 | int | EPD turbo (`SET_EPD_TURBO`) |
| 0x7025 | int | display orientation |
| 0x7026 | int | grayscale mode |

Gamma/contrast (`APPLY_GAMMA_CORRECTION`: gamma = (101 - v)/K when 0 < v < 100), mono level (binarisation threshold, `APPLY_MONO_LEVEL`, level + 80) and ordered dithering are done in SurfaceFlinger's GLES shaders, not in the kernel (the kernel gamma ioctl 0x7014 is not used by SF).

SurfaceFlinger binder codes (`ViewUpdateHelper`, interface `android.ui.ISurfaceComposer`): 0xff0001 REFRESH_SCREEN(l,t,w,h,mode), 0xff0003 LOCK_WAVEFORM_AND_SCHEME(mode,scheme,count), 0xff0004 APPLY_APPLICATION_FAST_MODE, 0xff000f APPLY_GAMMA_CORRECTION, 0xff0014/0xff0023 REPAINT_EVERY_THING[_WITH_MODE], 0xff0017 WAIT_FOR_UPDATE_FINISHED, 0xff001c SUPPORT_REGAL, 0xff001e SHOW_IMAGE(type,flags), 0xff0024 SET_UPD_LIST_SIZE, 0xff0026 APPLY_GC_ONCE, 0xff0028 SET_VCOM(value,path), 0xff002a ENABLE_REGAL, 0xff0062 SET_GRAYSCALE_MODE, 0x10002d BYPASS(count), 0x100054 FILL_WHITE_ON_WAKEUP(enable,mode), 0x100055 SET_EPD_TURBO, 0x100052 SET_GC_REFRESH_INTERVAL, plus pen/stroke codes (unused without a pen). Full list: `work/userspace-re/jadx-framework/sources/android/onyx/ViewUpdateHelper.java`.

Power transitions in SurfaceFlinger (`setPowerModeInternal`, HWC power modes 0 off, 1 doze, 2 on):
- ON to OFF: `showImage(0)`, which draws the next `images/standby-N.png` into the extbuf and refreshes it.
- ON to DOZE: frame posting is stopped, so the dream's picture stays on the panel.
- OFF/DOZE to ON: if FILL_WHITE_ON_WAKEUP is armed, `clearScreen(mode)` (0x700e plus a full refresh) and then posting resumes. `OnyxPowerManager.fillWhiteOnWakeup` arms it with mode 2 (GC16) on key or power wakeups.
- While off or dozing, REFRESH_SCREEN requests are ignored.

`SHOW_IMAGE` types: 0 standby (`/data/local/assets/images/standby-N.png`, cycling N, falling back to SF assets), 1 low battery (`images/nopower.png`), 2 shutdown (`images/shutdown.png`), 3 reboot (`images/reboot.png`). `ScreenUnit` calls it on shutdown or reboot: it wakes the screen, waits 800 ms, shows the image, then shuts down. Sequence: 0x700f clear updates, optional 0x701d sync, 0x700e clear, and a GC16|wait refresh (0x42) from the extbuf.

### 3.4 Power management (OnyxPowerManager + patched PowerManagerService)

- Idle: `sys.onyx.idledelay` (3000 ms) after the last user activity, while not stay-awake, PMS calls `switchToIdleState`, which writes `freeze` to `/sys/power/autosleep` (`applyQualcommScheme` maps idle to `freeze`) and arms an RTC alarm `onyx_standby_timeout` for the screen-off timeout. The display wake lock is not held in idle, so the SoC suspends to idle opportunistically while the panel keeps its image.
- Standby (sleep): on the standby alarm or a power key press, `goToSleep`, then `switchToMemState`. The units suspend: frontlight off (`lightOnStandby`), media paused if configured, Wi-Fi/BT turned off if configured (`WakelockHelper.shouldTurnOff{Wf,Bt}`). Then broadcast `ONYX_PM_ENTER_MEM_MODE`, arm the `onyx_auto_shutdown` RTC alarm (`auto_poweroff_timeout`, only if low-power work is allowed) and write `mem` to `/sys/power/autosleep`. The doze dream (`config_dozeComponent` = `com.onyx/com.onyx.common.dream.OnyxDaydreamService`) draws the sleep screen (image, calendar, clock and so on; the default image is `/data/local/assets/images/standby-1.png`, maintained by Inno ScreenSaver or the book-cover receiver) and calls `startDozing`.
- Wakeup: only reasons `android.policy:WAKEKEY` and `android.policy:POWER` are accepted, plus `OnyxPowerManager:standbyAlarm` and `WAKE_REASON_POWER_BUTTON` in mem mode; everything else is rejected. On wakeup: fill white (GC16), write `off` to autosleep, resume the units (frontlight restore, Wi-Fi/BT back on). In mem mode user activity other than events 9/10 is ignored and wake locks are filtered by allow lists.
- Auto shutdown alarm: `powerManager.shutdown`; `ScreenUnit` shows the power-off image (low-battery image if the reason is low battery).
- `enableStandbyByPressPowerButton` (default true) can stop the power key from putting the device to sleep.

### 3.5 Hall sensor, keys, touch

- Kernel `onyx-hall` (GPIO 105) reports KEY_POWER (116) when the cover closes (skipped if autosleep is already `mem`), KEY_WAKEUP (143) when it opens, and KEY_POWER from its suspend hook if the cover is closed. `Generic.kl` maps 116 to POWER and 143 to WAKEUP; PhoneWindowManager has no Onyx hall code (the lid switch is unused). The only userspace control is `hall_ctl`.
- Keys: `qpnp_pon` (power 116; resin configured as 158 BACK in the DT), `gpio-keys` (one key, PM660L GPIO 7, 115 VOLUME_UP, wakeup). No Onyx key remapping (`supportCustomKeyMapping` false). Apps may treat volume keys as page keys (EAC `usePageKeyAsVolumeKey`).
- Touch: `fts_ts`. `DeviceController.powerCTP` writes `/sys/onyx_misc/captp_disable`. SurfaceFlinger writes `/sys/onyx_misc/cytp_lo_filter` (Cypress only) and reads pen input devices directly for handwriting (not applicable).

### 3.6 EAC (`/onyxconfig/eac_config`)

JSON written by `OECService` (system_server; "Onyx E-ink Control"), which also listens on the epdc-listener FIFO for app draw, input and activity events. It holds per-app e-ink tuning applied in the app process (Canvas hooks in `OnyxEACCanvasImpl`, the density override in `android.view.Display.updateDisplayInfoByEACConfig`) and in SurfaceFlinger:
- global: `globalContrast` 30 (SF gamma shader), `globalRefreshMode` 0 (normal), `scrollingRefreshMode` 2 (A2 while scrolling), `gcAfterScrolling` true (GC16 after scrolling), `monoLevel` 0, `accessibilityTouchEventDelay`, `cFAColor*` (colour panels only), `eacWhiteSet` (apps EAC applies to), `freezeApps`/`freezeWhiteSet` (app freezer), `preGrantPermissionPkgSet`.
- per app (`appConfigMap`): `dpi` override, `forceFullScreen`, `usePageKeyAsVolumeKey`, `customGammaValue`, `monoLevel`, `useGCForNewSurface`, `fullPMAccess` (bypass wake lock filtering), and `activityConfig.global` with `updateMode` (EAC modes, 3.3), `gcInterval` (full GC16 every N updates, default 20), `fillEAC`/`fillContrast`, `imgEAC`/`imgGamma`, `txtEAC`/`txtBold`, `iconEAC`, `animationType`/`animationDuration` (debounce or throttle of animation frames), `hookEpdc`, `hookRawTouch`.
- `/onyxconfig/iwg_config` holds the Inno per-app refresh modes (same idea).

None of this touches hardware directly; it only chooses update modes and image processing.

## 4. NeoService and com.onyx (kcb-release)

- `com.onyx.neoservice` (NeoService-release): the `INeoService` binder with edge slide-gesture config, the slide indicator and the scroll-refresh delay (Settings.Global, 1000..5000 ms). It handles intent `android.inno.refresh` with `EpdController.applyGCOnce()` + `repaintEveryThing()` (full GC16 refresh). It also handles intents that open Inno QuickSetting/SoftKey. No direct hardware access.
- `com.onyx` (kcb-release): the Onyx system app. It provides settings (power: standby/auto-off timeouts, hall on/off, wake-up type; display refresh modes; frontlight), the doze dream `OnyxDaydreamService` (sleep screen; wake by slide-up or long press injects KEYCODE_POWER; periodic GC every `gcInterval` redraws), the library/launcher parts, OTA hooks and shops.
- Both bundle the Onyx SDK (`com.onyx.android.sdk.device.SDMDevice`, `FrontLightController`), which is only a reflection wrapper around `android.onyx.*` (DeviceController, ViewUpdateHelper, EInkHelper). The SDK's hard-coded paths (`/sys/class/backlight/{warm,white}/brightness`, `/sys/class/hwmon/hwmon0/device/vcom_value`, `/sys/onyx_misc/captp_fwver`) are only reads or fallbacks.
- Inno apps: QuickSetting (frontlight sliders, 3.2), SoftKey (on-screen keys), ScreenSaver (copies the chosen image or book cover to `/data/local/assets/images/standby-1.png`), InnoLauncher, Spp, Ota, SetupWizard, CremaKeyboard, CremaAuth. No hardware access beyond the framework APIs.
- ProductionTest-release: factory test app (VCOM via hwmon, touch or pen reset nodes of other Onyx boards). OnyxOtaService/Ota: OTA via `/data/local/assets/update.zip`.

## 5. LEDs and charging

- Normal operation: stock `BatteryService.Led` through the QCOM lights HAL (writes `/sys/class/leds/<c>/brightness` from the ARGB components and `blink` 0/1). framework-res values: low (< 15 %) and charging: 0xffff0000 (red on); low and not charging: red flashing 125 ms on / 2875 ms off (the HAL sets `red/blink` 1, which uses the qpnp PWM LUT breathing pattern from the DT); charging: red; full (status 5): 0xff0000ff (blue); otherwise off. No Onyx override. Green exists in the DT but has no user.
- Offline charger (`/system/bin/charger`, healthd charger mode): on every animation frame it sets `vendor.onyx.red_led` = 1 while the battery status is CHARGING (2) and 0 otherwise. It draws through `/dev/ebc` refreshes. On unplug it shuts down after 10 s, showing `charger_shutdown` from resource dir `/onyxconfig` or the built-in `charger/shutdown`.
- `DeviceController.led`/`setLedColor` (the `vendor.onyx.*_led` props) are exposed to apps, but no stock app calls them.

## What a mainline port needs

Display (e-ink):
- A refresh interface that carries per-region update requests alongside frames: rect plus waveform (INIT/DU/GC16/GC4/A2/GLR16/GLD16/GL16/DU4), partial vs full, wait/marker, and dither flags. Stock sends at most 8 regions per commit. Without it, a DRM driver has to infer regions from damage clips and pick modes by policy.
- Stock policy worth copying: GC16 full for a new window or first draw; AUTO/partial (effectively GC16 partial) for normal UI; A2 or DU with Y1 dithering for scrolling and fast mode, followed by a GC16 full once scrolling stops; a full GC16 every N (20) partial updates; GC16 full with white fill on wakeup; REAGL for text if the waveform supports it (this one does: GLR16/GLD16).
- A way to show a sleep image before suspend, and to keep the panel untouched (no clear, PMIC off) while suspended.
- Portrait orientation: the panel is 1448x1072 landscape; stock rotates by 270 (`ro.sf.hwrotation`, kernel `sf_rotation`). 300 dpi.
- Waveform: stock uses `/waveform/eink_waveform.wbf` (ship it as firmware). Optionally read the panel SPI flash (layout in 2.1) to get the panel's own .wbf, part number and VCOM.
- VCOM: -2.23 V (`/onyxconfig/com.android.vcom` = 223), already in the TPS65185 EEPROM (mainline reads VCOM1 0xdf without writing it).
- Contrast/gamma, mono threshold and dithering are compositor-side (GL shader) extras.

Frontlight:
- Two independent backlight devices, LM3630A bank A = warm and bank B = white (cool), 0..255 raw, exponential mapping (`linear_output 0`), max current code 0x0a, values < 4 turn a bank off. Mainline `lm3630a_bl` supports this (two banks, `ti,linear-mapping-mode` absent). The UI range is 75..255 per channel with default 183; colour temperature is the warm/white ratio. Turn both off in suspend and restore on resume (stock does this in userspace).

Power and sleep:
- Stock suspends aggressively: s2idle (`freeze`) about 3 s after the last input while "awake", and `mem` after the screen-off timeout, with RTC alarms driving standby and auto power-off. Wakeup sources: power key, hall open (KEY_WAKEUP), RTC. Wi-Fi/BT optionally off in sleep. A mainline port needs working s2idle/deep suspend, the PM660 RTC wake alarm, and the panel left static across suspend.

Hall sensor:
- GPIO 105 hall switch (with `hall_vdd` supply). Stock turns it into KEY_POWER/KEY_WAKEUP. For mainline, `gpio-keys` with EV_SW SW_LID is cleaner (userspace: lid close suspends, lid open resumes), plus a user toggle to ignore it.

LEDs:
- PM660L RGB LED (qpnp-leds / mainline `leds-qcom-lpg`): red = charging or low battery (blinking when low and not charging), blue = full, green unused. Map it to power-supply triggers (`charging` on red, `full` on blue) or a small userspace policy.

Touch and keys:
- A touch disable toggle (stock `captp_disable`) is optional, for example to lock touch while the cover is closed.
- Keys: power (PON), a volume-up key on PM660L GPIO 7, resin mapped to BACK.

Audio (if needed): two Awinic AW881xx smart amps on SEC_MI2S with the `/vendor/firmware/awinic/*` config.

Not needed: the `/dev/onyx/epdc-listener` FIFO, EAC/OECService, NeoService, the pen/`onyx_tpd` code, and `key_control`/`vibrator_ctl`/`onyx_reboot` (no userspace user).
