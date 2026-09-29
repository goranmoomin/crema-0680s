# E-ink userspace ecosystem survey (what clients need from an EPD driver)

Companion to `notes/epd-driver-design.md` (kernel-side prior art, architecture options). This note answers: what do KOReader and the other e-ink native programs actually require, how do the commercial readers expose their EPD, what does a KMS driver really learn from Wayland compositors, and what did the PineNote people end up building. Researched 2026-09-29 from source checkouts (koreader, koreader-base, FBInk, remarkable2-framebuffer, waved, rM2-stuff, SDL3, wlroots, sway, mutter, gtk, qtbase, hrdl's rockchip_ebc, pinenote-dist, pinenote-service, pinenote_dbus_service, oxide, tiny-dfr, wayvnc) and the PineNote handbook and issue trackers.

## 1. KOReader

### 1.1 The SDL path does nothing for e-ink

- koreader-base is on SDL3 (`ffi/SDL3.lua`, `ffi/framebuffer_SDL3.lua`, SDL 3.4.16 built with `SDL_KMSDRM=OFF`, Wayland and X11 only).
- `framebuffer_SDL3.lua` implements only `refreshFullImp`. Every other type (`partial`, `ui`, `fast`, `a2`, `flash*`) falls through `ffi/framebuffer.lua` defaults to `refreshFullImp`; `refreshWaitForLastImp` is a no-op. The only "emulation" is `EMULATE_READER_FLASH=<ms>` (inverts the rect, sleeps, redraws).
- `_render` uploads the dirty rect into a streaming RGBA32 texture, then `SDL_RenderClear` + `SDL_RenderTexture(nil, nil)` + `SDL_RenderPresent`: the whole window is presented every time. The rect never reaches the compositor.
- SDL3's Wayland backend has no shm framebuffer path; GL swaps are plain `eglSwapBuffers` (never `WithDamage`), and `surface_frame_done` damages `0,0,INT_MAX,INT_MAX` on every frame callback. Every SDL3 Wayland frame is full-surface damage. SDL3 only prefers Wayland when the compositor has `wp_fifo_manager_v1`; wlroots/sway still lack it, so SDL3 runs through XWayland there unless `SDL_VIDEO_DRIVER=wayland`. With vsync on it waits at most 50 ms for a frame callback, then swaps anyway (free-runs at about 20 fps under a slow display).
- `hasEinkScreen` is `no` for Desktop/AppImage/Flatpak and `yes` only for the `Emulator` variant; it affects generic logic (dithering, `yieldToEPDC` sleeps), not the SDL backend.
- No Wayland, DRM/KMS or PineNote code in either repo. On the PineNote KOReader runs as a plain SDL window and hrdl hints it Y4 by `app_id`.

So "KOReader on SDL3 under a compositor" means: the driver sees a full-window damage on every repaint and zero semantics (no page-turn vs highlight vs keyboard, no full-refresh-every-N-pages). It works through per-pixel diffing but cannot be made clean from the driver side.

### 1.2 Refresh model (`frontend/ui/uimanager.lua`)

- Types by priority: `a2 < fast < ui < partial < [ui] < [partial] < flashui < flashpartial < full`. `_refresh(mode, region, dither)` merges intersecting regions on the stack (edge-sharing counts), keeping the highest mode; dither always wins.
- `currently_scrolling` forces `fast`. `partial` (page turns) is counted; every `FULL_REFRESH_COUNT` (default 6, settings `full_refresh_count` / `night_full_refresh_count`) it is promoted to `full` (whole screen) or `flashui` (region). `ui` (menus, dialogs) never counts.
- Usage: page turns `partial`; pans `fast`; menu highlight `fast`, then `ui`; menu close `flashui`; dialogs `ui` over their `dimen`; virtual keyboard key highlight `a2`, keyboard show `flashui`; rotation `full`.
- `waitForVSync()` -> `refreshWaitForLast()` is used to fence highlight batches (`button.lua`, `pagebrowserwidget.lua`). `yieldToEPDC` sleeps 1 ms on e-ink devices after ioctls.
- Night mode: `setHWNightmode` if `canHWInvert` (linuxfb: `vinfo.grayscale = 2` at 8 bpp), else software invert. Dithering: HW if `canHWDither`, else software only at 8 bpp.
- Rotation: software (`bb:rotateAbsolute`), the physical fb stays native; `bb:getPhysicalRect` maps update rects. HW rotation only with `forced_rotation` (PocketBook) or the sunxi per-update angle.

### 1.3 The mxcfb backend contract (`ffi/framebuffer_mxcfb.lua`)

`mxc_update(fd, ioc_cmd, ioc_data, is_flashing, waveform, x, y, w, h, dither)`:
1. bound and align the rect (`alignment_constraint`, 8 for dithering, 16 on Kobo MTK), map to physical, drop `w <= 1 or h <= 1`.
2. optional `mech_poweron` (Kobo `power_state` sysfs).
3. Kindle: wait for submission of the previous marker before flashing or `ui` updates.
4. all: wait for completion of the previous marker before REAGL, GC16, or a full-screen flashing `ui`.
5. fill `update_mode = FULL if is_flashing else PARTIAL`, waveform, rect, `update_marker`, flags (dither, `FORCE_MONOCHROME` for DU without dither, `ENABLE_INVERSION` for night mode), REAGL forced to FULL where the platform wants it.
6. ioctl; after a FULL update wait for its completion immediately ("mimic stock readers").

Per-type waveform table (the intent, platform names vary): `fast` DU; `a2` A2; `ui` AUTO (GC16_FAST on old Kindle, GL16 on rM); `partial` GL16 or REAGL (GLR16); `full`/`flashui`/`flashpartial` GC16; night GLKW16 / flashnight GCK16 where available. reMarkable and PocketBook add a user `wf_level` 0..3 that trades quality for speed (level 2: fast DU, partial GL16).

Framebuffer: `framebuffer_linux.lua` does `FBIOGET_{F,V}SCREENINFO`, mmaps `/dev/fb0`, and wraps it as BB4/BB8/BBRGB16/BBRGB24/BBRGB32 from `bits_per_pixel`. All fbdev ports run `fbdepth -d 8 -R UR` at launch: 8-bit gray, upright, is the preferred format.

### 1.4 Other backends and what they imply

| Backend | Transport | Buffer | Update message | Wait |
| --- | --- | --- | --- | --- |
| mxcfb (Kindle, Kobo, PB, rM1, rM2 via shim, Cervantes) | `/dev/fb0` ioctls | mmap fbdev | rect, waveform, partial/full, marker, flags, dither | marker wait, submission wait |
| sunxi (Kobo B300) | `/dev/disp` ioctls | private ION Y8 buffer per client, `disp_layer_config2` | rect, mode bits (waveform, PARTIAL, NO_MERGE, dither, negative), G2D rotation angle; kernel assigns the frame id | `DISP_EINK_WAIT_FRAME_SYNC_COMPLETE` |
| Kobo MTK hwtcon | `/dev/fb0` ioctls | mmap fbdev (32 bpp) | `hwtcon_update_data` (no temp, no alt buffer), dither mode enum, CFA | marker wait, submission wait |
| qtfb (rM Paper Pro, asivery) | `SOCK_SEQPACKET` `/tmp/qtfb.sock` | `shm_open("/qtfb_<key>")`, RGB565 | `UPDATE {type, x, y, w, h}` after `SET_REFRESH_MODE {UFAST, FAST, ANIMATE, CONTENT, UI}`, `REQUEST_FULL_REFRESH`; input arrives on the same socket | none (fire and forget) |
| blight (rM, Eeems oxide) | sd-bus + socket, `libblight_protocol` | memfd surfaces, RGB16/RGBA8888, z-ordered | `repaint {x, y, w, h, waveform UltraFast..Full, contenttype, mode Partial/Full/Pen/Animation/UI, marker}` | `Wait` message exists, KOReader does not use it |
| Android (Onyx, Rockchip) | Java `View.refreshScreen` | `ANativeWindow` | rect + mode word | delays |

KOReader's qtfb backend is 205 lines of Lua plus 231 for input; blight 161 plus 159. A new socket backend is that size.

### 1.5 Device port checklist (`frontend/device/generic/device.lua` defaults, reMarkable as the smallest template)

- `device.lua`: `Generic:extend{ model, isTouchDevice, hasKeys, hasFrontlight, hasNaturalLight, canSuspend, display_dpi, canHWInvert, canHWDither, needsScreenRefreshAfterResume }`; `init()` creates `self.screen` (framebuffer module), `self.powerd` (`getCapacityHW`, `isChargingHW`, `setIntensityHW`, warmth), `self.input` (event map for KEY_POWER, SW_LID), opens evdev nodes (KOReader grabs them with `EVIOCGRAB` unless `KO_DONT_GRAB_INPUT`), registers `registerEventAdjustHook` for the panel-to-screen transform (switch/mirror/scale), then `Generic.init`.
- `suspend()` writes `mem` to `/sys/power/state` (Kobo) or runs `systemctl suspend` (rM); before that the screensaver is painted and, on mxcfb, the FULL update blocks until done, then a 15 s `suspend_wait_timeout` guard.
- Frontlight through `sysfs_light.lua`: `frontlight_white` + `frontlight_red`/`frontlight_green` (separate `/sys/class/backlight/*` dirs, `bl_power` + `brightness`) or `frontlight_mixer`. Our LM3630A banks `frontlight-a` (warm) and `frontlight-b` (cool) fit the two-directory form.
- Battery: `/sys/class/power_supply/<x>/{capacity,status}`.
- Platform hook in `frontend/device.lua:probeDevice()` and a `platform/<name>/koreader.sh`.
- rM2 today: `framebuffer_mxcfb.lua` against a fake `/dev/fb0` from rm2fb (`RM2FB_SHIM` env or a qtfb shim in `LD_PRELOAD`); the device file refuses to start without one.

### 1.6 Android: plain window plus a vendor side channel

- `ffi/framebuffer_android.lua` draws into an RGB32 shadow buffer and on every `refresh*Imp` locks the whole `ANativeWindow` (dirty bounds nil), blits everything, `unlockAndPost`. The frame goes through SurfaceFlinger like any app. The e-ink part is a second call, `android.einkUpdate(mode, delay, l, t, r, b)`, which the launcher (`android-luajit-launcher`, `device/epd/*`) turns into a reflection call on a hidden framework method: NTX/Freescale `View.postInvalidateDelayed(delay, x, y, w, h, mode)` (Tolino, Nook, Crema 0660L), Qualcomm Onyx `View.setWaveformAndScheme(5, 1, 0)` then `View.refreshScreen(x, y, w, h, mode)`, Rockchip `View.requestEpdMode` / `setByEinkUpdateMode` / `EinkManager.sendOneFullFrame`, Allwinner `ViewRootImpl.setRefreshMode`. Modes are five integers (full, partial, fullUI, partialUI, fast) plus three delays; no A2, no markers, no wait (`refreshWaitForLastImp` is a no-op).
- Controllers are `all` (every refresh type sends a mode: Tolino/NTX class only) or `full-only` (Onyx, all Rockchip): the system's own policy handles every partial update and KOReader only injects the every-N-pages flash. Onyx: mode 98 = FULL 32 | WAIT 64 | GC16 2 over the whole screen, sent from a thread after a 250 ms sleep, preceded each time by `setWaveformAndScheme(5, 1, 0)` to stop the system from refreshing too (without it: two refreshes; without the delay: the old page flashes, PR #250). pazos (koreader#9431): "The only android devices where we have exclusive control over epd updates are Tolinos ... some android devices are a mess ... That includes onyx".
- Device selection is a `Build.*` table in `DeviceInfo.kt`; the Crema S (`manufacturer IWG`, `brand CREMA`, `model CREMA-0680S`) matches nothing, so stock KOReader runs it as a plain colour screen with no e-ink calls at all (`FakeEPDController`). The hidden Onyx methods are present in its `framework.jar`.
- Why it is tolerable on Onyx: the compositor itself is EPD-aware. Every Android `View.invalidate` carries an update-mode rect list with the buffer to SurfaceFlinger, which merges them and passes them to the kernel with the commit (`notes/stock-userspace.md` 3.3). A Linux compositor has no such channel, so "plain window plus compositor policy" on Linux is strictly weaker than KOReader on Onyx Android.

## 2. Vendor userspace APIs

### 2.1 The mxcfb shape (NXP i.MX EPDC; Kindle, Kobo, PocketBook, reMarkable 1, Cervantes, Tolino)

```c
struct mxcfb_rect { u32 top, left, width, height; };
struct mxcfb_update_data {              /* Kobo Mk7+, reMarkable, Kindle Zelda/Rex minus the hist tail */
    struct mxcfb_rect update_region;
    u32 waveform_mode;                  /* INIT/DU/GC16/GL16/GLR16/GLD16/A2/DU4/GCK16/GLKW16, AUTO = 257 */
    u32 update_mode;                    /* 0 PARTIAL, 1 FULL */
    u32 update_marker;
    int temp;                           /* TEMP_USE_AMBIENT 0x1000, or degrees C */
    unsigned int flags;                 /* EPDC_FLAG_* */
    int dither_mode;                    /* PASSTHROUGH, FLOYD_STEINBERG, ATKINSON, ORDERED, QUANT_ONLY (only ORDERED works) */
    int quant_bit;                      /* 1 for Y1, 3 for Y4, 7 for Y8 */
    struct mxcfb_alt_buffer_data alt_buffer_data;
};
struct mxcfb_update_marker_data { u32 update_marker; u32 collision_test; };
```

Flags: `ENABLE_INVERSION 0x01`, `FORCE_MONOCHROME 0x02`, `USE_CMAP 0x04`, `USE_ALT_BUFFER 0x100`, `TEST_COLLISION 0x200`, `GROUP_UPDATE 0x400`, `USE_AAD`/`USE_REAGLD 0x1000`, `USE_DITHERING_Y1 0x2000`, `USE_DITHERING_Y4 0x4000` (Kobo/PB/rM; Kindle pre-Zelda 0x8000), `USE_REGAL 0x8000` (Kobo Mk7/rM/Zelda), `USE_DITHERING_NTX_D8 0x100000`.

ioctls (`'F'`): `SET_WAVEFORM_MODES 0x2B` (logical mode to LUT index table), `SET_TEMPERATURE 0x2C`, `SET_AUTO_UPDATE_MODE 0x2D` (REGION = explicit updates, AUTOMATIC = deferred-io on fb writes), `SEND_UPDATE 0x2E`, `WAIT_FOR_UPDATE_COMPLETE 0x2F` (u32 on old kernels, `marker_data` on PW2+/Mk7+/rM/PB; returns 0 if done, else remaining jiffies of a 5 s timeout), `SET/GET_PWRDOWN_DELAY 0x30/0x31` (-1 never), `SET_UPDATE_SCHEME 0x32` (SNAPSHOT, QUEUE, QUEUE_AND_MERGE default), `SET_PAUSE/RESUME 0x33/0x35`, `GET_WORK_BUFFER`, `ENABLE/DISABLE_EPDC_ACCESS`, `WAIT_FOR_UPDATE_SUBMISSION 0x37` (Kindle, Kobo MTK), `GET_TEMPERATURE 0x38` (Kindle), `SET_TEMP_AUTO_UPDATE_PERIOD` (Mk7/rM), `SET_MERGE_ON_WAVEFORM_MISMATCH` (Kobo pre-Mk7), `WAIT_FOR_ANY_UPDATE_COMPLETE` (Kindle MTK only).

Not portable across the "same" API: three Kindle struct sizes (`hist_bw/gray_waveform_mode` position), Kobo `v1_ntx` has an extra `void *virt_addr` in the alt buffer, waveform numbers differ (A2 is 4 on Kobo/PB/rM and 6 on Zelda/MTK; GL16 is 5 on Kobo and 3 on Zelda/rM/MTK). Shims key on `_IOC_SIZE`. REAGL must be FULL on Kindle/EPDC v1/MTK and PARTIAL on Kobo Mk7/sunxi. AUTO + FULL may not flash on Kobo (force GC16). Regions of 1 px softlock EPDC kernels. `FORCE_MONOCHROME` runs before dithering. `AUTO` = histogram of the region: all black/white gives DU, else GC16 (Kindle: `hist_bw_waveform_mode` / `hist_gray_waveform_mode` choose the two candidates).

How standard it is: mxcfb is the ioctl surface of NXP's i.MX EPDC fbdev driver (`drivers/video/mxc/mxc_epdc_fb.c`, `include/linux/mxcfb.h` in the Freescale BSP), never in mainline. It became the de-facto API because nearly every reader from 2011 to 2021 was i.MX-based and each vendor shipped a patched copy: Kindle Touch to Oasis, Kobo Mk3 to Mk10 and Tolino, PocketBook (inkview wraps it), reMarkable 1, Cervantes. Later non-i.MX platforms kept its shape rather than its ABI: Kindle MTK keeps the names and struct with a `swipe_data` insert, Kobo MTK hwtcon is the same struct minus `temp` and alt buffer with the same ioctl numbers, Onyx's Qualcomm kernel copies the 40-byte layout into `onyxfb_update_data` and `/dev/ebc` 0x700c, PocketBook's Allwinner B288 has an mxcfb-compatible shim, rm2fb emulates it on the rM2. Only Kobo sunxi (disp2) and Rockchip EBC broke away. So the vocabulary (rect, waveform, partial/full, marker, wait, dither, invert, temperature) is universal, but there is no single binary standard: FBInk carries about ten `refresh_*` dialects and KOReader six. A new platform picks one dialect for compatibility (the 72-byte rM1/Kobo Mk7 `mxcfb_update_data`, `MXCFB_SEND_UPDATE 0x4048462e`, `WAIT_FOR_UPDATE_COMPLETE 0xc008462f`) and both KOReader (device port chooses the backend) and FBInk (platform detection by files such as `/sys/devices/soc0/machine`; a new target or an rM1 impersonation is needed) follow.

Framebuffer: Kindle 8 bpp with `vinfo.grayscale` 1 (gray) / 2 (inverted, HW night mode); Kobo boots 16 bpp landscape, Nickel runs 32 bpp, third parties switch to 8 bpp with `FBIOPUT_VSCREENINFO`; rM1 16 bpp RGB565; Kobo MTK 32 bpp only. Rotation through `vinfo.rotate`, applied by the PxP during processing.

### 2.2 Kobo sunxi and MTK

- sunxi (`DISP_EINK_UPDATE2` on `/dev/disp`): no shared fb; each client allocates an ION carveout Y8 buffer, passes a `disp_layer_config2` with `y8_fd`, an inclusive rect, a mode word (`EINK_DU_MODE 0x02, GC16 0x04, A2 0x10, GL16 0x20, GLR16 0x40, GLD16 0x80, GCK16 0x90, GLK16 0x94 | PARTIAL 0x400 | AUTO 0x8000 | NEGATIVE 0x10000 | MONOCHROME 0x400000 | DITHERING_Y1/Y4 | NO_MERGE 0x80000000`), a G2D rotation angle per update; the kernel returns the frame id; `DISP_EINK_WAIT_FRAME_SYNC_COMPLETE` waits. All post-processing is CPU in kernel threads. A client cannot refresh content it did not draw.
- MTK hwtcon (`HWTCON_SEND_UPDATE`): `{rect, waveform_mode, update_mode, marker, flags, dither_mode}`, waveforms `DU 1, GC16 2, GL16 3, GLR16 4, A2 6, GCK16 8, GLKW16 9, GCC16 10, GLRC16 11, AUTO 257`, dither modes encode source/target/algorithm (`Y8_Y4_S 0x102`), CFA modes for Kaleido; night mode global via `/proc/hwtcon/cmd`; 16 px alignment.

### 2.3 reMarkable 2: the software-TCON precedent

- No kernel EPD API at all. The `mxs-lcdif` fbdev is a 260x1408x4-byte ring of 17 frames of 2-bit drive phases (frame 16 is a permanent null frame the driver flips back to, "prevent frying pan"), panned at 85 Hz. All waveform logic, collisions, temperature and power are in userspace: xochitl's SWTCON (statically linked in `libqsgepaper.so`, generator + vsync threads), waved (clean-room, 2022), rM2-stuff's reverse-engineered `libswtcon`.
- rm2fb: server = `LD_PRELOAD` into xochitl, replaces the 1404x1872 RGB565 `QImage` with `shm_open("/swtfb.01")` and loops on a SysV message queue. Client = `LD_PRELOAD` shim for any rM1 program: `open("/dev/fb0")` returns the shm fd (so `mmap` yields the shared buffer), `ioctl` handles `MXCFB_SEND_UPDATE` (forwarded), `WAIT_FOR_UPDATE_COMPLETE` (named semaphore, 200 ms timeout, waits for all pending), `FBIOGET_{V,F}SCREENINFO` (fake 1404x1872 16 bpp), everything else returns 0. Honoured fields: rect, waveform (DU, GC16, else GL16), update_mode; marker, temp, flags, dither, alt buffer ignored. This is enough for KOReader, Plato, FBInk, netsurf, yaft and the rest of the rM homebrew scene.
- waved's engine: `.wbf` to per-mode `PhaseMatrix[32][32]` of {Noop, Black, White}; generator thread merges consecutive same-mode updates, aligns X to 8, generates one frame per phase with per-pixel `matrix[prev][next]` against a current-intensity shadow buffer, skips 8-pixel groups identical to the previous frame; vsync thread double-buffers with `FBIOPAN_DISPLAY`; `FBIOBLANK` after 3 s idle; temperature from hwmon every 30 s. Same shape as the engine in `notes/epd-driver-design.md` section 4.1.
- Paper Pro: the stock stack owns the panel; third parties get only the qtfb and blight compositor protocols.

### 2.4 FBInk

The de-facto library for e-ink native tools: `fbink_refresh(fd, top, left, w, h, cfg)`, `fbink_wait_for_complete(fd, marker)`, `fbink_wait_for_submission`, `fbink_cls`; `FBInkConfig{ wfm_mode (WFM_AUTO/DU/GC16/GL16/REAGL/A2/GCK16/GLKW16/...), dithering_mode (HWD_*), is_flashing, is_nightmode, no_refresh, no_merge }`. One `refresh_<platform>` per kernel dialect. Anything that presents `/dev/fb0` plus one of the known mxcfb dialects gets FBInk (and its `fbdepth`, `fbink_input_scan`) for free.

### 2.5 What actually speaks mxcfb (portability catalogue)

About 115 open-source e-ink native programs were classified against a daemon that emulates the 72-byte rM1/Kobo Mk7 dialect through an `LD_PRELOAD` shim (full table with sources in the research transcript; counts are per program, xochitl/Nickel mods and the shims themselves excluded).

| Verdict | Count | Programs |
| --- | --- | --- |
| recompile as is | about 20 | FBInk `REMARKABLE=1` build and its tools (fbink, fbdepth, doom), rmkit and its apps (harmony, minesweeper, wordlet, rpncalc, dumbskull, bufshot, simple, remux, genie, nao), remarkable_puzzles, rempack, regenda and rmFM (via `simple`), fbink-xdamage (X11 apps under Xfbdev), FBInk shell/Python scripts |
| small patch (machine string, 1404x1872 RGB565, input names, V1 struct) | about 55 | KOReader, Plato (upstream and rM fork), 9 libremarkable apps (chessmarkable, doomarkable, retris, sudoku, fuseki, whiteboard-hypercard, folly, sill, appmarkable; one libremarkable patch covers all), rM2-stuff yaft/tilem/rocket, vnsee (VNC), NetSurf-rM, XCSoar/LK8000/TopHat, JavaFX Monocle EPD, kindlevncviewer, fbpad-eink, inkvt, koboterm, kobowriter, koboy (libretro), lv_port_kobo, slint-kindle-backend, libsdl2-kindlehf (SDL2 over FBInk), librereader/qpa-einkfb (Qt5 linuxfb + SEND_UPDATE), about 16 small FBInk apps (dashboards, sudoku, chess, anki, Bluesky, weather, DOOM, Game Boy, Meshtastic, RDP) |
| needs a port | about 20 | the 8 rM Qt apps on the closed `libqsgepaper` (fingerterm, keywriter, calculator, wikipedia, zshelf, recrossable, draft, splash), Oxide, ReTerm (.NET), Cobalt's HAL (its 35 apps sit on an SDK), qt5-kobo-platform-plugin (+ UltimateMangaReader), InkBox/Quill, Qt4 QWS suites |
| not portable | rest | Nickel plugins (NickelMenu, NickelDBus, NanoClock, kfmon), xochitl hacks, KUAL/eips scripts, everything PocketBook (closed inkview), kterm (an X11 GTK app, not an mxcfb client) |

Roughly 75 of 115 are "as is or small patch", and about 20 of the small-patch set become "as is" if the shim also spoofs `/sys/devices/soc0/machine`, offers a 1404x1872 RGB565 compatibility geometry, a 32-bit `fb_fix_screeninfo` layout (libremarkable and Cobalt declare `smem_start` as u32) and rM-shaped evdev devices. asivery's rm-appload shim already does exactly this to run rM1/rM2 programs recompiled for aarch64 on the Paper Pro (mode switching, identity spoofing, input translation, a `shim-32bit-structs.so` variant), and KOReader has an official `remarkable-aarch64` target.

Dialect consistency: only FBInk and KOReader detect the dialect at runtime; everything born on the rM hardcodes the 72-byte struct and keys off the machine string, everything born on Kobo keys off Kobo identity (env `PRODUCT`/`MODEL_NUMBER`, NTX HWConfig, `/mnt/onboard/.kobo/version`). The ioctl number alone cannot identify the dialect: rM1, Kobo Mk7 and Kindle Carta all use `0x4048462e` with 72 bytes, but Kindle's field order differs (`hist_*` where rM has `temp`/`flags`) and rM vs Kobo waveform numbers agree only for 0, 1, 2, 4, 257 (3 is GL16 on rM, GC4 on Kobo). rmkit writes the xochitl magic `0x270ce20` into `dither_mode`, so the bytes cannot be sniffed either. Kobo V1 structs contain a pointer and grow from 68 to 80 bytes on aarch64, colliding with Kindle Rex's number.

What clients use beyond SEND_UPDATE and WAIT: `FBIOGET_{V,F}SCREENINFO` (everyone; stride taken from `line_length`, `xres_virtual` (rmkit) or `xres` (rm2fb), so keep them consistent), `FBIOPUT_VSCREENINFO` for bpp 8/16/32, grayscale (night mode) and rotate (rmkit, libremarkable, fbdepth, Plato, XCSoar, JavaFX); `SET_AUTO_UPDATE_MODE` (rmkit sets AUTOMATIC on rM1), `SET_UPDATE_SCHEME` (XCSoar), `SET_WAVEFORM_MODES`/`SET_TEMPERATURE`/`SET_PWRDOWN_DELAY` (JavaFX only), `ENABLE/DISABLE_EPDC_ACCESS` (libremarkable): all safe to accept and ignore. Flags actually sent: `ENABLE_INVERSION`, `FORCE_MONOCHROME`, legacy `USE_DITHERING_Y1/Y4`, `dither_mode` ORDERED + `quant_bit` 1/3/7. Alt buffer: one FBInk test utility. `GET_TEMPERATURE`: no caller. Generic fbdev writers with no refresh ioctl (fbpad, yaft, fbi, links, Qt linuxfb, SDL 1.2, LVGL fbdev) need an AUTOMATIC mode (periodic diff of the shared surface, or userfaultfd write-protect); nothing in the rM/Kobo lists needs it. Identity files block more programs than ioctls do: libremarkable panics on an unknown machine string and without a gpio-keys device with KEY_POWER, vnsee and libnsfb-rM refuse to start.

Shim requirements that follow: match on (`'F'`, nr) and dispatch on `_IOC_SIZE` (72 default, 36 HWTCON, optionally 64/68/80; WAIT as `_IOWR` 8, `_IOW` 4, and nr 0x2F with any size since ReMarkable.NET sends 0x4048462F); a per-process personality chosen by env var (`remarkable1` default with spoofed machine and 1404x1872 RGB565 scaled to the panel, `kobo-mk7` with NTX waveform table and rotate semantics, `kindle` field order, `native` 1072x1448 Y8); one shared surface for all processes by default (bufshot, reStream, overlays read it); markers with per-marker completion; input and sysfs redirection in the same preload; optionally the rm2fb SysV msgq protocol (key 0x2257c, `/dev/shm/swtfb.01`) that libremarkable and vnsee use natively on the rM2. Upstream a device class to KOReader and a device entry to Plato instead of spoofing for those two; ship FBInk built as REMARKABLE for aarch64 as the system libfbink.

PineNote side: no mxcfb clients at all; the rockchip_ebc ioctls are called only by system services (pinenote-service, pinenote_dbus_service), and its apps are ordinary Wayland programs. People port the API rather than the ioctl (hwn10pro-eink reimplements a libremarkable-style API on an RK3576).

### 2.6 Common denominator

Every API above shares: a rect in native orientation; a waveform from {INIT, DU, A2, GC16, GL16, GLR16/GLD16, GCK16/GLKW16, DU4, AUTO}; a partial/full (flash) bit orthogonal to the waveform; a marker per update with a blocking wait (and sometimes a submission wait); dithering and monochrome forcing; inversion; temperature override; a merge policy (QUEUE_AND_MERGE); a power-down delay; a plain mmappable pixel buffer (Y8 preferred).

## 3. What a KMS driver learns from Wayland

### 3.1 Client damage

| Client | Damage sent |
| --- | --- |
| SDL3 Wayland | full surface every frame (see 1.1); KMSDRM backend sends no `FB_DAMAGE_CLIPS` at all |
| SDL3 via XWayland | per-rect (`XShmPutImage` rects forwarded by Xwayland, bounding box above 256 rects) |
| GTK4 | per rect, but the painted region is unioned with 2-3 frames of buffer-age history, so it over-reports; rendering freezes while a frame callback is outstanding |
| Qt6 raster | per rect; Qt Quick / GL: full surface |
| Firefox | per rect (software WebRender) or one bounding rect (GPU) |
| Chromium | one bounding rect |

### 3.2 Compositor to `FB_DAMAGE_CLIPS`

wlroots (sway, labwc; 0.19/0.20/master) sets scene damage since the last commit as the plane's damage clips; Hyprland, mutter 51 and weston do too; KWin always sets `FB_DAMAGE_CLIPS = 0` (commit d04cc48dd1, 2026-06). Whole-output damage on mode/scale/transform changes; cursor movement and focus changes damage their rects; GNOME animations damage large areas unless disabled. Damage is a superset of changed pixels, never the exact set: both PineNote drivers use it only as the bound for a per-pixel diff.

### 3.3 Pacing

- wlroots is page-flip driven: the next frame is scheduled when the flip completes. A driver that holds the flip until the panel settles throttles the compositor and frame-callback clients (GTK4) to the update rate (450 ms for GC16); completing immediately (`drm_atomic_helper_fake_vblank`, what both rockchip_ebc lineages do, zero `vblank` references) lets the compositor re-render on every damage, so the driver must triple-buffer and merge clips (hrdl `src_clip_extended`).
- mutter derives its frame clock from the mode's refresh; m-weigand's panel-simple entry advertises nine fake modes (0.5 to 80 Hz) and the GNOME extension switches between 80 Hz (pen) and 5 Hz (reading). There is no DRM way to say "no fixed rate".
- Cursor: mutter shows none on touch/tablet-only devices; sway hides it on touch but re-shows it on pen proximity (`seat * hide_cursor <ms>`).

### 3.4 fbdev

`drm_fb_helper` collects one bounding damage clip and flushes through `drm_atomic_helper_dirtyfb` with `FB_DAMAGE_CLIPS`; fbcon flushes immediately, mmap writes coalesce at `HZ/20`. A kernel EPD device gets a working console for free, but every keystroke is a damage rect with no classification.

## 4. PineNote field experience (hint-less KMS in practice)

- Shipped stacks: PNDeb Debian + GNOME on m-weigand's kernel (area queue, `auto_refresh` / `refresh_threshold` global refresh after N screen areas of partial damage, `bw_mode`, `default_waveform`, `split_area_limit`, `dclk_select`), plus the `org.pinenote.ebc` D-Bus service (`TriggerGlobalRefresh`, `SetDefaultWaveform`, `SetBwMode`, `EnterWritingMode` = A2 + small split areas) and a GNOME extension; hrdl's Arch + sway and postmarketOS ("Nura") on hrdl's kernel 6.19 (per-pixel scheduler, direct mode at 85 Hz, no auto refresh).
- Documented problems: drawing too slow without a special mode ("we need the smallest possible damage regions"; GTK4 Xournal++ damages the whole canvas), slower after buffer rework, artifacts after suspend, no global refresh during video. CVERInc (2026-09): stock GC16 partial "applied to every keystroke"; they disabled `auto_refresh` (its flash "cannot be changed"), toggle GC16 vs dithered A2 by hand, and clear 8 s after the last input with a complementary dither pair (two 700 ms frames) instead of a flash; nothing clears during continuous scrolling.
- hrdl's answer is the per-pixel REDRAW hint: draw binarised with DU now, redraw with Y4/GL16 after `redraw_delay` frames (200 = 2.35 s); hints set per rect through `DRM_IOCTL_ROCKCHIP_EBC_RECT_HINTS` (`{set_default_hint, default_hint, num_rects, rect_hints[]}`; hint byte bits 5:4 depth Y1/Y2/Y4 = DU/DU4/GL16, bit 6 DITHER else threshold, bit 7 REDRAW). A daemon (`sway_dbus_integration.py`, now the Rust `pinenote-service` with `org.pinenote.Ebc1` and `org.pinenote.HintMgr1`: WindowAdd/Update with area, hint string, visible, fullscreen, z-index) listens to sway IPC, maps each visible window into panel coordinates and resubmits the list on any tree change; apps push sub-window rects over D-Bus; sway marks `_ebchint:<id>:<HINT>` per `app_id` (mpv Y1|DITHER, KOReader Y4, kitty Y2|REDRAW, browsers Y4|REDRAW, default Y4|REDRAW).
- Modos (Glider/Caster FPGA monitors) is the same shape: plain DP/HDMI video with per-pixel diffing in hardware, plus a USB HID side channel (`Display.set_mode(Mode, Rect)`, regional last-wins, `redraw(Rect)`, auto-clear policy), surfaced on the desktop as a global toggle widget.
- No Wayland protocol exists or is proposed for e-ink at any status (exhaustive search 2026-09-29: all wayland-protocols, wayland, weston and wlroots MRs and issues with comments, wayland-devel 2010 to date, 274 protocol XML files from every known collection, GitHub, GNOME and KDE GitLab, Qt JIRA, dri-devel via patchwork). Nearby only: wayland-protocols !99 (Daniel Stone calling 1 Hz e-ink a corner case, 2023), !199 refresh-cycle draft ("erratic" refresh kind meant for nested/headless, not e-ink), !45 present-timing (partial updates mentioned), a 2013 wayland-devel "Compositor for eink device" thread, `wl_shm` 1/2/4-bit r/d/c formats (wayland 1.23), grayscale only as accessibility filters (weston, COSMIC). Demand without proposals: sway #9186 (closed, out of scope), GTK #5897, phosh #949 (Sebastian Wick: e-ink "requires specialized compositors"), rnote #658. Other shipping side channels: einkway (headless sway + wlr-screencopy to an IT8951), epd-wm (old wlroots kiosk, unmaintained), Quill's niri fork (window-geometry IPC; its smithay rotation damage fix merged as Smithay #2048). Closest shapes for a future protocol: `wp_content_type_v1` / `wp_tearing_control_v1` (hint on the surface, applied at commit), `wp_presentation_feedback` (completion), `wp_fifo_v1` / `wp_commit_timing_v1` and !518 `wp_content_frame_rate_v1` (pacing); vocabulary from mxcfb, hrdl's hint byte, SSD16xx `refresh_mode`, blight's repaint (rect, waveform, content type, update mode, marker).

- Reported experience (forum, Reddit, blogs, issues 2024-2026; no hands-on press review exists): reading in KOReader and Foliate is liked ("flipping through pages in KOReader is really fast and has minimal artifacts"), but KOReader's own full refresh "does nothing on the PineNote" (koreader#14017), so flashes come from the driver's area counter (Debian default `refresh_threshold=60`) or the refresh button; manga needs a manual full refresh per page; browsers smooth-scroll instead of paging. GC16 measured at 450-700 ms per full swing against a Paperwhite's 0.17 s. Pen: only Xournal++ is called usable (68-108 ms filmed with its stabiliser; Rnote emits 200-400 damage regions per stroke and lags); the 5 Hz quality mode draws broken strokes. Desktop: animations and cursor blink off by default, window drags freeze input, grayscale terminals "too slow", reflowed text ghosts badly, video blocks manual refresh, resume leaves line artifacts until reboot. Coping: refresh button, P/Q (80 Hz/5 Hz) toggle, per-app launcher profiles, sway `app_id` hints, and turning `auto_refresh` off ("no flashing, smooth scrolling, clear as day"; the driver's flash timing "cannot be changed"). Verdicts range from "best Linux mobile device you can buy" to "still very much a WIP"; the most cited display problems are juggling modes, ghosting versus badly timed driver flashes, pen latency outside Xournal++, and apps being unable to ask for a flash.
- No compositor carries e-ink logic anywhere: mutter has the DPI connector patch only (the 5/15/20 Hz caps were unshipped 2023 experiments, replaced by driver-advertised fake modes), gnome-shell suppresses the display-change dialog, hrdl ships stock sway, PorQ-Pine's niri fork hides the cursor per app and exposes window geometry for the hint daemon, m-weigand's attempt at RGA dithering inside wlroots was abandoned. Nobody suppresses damage during scrolls, batches frames or converts to grayscale in a compositor.

