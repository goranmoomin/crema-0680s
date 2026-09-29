# E-ink display driver design (Crema S, Onyx Poke3, SDM636)

Design study for a mainline Linux EPD driver: prior art, what userspace expects, architecture options and a staged plan. Builds on `notes/epdc.md` (stock software EPDC), `notes/display-bringup.md` (raw frames working on mainline), `notes/stock-userspace.md` (Android update requests) and `mainline/drivers/panel-onyx-epd.c` / `mainline/tools/epdtest.c`.

Researched 2026-09-29 through the patchwork.kernel.org REST API, GitHub, Codeberg and sr.ht (git clones). lore.kernel.org sits behind a bot wall and was not fetched; lore links below are built from message IDs, patchwork links were read.

## 1. Constraints from this hardware

| Item | Value | Source |
| --- | --- | --- |
| Scanout | one DSI command-mode frame of 417x1083 RGB565 per EPD frame; mainline layout: control signals in the low byte, 4 pixels x 2-bit drive codes in the high byte | display-bringup.md |
| Frame timing | transfer 11.4 ms; stock runs back to back at about 82 Hz, epdtest paces 85 Hz (the .wbf rate) | display-bringup.md |
| Per-frame GPIOs | 53 high after the kickoff reached the MDP (software TE into GPIO 59), low after the flip event (end of transfer). A TE before the kickoff is ignored and the MDP self-starts 33 ms later. GPIO 43 (bridge MD pin) can stay high for the whole update (E1) | display-bringup.md |
| Panel geometry | 1448x1072 landscape; portrait (x, y) is panel row 1071 - x, column y (stock rotation 270) | display-bringup.md |
| Waveform | `eink_waveform.wbf`, mode version 0x19, 32 levels, 14 temperature ranges, modes INIT/DU/GC16/GL16/GLR16/GLD16/A2/DU4; GC16 is 38 frames (0.45 s) at 24 C, up to 131 frames (1.5 s) at 0 C; INIT up to 163 frames | epdc.md section 2 |
| PMIC | TPS65185 at i2c 0x68: WAKEUP 113, VCOM_CTRL 106, PWRGOOD 52, PWRUP 93 unused; stock powers up per update and down 500 ms after the last frame; VCOM -2.23 V, already in the chip's EEPROM | epdc.md section 3 |
| Temperature | stock never measures it (fixed 24 C); TPS65185 TMST is available | epdc.md section 6 |
| Stock engine | CPU (NEON) builds frames from per-row segment tables with up to 127 concurrent LUTs; update requests are rect + waveform + partial/full + marker (mxcfb shape) | epdc.md, stock-userspace.md |

Two consequences drive the whole design. First, the raw msm connector is not a display: anything that scans normal pixels into it while the PMIC is on drives the panel with garbage, so it must never be offered to ordinary KMS clients. Second, every EPD frame needs CPU work and two GPIO edges timed against the MDP kickoff, so whoever owns the engine also owns frame pacing.

## 2. State of the art

### 2.1 Rockchip EBC (PineNote, RK3566)