Verdict from the field: hint-less damage-driven KMS is correct but not clean. Every shipped stack added a side channel because the driver cannot tell pen from page turn from video, cannot know when a wash is acceptable, and cannot know per-window quantisation.

## 5. Upstream DRM 2025-2026

- SSD16xx (TI): v2 2026-09-27 keeps plane properties `refresh_mode`, `color_mode`, session flags; Zimmermann (v1): "your driver does way too much and leaves too much to DRM clients. All these properties should go away"; v2 review asks for damage-only updates ("your driver is not allowed to setup its own rectangles"). Not merged.
- pixpaper merged in 6.18 (full-frame updates, fake 50 Hz mode, no waveform helper). No EPD or waveform helper re-proposed since Holland's 2022 RFC. Kemnade mainlines peripherals only (TPS65185 regulator in 7.0).
- `DRM_FORMAT_R1/R2/R4/R8` and `D1..D8` exist; R8 used by gud, vkms, komeda, hrdl's rockchip_ebc; no e-paper connector type (PineNote uses DPI, hence the mutter patch). `display_info.non_desktop` is honoured by wlroots (sway never renders such outputs) and mutter: the appletbdrm / tiny-dfr precedent.
- DisplayLink evdi still breaks on every kernel bump (7.0, 7.2 issues, 2026-09) and `drm/vino` (Rust, in-tree DL3/6/7) is replacing it. GUD (`drm/gud`) is the mainline "compositor to rect stream over USB" analogue (R1/R8 capable).
- Headless compositor capture: wlroots' `ext-image-copy-capture-v1` delivers one `damage` event per rect before `ready` on any output, headless included (timer-paced at the output's refresh); wayvnc consumes exactly this.