- Samuel Holland, "[RFC 00/16] drm/rockchip: Rockchip EBC ("E-Book Controller") display driver", 2022-04-13: https://lore.kernel.org/all/20220413221916.50995-1-samuel@sholland.org/ (patchwork: https://patchwork.kernel.org/project/dri-devel/cover/20220413221916.50995-1-samuel@sholland.org/). Tree: https://github.com/smaeul/linux/tree/rk35/ebc-drm-v5. No v2 was ever posted.
- Design: DRM CRTC/plane/connector, panel via panel-simple (ED103TC2, patch 14) with extra EPD timings squeezed into `drm_display_mode` (hskew, CLKDIV2). XRGB8888 converted to Y4 in software. Damage clips feed a queue of areas; non-overlapping areas refresh concurrently, overlapping ones wait. A refresh kthread drives frames. "Diff mode" drives only changed pixels (partial). The hardware can do LUT lookups ("3-window mode") or take a 2-bit phase buffer per frame ("direct mode", software LUT, patch 12: "much higher CPU usage. This limits the frame rate below the panel's ideal 85 Hz" on the Cortex-A55, 1872x1404). VBLANK events complete when pixels are copied to the shadow buffer (fake vblank).
- Waveform: patch 01 "drm: Add a helper library for EPD drivers" (`drm_epd_helper.c`, GPL-2.0 OR MIT): parses the PVI `.wbf` from `request_firmware("rockchip/ebc.wbf")`, per-mode-version tables mapping DRM_EPD_WF_{RESET,A2,DU,DU4,GC16,GCC16,GL16,GLR16,GLD16} to file modes, decodes one waveform for one temperature into 4/5-bit, packed or unpacked LUTs. Its table for mode version 0x19 (DU 1, GC16 2, GL16 3, GLR16 4, GLD16 5, A2 6, DU4 7, 5-bit) matches our file exactly.
- Temperature and power: IIO channel from Holland's own TPS65185 driver (`tps65185-regulator.c`, IIO temperature, in the PineNote trees), supplies `panel`, `vcom`, `vdrive` taken by the EBC driver, runtime PM with 2 s autosuspend.
- Userspace API: standard KMS plus module parameters. Maximilian Weigand's fork (https://github.com/m-weigand/linux/tree/branch_pinenote_6-12-11) adds `default_waveform`, `bw_mode` (Y4, dithered Y1, thresholded Y1, Y2), `auto_refresh` + `refresh_threshold` (full refresh after N screen areas of partial damage) + `refresh_waveform`, `temp_override`, and three driver ioctls (global refresh, off-screen image for suspend, buffer extraction for debugging). A D-Bus service wraps them for GNOME (https://github.com/PNDeb/pinenote_dbus_service).
- hrdl's rewrite (https://git.sr.ht/~hrdl/linux, branch `v6.19_ebc_custom`, head "rockchip_ebc: switch to scoped_ksimd() API"): per-pixel scheduling in NEON (`rockchip_ebc_blit_neon.c`, GPL-2.0, about 1250 lines), a custom LUT file (`rockchip/custom_wf.bin`, "CLUT0002", generated from the .wbf by `wbf_to_custom.py` in https://git.sr.ht/~hrdl/pinenote-shared, GPL-3.0), per-pixel hints (bit depth Y1/Y2/Y4, threshold or dither, redraw) set per rectangle with `DRM_IOCTL_ROCKCHIP_EBC_RECT_HINTS`, driver modes NORMAL/FAST, early cancellation of in-flight pixels, XRGB8888/RGB565/R8 input.
- Status: out of tree. Only the TPS65185 PMIC and pinctrl of the PineNote are in mainline DTS (`rk3566-pinenote.dtsi`, no EBC node). Other RK EBC users are also out of tree (for example https://github.com/Enter-tainer/hwn10pro-eink, RK3576, userspace library).

### 2.2 i.MX EPDC (Kobo, Tolino)

- Andreas Kemnade, "[RFC 0/6] drm: EPDC driver for i.MX6", 2022-02-06: https://lore.kernel.org/all/20220206080016.796556-1-andreas@kemnade.info/. Maintained out of tree up to 6.19 with suspend and a common `fsl,imx-epdc` compatible (branch `kobo-6.19-test`, i.MX50 support in `kobo-imx50-6.19`, 2026-02): https://github.com/akemnade/linux. Licence GPL-2.0+ (based on the NXP driver).
- Design: `drm_simple_display_pipe`, XRGB8888 only, damage clips; each clip becomes an NXP-style update (`WAVEFORM_MODE_AUTO`, `UPDATE_MODE_PARTIAL`) in the ported NXP update queue with collision handling; the EPDC hardware does the LUTs. No userspace API for waveform selection ("That is also IMHO something for a second step"). fbdev emulation via `drm_client_setup`.
- Waveform: `request_firmware("imx/epdc/epdc.fw")`, NXP `.wrf` layout (converted from `.wbf` by inkwave, https://github.com/fread-ink/inkwave, GPL-2.0, or the vendor file).
- Temperature: `epd-thermal-zone` DT string, `thermal_zone_get_zone_by_name()`. PMIC through regulators.
- Review: DT binding comments (Rob Herring, Krzysztof Kozlowski: generic node name, typed properties; Jonathan Neuschaefer: panel timings maybe in a separate panel node). No v2 on the list.
- I found no eLCDIF-based ("EPDC-less") EPD driver from Kemnade; his work uses the SoC EPDC. The eLCDIF approach is the reMarkable 2 (2.3). Mainline has no EPDC display driver at all.

### 2.3 EPDs on plain LCD controllers (software TCON, our case)

- reMarkable 2 (i.MX7D eLCDIF): mainline has `eink,vb3300-kca` in panel-simple (Alistair Francis, v6: https://patchwork.kernel.org/project/dri-devel/patch/20210801004701.831-1-alistair@alistair23.me/) with timings in pixel clocks (334x1405 at 40 MHz), and the SY7636A PMIC, but the LCDIF enable (v20 4/4, https://patchwork.kernel.org/project/linux-pm/patch/20220330094126.30252-5-alistair@alistair23.me/) never landed, so the display is not usable on mainline. Waveforms run in userspace: reMarkable's proprietary SWTCON inside its UI, and waved (https://github.com/matteodelabre/waved, GPL-3.0), an experimental open userspace driver that parses the `.wbf` and generates frames.
- PocketBook Touch Lux 3 (Allwinner A13), Ondrej Jirman, https://codeberg.org/megi/linux/src/branch/pb-7.2. Originally (2019) an fbdev driver with a kernel NEON composer bit-banging the panel protocol through DEBE + TCON0. In August 2026 reworked (commit f8c9110a8c53) into a V4L2 output scanout driver: userspace composes complete frames (control template + waveform data, GPU via PRIME import), uploads a 256-entry palette of pin words and TCON timings with private ioctls, and queues frames that scan back to back; a 64-byte per-frame header carries VCOM and a repeat count. "The kernel-side NEON composer and the custom cdev interface are gone." Same series ports PocketBook needs into the mainline TPS65185 driver (refcounted WAKEUP with regmap resync, power-good polling fallback, rail-by-rail PG report, enable delays).
- PocketBook Verse (Allwinner B288): base SoC support only, "[PATCH v2 00/11] ... add B288 and the PocketBook Verse board", 2026-09-27: https://patchwork.kernel.org/project/linux-arm-kernel/cover/20260927151016.186493-1-pmazzini@gmail.com/. No display yet.
- Stock Onyx (this device): kernel CPU engine hooked into the vendor mdss driver (`notes/epdc.md`).
- Holland's RFC cover letter already names this case ("EPDs connected to dumb LCD TCONs", reMarkable 2 and PocketBook) and proposes a kernel "wrapper layer to do the waveform lookups in kernelspace" so that normal userspace and fbcon work. Nothing was posted.
- External TCONs (IT8951/T1000-class) and FPGA controllers (Modos Glider/Caster, https://github.com/Modos-Labs/Glider, host-controlled regional update and mode switching over USB) do the waveforms themselves and are not comparable.

### 2.4 E-paper with integrated controllers (API precedent only)

- `drm/tiny/repaper.c` (Pervasive Displays, SPI): kernel runs the multi-stage update, temperature from `pervasive,thermal-zone`. `drm/tiny/pixpaper.c` (mainline since 6.18). Waveforms are in the controller OTP.
- Solomon SSD16xx (TI, Devarsh Thakkar): v1 2026-04-30, v2 2026-09-27 (https://patchwork.kernel.org/project/devicetree/cover/20260927182329.4193961-1-devarsht@ti.com/) exposes refresh mode (partial/full/fast), colour mode and session management as plane properties, formats XRGB8888 and R1. Thomas Zimmermann on v1 (https://patchwork.kernel.org/comment/26926379/): "All these properties should go away. There is (mostly) no reason why any of this should be of interest to user space", "Your driver should make good decisions about hardware configuration. Users should not override them", and remove all module parameters. v2 keeps the properties; unresolved.

### 2.5 PMIC and temperature drivers

| Driver | Status | Interface |
| --- | --- | --- |
| `ti,tps65185` (Kemnade), `drivers/regulator/tps65185.c` | mainline since v7.0 (https://github.com/torvalds/linux/commit/b0fc1e770194) | regulators `v3p3`, `vposneg` (ACTIVE bit or PWRUP GPIO, waits for PG IRQ), `vcom` (VCOM1/VCOM2 in 10 mV steps, enable via `vcom-ctrl-gpios`); hwmon temperature with `HWMON_C_REGISTER_TZ` (thermal zone). WAKEUP held high from probe; no UPSEQ/DWNSEQ programming |
| Holland's TPS65185 (PineNote trees) | out of tree | regulators + IIO temperature channel |
| megi's port onto the mainline driver (pb-7.2, commit c10b6eacc1e6) | out of tree, 2026-08 | refcounted WAKEUP/sleep with cache resync and VCOM rewrite, PG polling, delays |
| `silergy,sy7636a` (mfd + regulator + hwmon) | mainline since 2021 (8c485bedfb78) | used by reMarkable 2 |
| `fitipower,fp9931` / JD9930 (Kemnade) | mainline since 6.19 (12d821bd13d4) | Kobo Clara 2E |

Temperature in DRM EPD drivers: thermal zone by name (mxc-epdc, repaper), IIO channel (rockchip-ebc). Holland and Kemnade agreed in the binding review that a thermal zone referenced by phandle is preferable (https://patchwork.kernel.org/comment/24817717/).

### 2.6 Waveform formats and helpers

- PVI `.wbf` is what panel vendors ship; the kernel already contains a `.wbf` loader in `drivers/video/fbdev/metronomefb.c` (2008). Holland's `drm_epd_helper` is the only posted generic parser (RFC only). Userspace parsers: our `tools/wbf_parse.py`, waved, inkwave (to NXP `.wrf`), hrdl's `wbf_to_custom.py`, m-weigand's Python tools.
- Vetter on file selection (https://patchwork.kernel.org/comment/24873212/): "make sure you put the right file into the firmware directory". Holland proposed that the on-disk file always be the panel's `.wbf` and any reformatting happen in the kernel; Maxime Ripard disliked parsing files the kernel does not control but did not block it.
- Grayscale formats now exist in `drm_fourcc.h`: `DRM_FORMAT_R1/R2/R4/R8` and `D1/D2/D4/D8` ("darkness").

### 2.7 Summary

| Project | Userspace API | Waveform processing | Waveform loading | Temperature / PMIC | Upstream |
| --- | --- | --- | --- | --- | --- |
| rockchip-ebc (Holland) | KMS, damage clips, module params | EBC LUT hw, or CPU (direct mode) | `.wbf` via `drm_epd_helper` | IIO; regulators | RFC 2022, no v2 |
| rockchip-ebc (m-weigand) | + params (bw_mode, auto_refresh...), 3 ioctls, D-Bus wrapper | same | same | same | out of tree |
| rockchip-ebc (hrdl) | + per-rect hint ioctl, mode ioctls | CPU NEON per-pixel scheduler | custom LUT file from `.wbf` | same | out of tree |
| mxc-epdc (Kemnade) | KMS, damage clips, AUTO/partial only, fbdev | EPDC hardware | `.wrf` firmware | thermal zone by name; regulators | RFC 2022, out of tree to 6.19 |
| sun5i-eink (megi) | V4L2 output of raw frames + palette/timing ioctls | userspace (GPU/CPU) | userspace | TPS65185 (mainline driver + patches) | out of tree |
| reMarkable 2 | raw fbdev/KMS frames | userspace SWTCON (waved) | userspace | SY7636A (mainline) | display not enabled |
| stock Onyx (Crema S) | `/dev/ebc` mxcfb-like ioctls, fb0 commits with update lists | kernel CPU (NEON) | `.wbf` firmware | fixed 24 C; TPS65185 | vendor 4.4 |
| SSD16xx (TI) | KMS + plane properties | controller OTP | none | controller | v2 under review, properties contested |

### 2.8 Maintainer positions relevant here

From the replies to Holland's cover letter (https://patchwork.kernel.org/project/dri-devel/cover/20220413221916.50995-1-samuel@sholland.org/):

- Maxime Ripard (https://patchwork.kernel.org/comment/24816390/): power the EPD like panel self refresh; "If exposing the panel as a KMS connector can damage the display, I don't think we should expose it at all ... The default, trivial, case where an application just comes up and tries to display something should somewhat work"; a separate panel driver is needed for EPDs on LCD TCONs.
- Daniel Vetter (https://patchwork.kernel.org/comment/24873212/): drivers without real vblank send the event "when the driver is done with refresh/upload"; the blitter belongs in a V4L2 mem2mem device set up by userspace; for EPDs on LCD TCONs that could be damaged, "the kernel gets to apply the waveform stuff internally, which I really don't like but oh well. We have plenty of cpu slicing and dicing in other spi/i2c/usb drivers too."
- Vetter on a KMS driver that transparently pipes commits through another KMS device (https://patchwork.kernel.org/comment/24879228/, https://patchwork.kernel.org/comment/24887090/): "Doing that in the kms driver side in the kernel feels very wrong to me"; asked whether such an architecture has "a close to 0% chance": "Yup."
- Zimmermann 2026 (2.4): no refresh-mode properties or module parameters; the driver decides.
- Precedent for a raw panel that only a dedicated program drives: `drm/panel/panel-summit.c` (Apple Touch Bar DSI panel, mainline since 6.15) and `drm/tiny/appletbdrm.c` set `display_info.non_desktop = true`, so compositors and the fbdev client skip them (`drm_client_modeset.c` ignores non-desktop connectors), and the userspace daemon tiny-dfr draws on them.

## 3. What userspace expects

### 3.1 Conventions

- Partial update: only pixels whose level changes are driven (no flash; ghosting accumulates). Full update: every pixel in the region is driven through the whole waveform (flash, cleans ghosting). Stock encodes this as two LUT variants per mode (partial LUT has new == old entries zeroed).
- Waveform choice: GC16 for quality/full, GL16 or REAGL (GLR16/GLD16) for text without flash, DU for fast mono (any gray to black/white), A2 for animation/scrolling (black/white to black/white only, needs a DU or GC16 first), INIT to clear an unknown screen. "AUTO" in NXP and stock drivers picks DU when all transitions are mono, else GC16.
- Periodic cleanup: a full GC16 every N partial updates (stock `gcInterval` 20, KOReader "full refresh every N pages"), or when accumulated partial area exceeds a threshold (rockchip-ebc `refresh_threshold` 20 screen areas).
- Synchronisation: clients wait for an update to finish before suspend or a screensaver (mxcfb `WAIT_FOR_UPDATE_COMPLETE` with markers, stock `0x700d`/`0x7010`).
- Before suspend the application draws a sleep image and waits for it; while suspended the PMIC is off and the image stays.

### 3.2 Desktops on the PineNote

- GNOME (Debian image, https://github.com/PNDeb) uses stock KMS damage with the driver's policy, a mutter patch that only teaches mutter the DPI connector type, optional mutter patches capping the compositor refresh to 5-15 Hz, a GNOME extension and a D-Bus service for global refresh, default waveform, black/white mode and the off-screen image.
- Sway users switch hints per window: hrdl's `sway_waveform.py` listens to sway IPC and sets per-rectangle hints by `app_id` (mpv: Y1 dithered, KOReader: Y4, kitty: Y2 with redraw, browsers: Y4 with redraw). WinkShell (https://github.com/hmpthcs/WinkShell) collects sway configurations for EPDs.
- wlroots, mutter and weston attach `FB_DAMAGE_CLIPS` to atomic commits; fbdev emulation reports damage through `DIRTYFB`. So a driver that works from damage plus a good policy is usable unmodified; per-window hints are an optional extra.

### 3.3 KOReader

- Refresh API (koreader-base `ffi/framebuffer.lua`): `refreshFull`, `refreshPartial`, `refreshNoMergePartial`, `refreshFlashPartial`, `refreshUI`, `refreshNoMergeUI`, `refreshFlashUI`, `refreshFast`, `refreshA2`, `refreshWaitForLast`, each with a rectangle. Backends map these to device waveforms: `framebuffer_mxcfb.lua` (Kobo, Kindle, PocketBook, Cervantes, reMarkable 1: `MXCFB_SEND_UPDATE` with waveform, full/partial, marker, dithering flags, then marker waits), `framebuffer_sunxi.lua` and `framebuffer_ion.lua` (Kobo Allwinner/MTK), `framebuffer_qtfb.lua` and `framebuffer_blight.lua` (reMarkable userspace display servers over a UNIX socket and shared memory, with UPDATE and SET_REFRESH_MODE messages).
- The SDL3 backend implements only `refreshFullImp` (every other type falls through to it), presents the whole window on every repaint, and SDL3's Wayland backend damages the full surface every frame; it works under an EPD compositor but relies entirely on the compositor/driver policy (sway users hint it by `app_id`). Details and the rest of the userspace ecosystem: `notes/epd-ecosystem.md`.
- KOReader renders 8-bit grayscale natively on e-ink devices, and handles evdev input, sysfs frontlights (two-channel "natural light" on Kobo), battery and suspend per device port. A Crema S port is a new device plus a framebuffer backend; the qtfb backend (about 200 lines of Lua) is the model for a socket + shared-memory backend.

### 3.4 Requirements for a Crema S driver

1. Work unmodified with damage-only clients (compositors, fbcon if kernel-side): per-pixel diff, AUTO waveform choice, coalescing of updates that arrive while pixels are still moving, periodic GC16.
2. Offer KOReader an mxcfb-equivalent path: rectangle + waveform + full/partial + dither + marker, and marker waits.
3. Portrait 1072x1448 at 300 dpi as the default logical orientation (touch and rotation must agree).
4. Suspend: finish or cancel updates, PMIC off, keep the image; a sleep image drawn by userspace first.
5. Never scan out anything but idle frames or waveform frames while the PMIC is on.

## 4. Architecture

### 4.1 The engine (common to all options)

- State per panel pixel: current 4-bit level, target level, waveform slot and frame index (3 bytes x 1.55 M pixels = 4.7 MB), as hrdl does; this is simpler to get right and to vectorise than stock's per-row segment lists. Collision rule to start with: a pixel that is mid-waveform keeps going and picks up its newest target when it finishes (DC balance preserved); early cancellation later if latency demands it.
- LUTs: 4-bit LUTs built from the 5-bit wbf data exactly as stock does (`lut[new*16+old] = wbf[f][2*new][2*old]`, partial variant with new == old zeroed), per mode and temperature range, built lazily and cached; `tools/wbf_export.py` already produces them.
- Per frame: for active pixels only (bounding box of pixels in flight), look up the drive code and pack 4 pixels into the data byte of word `DATA_POS + row*417 + x/4` (high byte in the mainline layout). Scanout buffers are pre-filled once with the control template; rows idle in this frame get zero data only if that buffer had data there before (per-buffer dirty row range). Never read scanout buffers: msm dumb buffers are write-combined (epdtest already reads the template from a cached copy).
- Input conversion once per update, not per frame: XRGB8888 gray = (77 R + 151 G + 28 B) >> 8 (stock), R8 >> 4, rotation folded into the same pass, optional ordered dithering for DU/A2 (Bayer or blue noise tables as in hrdl's driver).
- Policy (AUTO): first update after power-on GC16 full (INIT if the content is unknown, as stock at boot); per damage rect DU if every changed pixel goes between mono levels, else GL16 (or GLR16) partial; count partial updates and area, then a GC16 full after N updates or an area threshold once input is idle; the first A2 after a non-A2 update becomes DU (stock rule).
- Power: PMIC on at the first frame of an update (V3P3, ACTIVE, PG, VCOM; 53 ms with the mainline driver), off 500 ms after the last frame (stock), TC358762 SYSPMCTRL sleep with it. Temperature from the TPS65185 at update start if the cached value is older than about 60 s, fallback 24 C (what stock always uses).

### 4.2 Frame pacing and CPU budget

- Budget: one frame per 11.76 ms at 85 Hz; the transfer takes 11.4 ms, so the next frame must be generated while the current one is sent (epdtest does this with two buffers) and the next kickoff must follow the flip event immediately.
- Cost: epdtest's `fill_image` (1072 rows x 362 words, 4 LUT lookups each, scalar C) keeps up on the device for full-screen GC16: paced at 85 Hz, runs measure 81 to 85 Hz with the longest frame 12.5 to 15 ms. `prepare_frame` for a full-screen GC16 frame takes 7.3 to 7.8 ms on any core, 64 % of the 11.76 ms budget (0.32 ms on the build VM's Apple silicon core). Mainline has no CPU clock or cpufreq driver for this SoC yet: the Silver cores (cpu0, 5-7, A53-class) run at 1.38 GHz and the Gold cores (cpu1-4, A73-class) at 600 MHz, as the bootloader leaves them. So a per-pixel engine needs either working CPU clocks (Gold at 1.8 GHz), NEON or several threads (E3). Holland's scalar direct mode could not reach 85 Hz on RK3566 A55 cores at 2.6 MP; stock (NEON) and hrdl (NEON) do. A per-pixel engine adds the state advance; conversion and dithering run once per update. Memory traffic is small (776 KB of data bytes per frame, 66 MB/s).
- Jitter: a late frame only lengthens the undriven gap between frames; Holland reports slightly lower gray accuracy below 85 Hz, not damage. Run the frame loop at real-time priority (SCHED_FIFO thread or kthread).
- TE: the current scheme needs GPIO 53 raised after the kickoff reached the MDP; epdtest detects it by polling the PINGPONG line counter through `/dev/mem` (no misses) or uses a fixed delay (`EPD_TE_US`; 1000 us had no misses in one run, 500 us one). Mainline DPU 3.x can take TE from an internal watchdog timer instead of the pin (`qcom,te-source = "timer0"` on the DSI endpoint, frame rate from the mode's vrefresh; `dpu_hw_setup_vsync_sel`). That was the first bring-up setup and needs no GPIO 53, but the transfer and the flip latency must fit in one tick: at stock's pixel clock the stock mode (vtotal 1113, 90 Hz) hit every other tick (45 Hz) and vtotal 1300 ran at 76.5 Hz, below the waveform's 85 Hz (display-bringup.md). E2 closed that route: vtotal 1250 gives 79 Hz with occasional missed ticks, and a faster pixel clock (47.5 MHz for 85 Hz) corrupts the image because the bridge re-times lines at about 10 us each, which stock's 41.87 MHz just matches. So 85 Hz needs the GPIO 53 software TE; timer0 at about 77 to 80 Hz remains a fallback that needs no GPIO and no `/dev/mem`. GPIO 43 can stay high for the whole update (E1), so GPIO 53 is the only per-frame GPIO.

### 4.3 Options

(a) Separate DRM device in front of msm. A driver registers its own KMS device (one CRTC/plane/connector, 1072x1448, XRGB8888/RGB565/R8, damage clips, gem-shmem with shadow-plane helpers, fbdev client, fake vblank when the update is accepted) and feeds raw frames to msm through an in-kernel `drm_client` on the msm device: `drm_client_init`, client buffers for 3 raw frames, and per frame an atomic flip (either `drm_client_modeset_commit`, which blocks, or a hand-built nonblocking atomic state with flip-done waits). The msm `drm_device` can be found in the panel's `get_modes` (connector->dev), so the engine can live in the panel-onyx-epd module ("owning the panel driver"); the raw msm connector is marked `non_desktop` so msm's fbdev and compositors ignore it. PMIC through the regulator API, temperature through a thermal zone phandle, waveform through `request_firmware`.

(b) Engine inside the panel or bridge driver of the msm pipeline. A `drm_panel` or `drm_bridge` never sees plane contents, so this only works if the panel module registers its own DRM device (which is (a)) or if msm routes framebuffer contents to a panel hook (unprecedented). Useful only as the place where (a) lives.

(c) Userspace daemon. Grows out of epdtest: it is DRM master of the msm card (raw connector marked `non_desktop` in panel-onyx-epd), owns the template, GPIOs (GPIO v2 uAPI), PMIC (mainline TPS65185 driver through `regulator-output` userspace consumers, as epdtest does now), temperature (hwmon) and the engine. Clients: a UNIX socket + memfd protocol with mxcfb semantics for KOReader; for a desktop, a headless wlroots compositor (sway or labwc with `WLR_BACKENDS=headless,libinput`) whose output the daemon captures with damage (`ext-image-copy-capture-v1`, or `wlr-screencopy` `copy_with_damage`), with per-`app_id` hints over compositor IPC. fbdev emulation from userspace is not possible (CUSE has no mmap).

(d1) Engine inside msm: the DPU CRTC for this encoder advertises the logical mode, a generic EPD helper consumes plane contents and the DPU scans out helper-generated raw frames; the cmd-mode kickoff path gets a hook for TE and GPIO 43. This is Holland's "wrapper layer" applied to msm.

(d2) Virtual KMS device plus userspace engine: evdi (https://github.com/DisplayLink/evdi, module GPL-2.0-only, library LGPL-2.1) gives compositors a normal KMS card and the daemon reads pixels plus dirty rectangles with `evdi_grab_pixels`.

(d3) GPU-generated frames: compose or even compute waveform frames on the Adreno 509 (freedreno GLES) into a PRIME-imported scanout buffer, as megi now does on the A13. An optimisation for (c), not needed at 1.55 MP.

| Option | Pros | Cons | Upstream odds |
| --- | --- | --- | --- |
| (a) KMS device + drm_client on msm | every KMS client works (fbcon, Xorg, any compositor, SDL KOReader); kernel owns PMIC safety, suspend and real-time pacing; no msm changes | largest kernel effort; two DRM devices; TE after a blocking commit needs a timer, a second thread or E2; policy tuning needs downstream uAPI (ioctls/params) that maintainers reject | very low: the KMS-over-KMS shape Vetter called close to 0 % |
| (b) in panel/bridge | engine next to the power sequencing | not possible without becoming (a) or patching msm | none as a standalone design |
| (c) userspace daemon | reuses epdtest, fastest to usable, crashes do not take the kernel down, policy lives in userspace (what DRM maintainers want), matches rM2/waved, sun5i-eink and Touch Bar precedents; kernel side stays small and upstreamable | no fbcon or boot console on the panel; each client needs the protocol or runs under the headless compositor (one extra copy); PMIC must be switched off if the daemon dies (systemd stop hook; panel driver turning the PMIC off on CRTC disable) | good for the kernel parts; the daemon needs no kernel uAPI |
| (d1) inside msm | the "proper" single-device design; fbcon and all clients work; kickoff hook solves TE | invasive DPU changes for one device; needs msm and DRM maintainer buy-in plus an accepted EPD helper | low, high effort |
| (d2) evdi | any compositor without a headless setup | out-of-tree DKMS module, extra copy | n/a |
| (d3) GPU frames | offloads the CPU | Mesa dependency, sync complexity | n/a |

### 4.4 Recommendation

1. Write the engine once as a self-contained C library (no libc in the hot loops, own code under GPL-2.0-only or dual GPL-2.0/MIT so it can move into the kernel) and host it first in a userspace daemon, option (c). It is the shortest path to KOReader and a desktop, it keeps crashes out of the kernel, and it matches where DRM maintainers want policy: in userspace, with the raw scanout exposed as a `non_desktop` connector like the Touch Bar.
2. Desktop through a headless wlroots compositor plus capture with damage; KOReader through a native socket backend (or as an SDL client under the compositor with `app_id` policy until then).
3. Keep (a), hosted in the panel-onyx-epd module with a `drm_client` on msm, as the downstream kernel option if fbcon/boot splash, arbitrary KMS clients or pacing robustness turn out to matter. The shared library makes the move mechanical. Do not pursue (b) alone or (d1) unless an upstream EPD helper effort revives.
4. E1 and E2 are done: GPIO 43 is raised once per update, and GPIO 53 stays as a per-frame software TE (line-counter poll through `/dev/mem`, or a fixed delay of about 1 ms after the flip), with timer0 at about 77 to 80 Hz as the fallback without either.

## 5. Staged plan

### Stage 0: experiments (existing tools)

| Id | Experiment | Decides |
| --- | --- | --- |
| E1 | GC16 image with GPIO 43 held high (`EPD_OE`) vs gated; check by eye | whether per-frame GPIO 43 is needed. Done: not needed; a GC16 test card after INIT and a GC16 test card to photo transition with GPIO 43 held high are clean |
| E2 | `qcom,te-source = "timer0"` with `EPD_NO53` and a mode that leaves the transfer about 1.7 ms of slack per tick at 85 Hz (for example pclk 47.5 MHz, vtotal 1337); watch "frame took" logs and PINGPONG counts | whether GPIO 53 (software TE) and the `/dev/mem` poll can go. Done: not at 85 Hz. At stock's pclk timer0 gives 46 Hz with vtotal 1180, 79 Hz with a few missed ticks at 1250 and 76.5 Hz at 1300, all clean; 47.5 MHz ticks at 85 Hz but corrupts rows (bridge line buffer); details and `EPD_TE_US` miss rates in display-bringup.md |
| E3 | time `prepare_frame` per frame (`EPD_TRACE`), pinned with `taskset` to a Gold and a Silver core | engine budget and whether NEON is required. Done for epdtest: full-screen GC16 `prepare_frame` 7.3 to 7.8 ms on both core types, because without a CPU clock driver Gold runs at 600 MHz and Silver at 1.38 GHz; repeat for libepd's engine and once CPU clocks work |
| E4 | mainline `ti,tps65185` node: `vin-supply`, `pwr-good-gpios` 52, `wakeup-gpios` 113, `vcom-ctrl-gpios` 106, no `enable-gpios`, `vcom` 2.23 V; compare power-up time, PG, VCOM1 readback and hwmon TMST with stock; note the driver leaves UPSEQ1/DWNSEQ1 at reset defaults where stock writes 0 | PMIC via kernel regulators. Done: works with patch 0006 (probe waits after WAKEUP), power-up 53 ms, VCOM1 0xdf from EEPROM, hwmon 29 C; details in display-bringup.md |
| E5 | two overlapping rectangles with different waveforms in an epdtest engine prototype | collision rule. Needs the Stage 1 engine (epdtest has no update queue); stock's rules are in epdc-engine.md |
| E6 | idle current with the CRTC enabled but no commits vs disabled | whether to disable the CRTC after idle (re-enable costs the bridge init, about 30 ms+). Open; only matters for epdd's idle policy |

### Stage 1: usable KOReader (userspace)

- `libepd`: `.wbf` parser (port `tools/wbf_parse.py`, or `drm_epd_helper.c` under its MIT option), LUT cache, per-pixel engine (scalar first, NEON if E3 says so), update queue, AUTO policy, conversion/rotation/dither.
- `epdd`: DRM master on card0, template, triple buffering, GPIO lines, PMIC (kernel regulators through `regulator-output`, E4), temperature, idle power-down, boot INIT clear, suspend integration (logind delay inhibitor: finish updates, PMIC off, bridge sleep).
- Protocol: UNIX socket; INIT returns a memfd with a 1072x1448 8-bit gray buffer; UPDATE {rect, waveform AUTO/INIT/DU/GC16/GL16/GLR16/GLD16/A2/DU4, flags full/dither, marker}; WAIT {marker}; INFO. Same semantics as mxcfb so KOReader's mxcfb logic maps one to one (refreshFull and Flash* to GC16 full, Partial to GL16 or GLR16 partial, UI to AUTO, Fast to DU, A2 to A2).
- KOReader: a `crema` device (evdev touch with the portrait transform, power key, hall `SW_LID`, two-channel frontlight from `/sys/class/backlight`, `power_supply` battery, suspend) and `ffi/framebuffer_epdd.lua` modelled on `framebuffer_qtfb.lua`. KOReader is AGPL-3.0; it talks to the daemon over a socket, so there is no licence coupling.
- Kernel: panel-onyx-epd sets `non_desktop` on the raw connector (the DT's TPS65185 node is done, E4).

### Stage 2: desktop

- sway or labwc on the headless backend with libinput; `epdd` as a capture client with damage; compositor frame rate capped (PineNote users cap mutter to 5-15 Hz); per-`app_id` waveform overrides via compositor IPC, as hrdl does; a "fast mode" toggle (A2/DU with dithering while scrolling, GC16 afterwards, as stock's `scrollingRefreshMode`).
- GNOME (mutter headless + PipeWire screencast damage) is possible but untested.

### Stage 3: kernel engine (optional, downstream)

- Only if Stage 1-2 show a need. panel-onyx-epd grows the engine (same library), a second KMS device as in option (a), a SCHED_FIFO kthread for frames, TE per E2, regulator and thermal consumers, `request_firmware` of the `.wbf` (name from a DT `firmware-name`, since files are calibrated per panel batch).
- uAPI (downstream only): damage + AUTO policy for all clients; private ioctls SEND_UPDATE {rect, waveform, flags, marker} and WAIT_MARKER on the EPD DRM device for KOReader (the same semantics as the Stage 1 socket, so the KOReader backend only swaps transport); policy knobs as module parameters.

### Stage 4: upstream

| Piece | Where | Odds |
| --- | --- | --- |
| Board DTS for the Crema S including the TPS65185 node (driver already mainline) | arm64 qcom DTS | good |
| TPS65185: WAKEUP sleep handling and anything E4 shows missing (coordinate with Kemnade and megi's pb-7.2 patches) | regulator | good |
| TC358762: I2C register access, chip ID, 2 lanes, RGB565, DSI command-mode (DBI) input, extra supplies/GPIOs; either in `bridge/tc358762.c` or split bridge + raw EPD panel | drm bridge/panel | medium to low; needs a clean model for a non-video panel |
| Raw EPD panel as a `non_desktop` connector (panel-summit precedent) | drm panel | medium |
| Kernel waveform engine or `drm_epd_helper` | drm | low today (Vetter 2022, Zimmermann 2026); revisit only with other users (PineNote, PocketBook) |

### Reuse and licensing

| Code | Licence | Use |
| --- | --- | --- |
| `drm_epd_helper.c` (Holland) | GPL-2.0 OR MIT | `.wbf` parsing and mode table (0x19 matches); usable in kernel and daemon |
| `rockchip_ebc.c` (Holland, hrdl, m-weigand) | GPL-2.0 | area queue, refresh thread, auto refresh, hint uAPI as references |
| `rockchip_ebc_blit_neon.c` (hrdl) | GPL-2.0 | NEON per-pixel scheduler and XRGB/RGB565/R8 blits; adapt for 2-bit packing into our data byte |
| mxc-epdc (Kemnade) | GPL-2.0+ | NXP-style update queue and collision logic reference |
| `tps65185.c` (mainline) and megi's patches | GPL-2.0-only / GPL | use as is, extend |
| waved, hrdl `pinenote-shared`, FBInk | GPL-3.0 | reading only; GPL-3.0 cannot go into the kernel or be linked with GPL-2.0-only code |
| inkwave | GPL-2.0 | `.wbf` knowledge |
| evdi | GPL-2.0-only module, LGPL-2.1 library | only if option (d2) |
| epdtest, panel-onyx-epd, `tools/wbf_*.py` | ours (GPL-2.0-only) | starting point; relicense own code as GPL-2.0 OR MIT if the library should be linkable from non-GPL-2.0 programs |
| stock Onyx kernel logic | vendor GPL kernel, known only from decompilation | reimplement from the notes, do not transcribe decompiled code |
| `eink_waveform.wbf` | E Ink/Onyx data, no redistribution licence | extract from the device's system image at install time (as PineNote images do with their waveform partition); never ship it |

## Open questions

- CPU clocks: no cpufreq on mainline yet (Gold at 600 MHz); what the engine can afford depends on it.
- Whether msm DPU keeps clocks and rails up while an enabled command-mode CRTC sits idle (E6), and how that interacts with s2idle.
- REAGL (GLR16/GLD16) quality without stock's anti-aliasing pre-pass and LUT patch (`onyx_do_aa_processing_v3`, entries (30,31)).
- Whether the panel's own waveform (SPI flash, absent on this unit) differs from `/waveform/eink_waveform.wbf` on other units.