## 6. Consequences

1. KOReader needs a native rect/waveform/marker channel on every architecture. A KMS device does not give it one (SDL3 = full damage, no semantics), so "KMS so KOReader works via SDL" is not a real option; the custom backend is small (200 lines, qtfb model) or zero (rm2fb model: fake `/dev/fb0` + mxcfb ioctls in an `LD_PRELOAD` shim, then only a device port is needed). Android shows the degraded alternative: whole-window posts plus a full-flash side channel that has to sleep 250 ms so the hint lands after the frame; a hint must travel with the buffer it describes.
2. Presenting one known mxcfb dialect (rM1/Kobo Mk7 `mxcfb_update_data` with `dither_mode`/`quant_bit`, `marker_data` wait) over a shared Y8 or RGB565 buffer buys the whole e-ink native ecosystem: KOReader, Plato, FBInk and its tools, the rM homebrew scene. The rM2 proved that a shim over a userspace SWTCON is enough for all of them.
3. Compositor damage is only a superset; the engine must diff pixels within it and budget for full-screen diffs. The information a KMS driver gets (damage rects + pixels) is exactly what a headless-capture daemon gets (`ext-image-copy-capture` damage + pixels), so the desktop path loses nothing by going through userspace.
4. Clean output needs hints, hints need a side channel, and no protocol exists: reuse hrdl's vocabulary (Y1/Y2/Y4, DITHER, REDRAW, per-rect, per-window by `app_id`, z-order) and pinenote-service's window model so PineNote tooling carries over.
5. Best hint-free floor (for unknown clients): per-pixel diff, per-rect histogram (all mono to DU else GL16), DU-now-then-GL16-redraw after settle, idle-triggered GC16 instead of threshold washes, rate limiting of full-damage clients.
6. Policy belongs in userspace as far as upstream is concerned (Zimmermann 2026, Vetter 2022); kernel-side vendor ioctls stay downstream forever.
