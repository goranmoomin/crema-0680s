# Crema S e-ink display stack (Onyx sepdc on SDM636)

Sources: Ghidra decompilation in `work/decomp/` and `work/decomp2/` (second batch: `ebc_*`, `sdm660_lcdc_*`, `mdss_dsi_*`, `mergeWb*`, `set_vcom`, `mdp_buffer_*` etc.), `work/boot/vmlinux.elf` (data read with `tools/elfread.py`), `work/boot/dtb0.dts`, `notes/live/dmesg.txt`. Addresses are kernel VAs in `vmlinux.elf`. "Inferred" means not directly visible in code; "unknown" means not resolved.

## 1. Architecture

### Summary

There is no EPDC hardware. The "Onyx software EPDC" (`onyx,sepdc`, `ONYX_SEPDC_VERSION 798b484`) computes every waveform frame on the CPU as a 417x1083 RGB565 image in which the low byte is the 8-bit source-driver data bus and the high byte carries the gate/source control signals. Each frame is scanned out as one ordinary MDSS command-mode DSI frame (no writeback) to the TC358762, whose parallel output is wired to the panel. One DSI frame = one EPD frame (about 82 Hz).

### Update flow

| Step | Function (address) | What happens |
| --- | --- | --- |
| Android composition | fb0 = `mdss_fb` 1448x1072 | SurfaceFlinger/HWC commits to fb0. These commits apparently never reach the DSI link (`mdss_mdp_cmd_epdc_done: invalid ctx` after each commit in dmesg; inferred). The composed buffer is exported by misc device `mdp_buffer_primary` (`mdp_buffer_ioctl` 0xffffff8008470690: 0x7000 info, 0x7001 lock, 0x7002 unlock; `mdp_buffer_mmap` = dma_buf_mmap). |
| Userspace to kernel | `/dev/ebc` (`ebc_misc`, `epdc_fops`), `epdc_mmap` 0xffffff8008487b54, `epdc_ioctl` 0xffffff8008490df4 | Onyx userspace mmaps a 1448x1072x4 RGBA "extbuf" (ion, 0x5ec000 bytes) and issues `SET_EBC_SEND_UPDATE` (0x700c, 40-byte struct shaped like NXP `mxcfb_update_data`: top,left,width,height, waveform_mode, update_mode, update_marker, temp, flags, ...). Flag 0x20000 = take pixels from the extbuf, 0x10000 = fill with the clear colour (0x700e) and wait, neither = last fb0 layer; 0x2000/0x4000 = Y1/Y4 dithering (NXP values), 0x800 = Onyx "flyd" dither (dead code). Details: `notes/epdc-engine.md`. Other ioctls: 0x7000 GET_EBC_BUFFER, 0x7001 SEND_BUFFER (4-bit packed buffer, rockchip-ebc style), 0x7002 driver SN ("ONYX_EBC_DRIVER_VERSION_2.00"), 0x7003 buffer info, 0x7006 update scheme, 0x700b force waveform, 0x700d wait for update marker, 0x700e clear color, 0x700f clear all, 0x7010 wait all, 0x7014 gamma table, 0x7016 update list size, 0x701a/0x701b capture, 0x7024 cut_frame_num, 0x7026 cfa mode. |
| Convert | `_onyx_epdc_buf_put_queue` 0xffffff800848fe3c, `__onyx_epdc_buf_put_queue` 0xffffff800848f0f4 | RGBA to 4-bit gray: `onyx_rgb888_to_4bit` 0xffffff8008495bf8, gray = (77 R + 151 G + 28 B) >> 8, masked 0xf0 (0xff with a dither flag), whole frame on every request (`rgb32_to_4bit_32_neon` 0xffffff800849ed00 in practice). No rotation: the extbuf is already in panel layout (SurfaceFlinger rotates by `ro.sf.hwrotation` 270); `sf_rotation` (default 270, `rotation_map` = {90,0,270,180}, `onyx_epdc_transform_rotation` 0xffffff8008490d9c) is only used for the wireless-display copy. Dithering (`onyx_dithering_processing` 0xffffff800848b4ac) and REAGL AA (`onyx_do_aa_processing_v2` 0xffffff80084986f8 on this device) run later, in `onyx_epdc_update_wb_sg`. Update descriptor queued; `epdc_task` woken. |
| Schedule | `epdc_task` 0xffffff800848c6e8, `onyx_epdc_update_wb_sg` 0xffffff800848d4e4 | Powers up PMIC (section 3), selects temperature/mode, builds per-mode LUT (`onyx_get_waveform`), allocates one of 127 LUT slots, merges the update into the 8-bit working buffer and the per-row segment table (`mergeWbBySg*`, collision handling, section 6). |
| Frame generation | `epdc_refresh_waveform_task` 0xffffff800848c484, `_onyx_epdc_produce_wf_sg` 0xffffff800848bc24, `onyx_get_waveform_one_frame_segment_8bit` 0xffffff80084a436c | For each frame, every active segment looks up its LUT at its own frame index and writes packed 2-bit drive codes into one of 4 `buf_eink` buffers (909312 bytes each = 417x1083x2 rounded to 4 KiB) that already contain the control-signal template (`ebc_set_timing_buf`). |
| Hand to MDP | `onyx_refresh_waveform_one_frame` 0xffffff800849e778 -> lcdc op `sdm660_lcdc_reg_ebc_update_dispatch` 0xffffff80084a69d0 -> `sdm660_lcdc_reg_ebc_update` 0xffffff80084a6780 | Stores phys addr in `addr_ebc`, `up(g_mdp_refresh_sem)`. |
| Scan out | `mdss_mdp_epdc_thread_simp` 0xffffff80084a5bd4 -> `mdss_mdp_display_epdc_image_simp` 0xffffff8008c13bfc | Builds an `mdp_overlay` 417x1083, format `EPDC_IMAGE_FORMAT` = 0 (`MDP_RGB_565`, set in `onyx_mdss_mdp_epdc_init` 0xffffff80084a6d18 because DSI bpp is 16), pipe buffer = `addr_ebc` (`mdss_mdp_epdc_get_pipe` 0xffffff8008c13adc), SMMU-mapped by `mdss_mdp_epdc_dma_buf_prepare` 0xffffff80084a5b1c, then normal overlay kickoff in DSI command mode. `mdss_mdp_epdc_is_simp` returns 1 and `mdss_mdp_epdc_get_mode` returns 0, so the direct-register path (`sdm660_lcdc_reg_ebc_update_reg_mode`, `onyx_epdc_sdm660_mdp_reg_update` 0xffffff80084a58b4) is dead code. |
| Frame done | `mdss_mdp_cmd_pingpong_done_epdc` 0xffffff8008411654 -> `eink_isr_callback` = `onyx_epdc_LCDIF_isr_callback` 0xffffff800849caac | Frame counter++, `up()` the refresh task for the next frame; when no LUT is active, wake `epdc_task`, which powers down after 500 ms idle (`par+0x2390` = 500, `onyx_epdc_get_pwrdown_delay` 0xffffff800848b348). |

Per frame the TC358762 output is gated: `mdss_mdp_epdc_dma_buf_prepare` calls transiver `output_enable(1)` (`tc358762_output_enable` 0xffffff80084a6f74, drives `mode0_gpio` 43 to 1) and `mdss_mdp_epdc_frame_done` 0xffffff80084a64d0 calls `output_enable(0)`. `mdss_mdp_cmd_kickoff_epdc` 0xffffff80084123a0 sets a DSI GPIO to 1 via `mdss_dsi_panel_reset_te` 0xffffff8008445f30 and the pingpong-done handler sets it back to 0. The GPIO is at `ctrl_pdata+0x838`, most likely the TE GPIO 59 (muxed `mdp_vsync`), i.e. a software-generated TE (inferred, unverified).

### What the MDP does

Nothing EPD-specific: one SSPP fetching an RGB565 417x1083 buffer, layer mixer, pingpong, DSI command-mode interface. No writeback, no rotation, no scaling. MSMFB_MDP_PP ioctls are rejected for fb0 (dmesg). The 16-bit word in memory arrives unchanged on the DSI link as a RGB565 pixel (DSI 16-bit packing is little-endian RGB565), provided nothing in the pipe (dither, CSC, PCC) modifies it. Whether pingpong dither is active is unknown; a mainline driver must make sure it is off.

### DPI frame format (from `ebc_set_timing_buf` 0xffffff800849ce84, 8-bit panels)

Timing from DT `eink-timings`, adjusted by `onyx_epdc_set_timing` 0xffffff800849cc34 and `onyx_epdc_set_screen_info` 0xffffff800849df64:

| Name | DT property | Value | Meaning in the frame |
| --- | --- | --- | --- |
| lsl | hsync_len | 17 | SDLE pulse width (clocks) |
| lbl | left_margin | 11 | line begin (clocks) |
| ldl | computed | 362 | data clocks = xres*2 bits / panel_width(8) = 1448/4 |
| lel | right_margin | 31 - 4 = 27 | line end; `timing_version == 0 && lel > 4` subtracts 4 |
| fsl | vsync_len | 2 | frame sync lines |
| fbl | upper_margin | 5 | frame begin lines |
| fel | lower_margin | 4 | frame end lines |
| xres_lcd | lsl+lbl+lel+ldl | 417 | DPI/DSI line length in pixels (= SDCLK periods) |
| yres_lcd | yres+fsl+fbl+fel | 1083 | DPI/DSI lines |

`gdck_sta`, `lgonl`, `sdshr`, `gdlr`, `timing_version`, `half_empty` are absent in DT (0). `half_empty = 1` would make ldl = xres*4/panel_width. `panel_width = 16` switches to `ebc_set_timing_buf_16bits` and `*_16bit` frame writers.

Each DPI pixel is one 16-bit little-endian word = one SDCLK. Bit assignment (signal names inferred from the pulse shapes; positions are exact). Rows/columns are DSI line/pixel indices, 0-based:

| Bit | RGB565 channel | Waveform | Inferred signal |
| --- | --- | --- | --- |
| 7:0 | G[2:0] B[4:0] | 4 pixels x 2 bits, first (leftmost) pixel in bits 7:6 | SD[7:0] source data |
| 8 | G3 | always 0 | unused |
| 9 | G4 | rows 0..1078: low for columns 0..51 (lt/8), high 52..416; rows 1079..1082 low | GDCLK / CKV (one rising edge per line) |
| 10 | G5 | high except row 2 col 234 .. row 4 col 233 (2 lines, starts mid-line at (lt-lt/8)/2 + lt/8) | GDSP / SPV, active low |
| 11 | R0 | high except columns 34..395 of rows 7..1078 (exactly the 362 data clocks) | SDCE / XSTL, active low |
| 12 | R1 | always 1 | constant, probably GDOE or SDOE (unknown which) |
| 13 | R2 | always 1 | constant, probably SDOE or GDOE |
| 14 | R3 | high for columns 6..22 (17 clocks) of rows 7..1078 | SDLE / XLE |
| 15 | R4 | `sdshr` & 1 = 0, over fbl+yres rows | SDSHR (source shift direction) |

The table above describes the template as `ebc_set_timing_buf` builds it (control in the high byte). The frame writers put the drive codes into the low byte, and then `_onyx_epdc_produce_wf_sg` 0xffffff800848bc24 swaps the two bytes of every word of the frame (`CONFIG_ONYX_EPDC_PANEL_DATA_CTRL_END_SWAP=y`, panel_width 8) before it is handed to the MDP. So the scanned-out buffer has the control signals in the low byte and the data in the high byte (idle word 0x003c, data-clock word 0x0034), which is the layout mainline needs (`notes/display-bringup.md`). Confirmed with frames captured through the stock capture ioctl, whose drive codes also match the wbf LUTs bit-exactly (`notes/epdc-engine.md` section 10).

The EPD line is shifted 6 clocks (lbl - lbl/2) right of the DSI line: SDLE 6..22, line begin 23..33, data 34..395, line end 396..416 and 0..5 of the next line. `ebc_get_fdl_pos` = 6 + 417*7 = 2925, `ebc_get_ldl_pos` = lsl+lbl = 28, `ebc_get_lt` = 417. Data for panel row r, pixel x is written to word `fdl_pos + ldl_pos + r*417 + x/4` (low byte), bits `(3 - x%4)*2`. `par+0xf0` reverses row order (scan direction). The template is built once (into `buf_eink[0]`, copied to the others); frame writers only touch the low byte.

Rates: DSI line 417 + hbp 1, frame 1083 + vbp 30, 90 Hz, 16 bpp, 2 lanes: `mdss_dsi_calc_bitclk` 0xffffff800844a274 (Onyx branch for panel type 1) gives 90 * 8 * 2 * 418 * 1113 / 2 = 334.97 Mbit/s per lane, byte clock = pclk = 41.87 MHz (matches dmesg). The EPD data rate is 417*1083*90 = 40.6 MHz, matching DT `sdclk-frequency = 40000000`. How the TC358762 derives its DPI PCLK (DSI-derived or its SYSPLL) is unknown. The waveform file says 85 Hz; the mode says 90 Hz, but each frame starts on a software TE edge after the previous transfer (11.3 ms), so stock actually runs at about 82 Hz (`notes/display-bringup.md`).

## 2. Waveform

### Loading

`onyx_epdc_init_wavefw` 0xffffff800848881c: if `/onyxconfig/waveform/waveform.wbf` can be opened it requests firmware `waveform.wbf`, otherwise `eink_waveform.wbf`, via `request_firmware_nowait`. The kernel firmware search path `fw_path` (0xffffff8008fe30f0) was patched to {`fw_path_para`, `/vendor/waveform`, `/onyxconfig`, `/onyxconfig/waveform`, `/waveform`, `/vendor/firmware/awinic/`, `/lib/firmware/updates/<ver>`, `/lib/firmware/updates`, ...}. On this device the onyxconfig copy is missing, so `/waveform/eink_waveform.wbf` (system image) is used (dmesg). `onyx_epdc_fb_fw_handler` 0xffffff800848b958 copies it and calls `onyx_waveform_parse_pvi` (DT `waveform_file_format` 0, default) or `onyx_waveform_parse_imx` (1, NXP-converted layout with 8-byte table entries and uncompressed frames). The panel SPI flash (`epd_spi_flash`, `/dev/spi_flash`) is not read by the kernel: userspace `/system/bin/wf_init` dumps 512 KiB of it and `/system/bin/pviwf_parser` converts it to `/onyxconfig/waveform/waveform.wbf` and extracts the VCOM (mV); `/system/bin/wf_init` then writes VCOM/10 to the PMIC sysfs unless the user set `com.android.vcom`. `onyx_epdc_load_color_lut` also tries `/waveform/cfa_lut.bin` (color panels only).

### File format (as parsed by `onyx_waveform_parse_pvi` 0xffffff800849b328)

| Offset | Field |
| --- | --- |
| 0x00 | u32 CRC32 of the file with these 4 bytes zeroed (not checked by the driver; matches here) |
| 0x04 | u32 file size |
| 0x08 | u32 serial; 0x0c run type; 0x0d fpl platform; 0x0e u16 fpl lot |
| 0x10 | mode_version (0x19): selects the `wf_trans_info` row |
| 0x11..0x15 | wf version, subversion, type, fpl size, mfg code |
| 0x16 | wf revision; if 2, frame rate is BCD at 0x17, else frame rate at 0x18 |
| 0x1a | vcom offset |
| 0x1c | u24 xwia (extra info: length byte + name) |
| 0x1f | cs1 = sum(0x08..0x1e) |
| 0x20 | u24 wmta (mode table) |
| 0x23 | fvsn; 0x24 luts (4 means 32 gray levels, 5-bit); 0x25 mc = modes-1; 0x26 trc = temp ranges-1; 0x27 flags; 0x28 eb (end byte); 0x29 sb (RLE toggle byte) |
| 0x2f | cs2 = sum(0x20..0x2e) |
| 0x30 | trc+2 temperature bounds (lower bounds plus final upper bound), then 1 checksum byte |
| wmta | mc+1 entries: u24 address + checksum byte -> per-mode temp table |
| mode table | trc+1 entries: u24 address + checksum byte -> encoded waveform |

Encoded waveform (`onyx_waveform_decode_frames_pvi` 0xffffff800849af90): bytes until `eb`; `sb` toggles between RLE mode (pairs `data, count`: `data` repeated count+1 times) and raw mode (single data bytes). Each data byte yields 4 two-bit values, LSB first. After `eb` comes a checksum byte = (sum of all bytes including `eb`) & 0xff. Values form gray_num x gray_num = 1024 entries per frame; frames = total / 1024.

### In-memory layout

Waveform info at `par+0x760` (`par` = `p_onyx_par`): header copy, name at +0x36, gray_num at +0x76, then per temperature range a 0xd0-byte entry at +0x80: temperature lower bound (byte), then per wbf mode 12 bytes {u16 frames, u32 0, u32 byte offset}, and at +0xc8 a pointer to the decoded buffer (one byte per 2-bit value).

Per wbf mode, `onyx_get_waveform` 0xffffff800849c33c builds on demand (flag `par+0x2280+mode`, cleared by `onyx_epdc_set_temp`) a 512 KiB LUT at `par+0x2228+8*mode` via `onyx_get_waveform_allframes_4bit` 0xffffff800849c190:

| Offset | Content |
| --- | --- |
| 0x00000 | 16 bytes `06 04 02 00` x4 (shift table, used by NEON code) |
| 0x00010 + 256*f | "partial" LUT for frame f: entries with new == old forced to 0 |
| 0x40000 | same 16-byte header |
| 0x40010 + 256*f | "full" LUT for frame f (all entries) |

Entry index is `(new << 4) | old` (4-bit levels). For 32-level files the 4-bit level g uses wbf level 2g: `lut[new*16+old] = wbf[f][2*new][2*old]`, where the wbf frame matrix is indexed `[new*32 + old]` (confirmed with DU/A2: row new=0 drives 1, row new=15 drives 2). Drive codes: 0 = no drive, 1 = towards black, 2 = towards white (3 unused in this file). `onyx_convert_waveform_data_pvi` 0xffffff800849bfe4 patches GLR16/GLD16 at 5-bit indices (30,31) := (31,31) and (30,29) := (29,29) for REAGL AA.

Working buffers: `par+0x6a8` 8-bit per pixel `(new << 4) | old` (used by the segment path), `par+0x698` 16-bit per pixel (5-bit variant `new5 << 5 | old5` used by the `*_16bit` writers). `onyx_get_waveform_byte_index` 0xffffff80084895f4 shifts new into old.

### Temperature and mode selection

Temperature index (`onyx_epdc_fb_get_temp_index` 0xffffff8008489544, same rule in `onyx_get_waveform`): last range i with bound[i] <= T, clamped to [0, trc]. Logical mode numbers (used by ioctls and the driver) map to wbf modes through `wf_trans_info` (0xffffff8009f2c7b8, 17 rows of 16 ints: {mode_version, ?, map[14]}). `get_glr16_mode_index` 0xffffff8008499f34 picks the last row whose mode_version matches (row 7 for 0x19; dmesg `waveform_info_index = 7`); `get_waveform_mode_index` 0xffffff8008499ea4 and `onyx_waveform_mode_transform` 0xffffff8008499da8 do the lookup. Names come from the driver's printk (`gc16[2] glr16[4] gld16[5] a2[6]`) and `is_regal_waveform_mode`; the wbf mode names are the standard E Ink set for mode version 0x19 and match the frame counts (inferred).

| Logical | Name | wbf mode | Frames at 24-27 C |
| --- | --- | --- | --- |
| 0 | INIT | 0 | 113 |
| 1 | DU | 1 | 22 |
| 2 | GC16 | 2 | 38 |
| 3 | GC4 | none | |
| 4 | A2 | 6 | 10 |
| 5 | GLR16 (REAGL) | 4 | 38 |
| 6 | GLD16 (REAGL-D) | 5 | 38 |
| 7 | GL16 | 3 | 38 |
| 8 | DU4 | 7 | 24 |

Other rules in `onyx_epdc_update_wb_sg`: the first A2 update after a non-A2 update is replaced by logical mode 9 if the file has it, else DU. `cut_frame_num` (DT, 0 here) shortens DU and A2.

### tools/wbf_parse.py output

`python3 tools/wbf_parse.py` (add `--lut MODE TEMP_C [FRAME]` to dump 4-bit LUTs):

```
file: work/fs/system/waveform/eink_waveform.wbf (256003 bytes)
name: 320_R110_AE4D21_ED060KD1C3_TC
  checksum       0xd4126ba7 (3557976999)
  filesize       0x3e803 (256003)
  serial         0x1585 (5509)
  run_type       0x11 (17)
  fpl_platform   0x0 (0)
  fpl_lot        0x6e (110)
  mode_version   0x19 (25)
  wf_version     0x4d (77)
  wf_subversion  0x21 (33)
  wf_type        0x50 (80)
  fpl_size       0x0 (0)
  mfg_code       0x6f (111)
  wf_revision    0x0 (0)
  frame_rate_hz  0x55 (85)
  vcom_offset    0x0 (0)
  xwia           0x40 (64)
  wmta           0x5f (95)
  fvsn           0x1 (1)
  luts           0x4 (4)
  mc             0x7 (7)
  trc            0xd (13)
  awf            0x3 (3)
  eb             0xff (255)
  sb             0xfc (252)
  gray_num       0x20 (32)
  cs1 ok, cs2 ok, temp table cs ok, crc32 ok
temperature ranges (14):
  [ 0]  0 <= T <  3 C
  [ 1]  3 <= T <  6 C
  [ 2]  6 <= T <  9 C
  [ 3]  9 <= T < 12 C
  [ 4] 12 <= T < 15 C
  [ 5] 15 <= T < 18 C
  [ 6] 18 <= T < 21 C
  [ 7] 21 <= T < 24 C
  [ 8] 24 <= T < 27 C
  [ 9] 27 <= T < 30 C
  [10] 30 <= T < 33 C
  [11] 33 <= T < 38 C
  [12] 38 <= T < 43 C
  [13] 43 <= T < 48 C
modes (8), frame counts per temperature range:
  mode  name      0    3    6    9   12   15   18   21   24   27   30   33   38   43
     0  INIT    152  136  120  108   92  163  139  125  113   87   79   71   63   59
     1  DU       73   65   57   51   43   37   31   26   22   19   17   15   13   12
     2  GC16    131  116  102   90   77   66   55   46   38   38   38   38   38   38
     3  GL16    131  116  102   90   77   66   55   46   38   38   38   38   38   38
     4  GLR16   131  116  102   90   77   66   55   46   38   38   38   38   38   38
     5  GLD16   131  116  102   90   77   66   55   46   38   38   38   38   38   38
     6  A2       35   31   28   24   21   17   15   12   10   10   10   10   10   10
     7  DU4      84   75   65   58   49   42   35   29   24   24   24   24   24   24
driver logical mode -> wbf mode (wf_trans_info[7]):
  logical 0 (INIT) -> wbf 0
  logical 1 (DU) -> wbf 1
  logical 2 (GC16) -> wbf 2
  logical 4 (A2) -> wbf 6
  logical 5 (GLR16) -> wbf 4
  logical 6 (GLD16) -> wbf 5
  logical 7 (GL16) -> wbf 3
  logical 8 (DU4) -> wbf 7
```

The temperature-index-8 column matches dmesg (`mode[0] = 113 frames` ... `mode[7] = 24 frames`, `set temp[24] temp_index[8]`).

## 3. TPS6518x (TPS65185-class, rev 0x66) on i2c-8 @ 0x68

Register names follow the TPS65185 datasheet (0x00 TMST_VALUE, 0x01 ENABLE, 0x03 VCOM1, 0x04 VCOM2, 0x05 INT_EN1, 0x07 INT1, 0x09 UPSEQ0, 0x0a UPSEQ1, 0x0b DWNSEQ0, 0x0c DWNSEQ1, 0x0d TMST1, 0x0f PG, 0x10 REVID). Every register access first calls `_tps6518x_wakeup` 0xffffff800856f69c: if asleep, WAKEUP (GPIO 113) = 1 and 4 ms delay. `_tps6518x_sleep` 0xffffff800856f63c: WAKEUP = 0.

GPIOs (DT flags all active high): WAKEUP 113, VCOM_CTRL 106, `gpio_pmic_v3p3` 93 (printed as "powerup"; only driven when `gpio_powerup_force` is set, so held low here; probably the PWRUP pin, inferred), PWRGOOD 52 (input, active high). Supplies: `vddio` = fixed 3.3 V regulator on GPIO 35, `vddi2c` = pm660_l11 (1.8 V).

### Probe

| Step | Function | Action |
| --- | --- | --- |
| 1 | `tps6518x_probe` 0xffffff8008683e9c | enable `vddio`, enable `vddi2c`, 10 ms, WAKEUP = 1 (request as output high, then free), 4 ms, 200 ms |
| 2 | `tps6518x_detect` 0xffffff8008683c20 | read 0x10 REVID; accepted: 0x45,0x46,0x50,0x51,0x55,0x56,0x60,0x61,0x65,0x66,0x67 (reads 0x66) |
| 3 | `tps6518x_regulator_probe` 0xffffff800856fe78 | request WAKEUP out low, VCOM_CTRL out low, GPIO 93 out low, PWRGOOD input; register DISPLAY, VCOM, V3P3, TMST regulators |
| 4 | `tps6518x_setup_timings` 0xffffff800856fb7c | rev 0x45/46/55/56/65/66/67: read 0x09..0x0c; if any differs write 0x09 = upseq0 0xe4, 0x0a = upseq1 0x00, 0x0b = dwnseq0 0x1e, 0x0c = dwnseq1 0x00. (Rev 0x50/51/60/61 would get 0x09..0x0b = pwr_seq0..2 = 0xe1, 0x30, 0x33.) |

`tps6518x_sensor_probe` registers hwmon `tps6518x-sns` (`temp_input`, `vcom_value`).

### Power up (epdc_task enables regulators in this order)

| Regulator | Function | Register/GPIO sequence |
| --- | --- | --- |
| V3P3 | `tps6518x_v3p3_enable` 0xffffff800856f874 | wakeup; ENABLE = (shadow & 0x1f) or 0x20 = 0x20 (V3P3_EN); sleep `delay_3v3_highv` = 3 ms. Up to 5 tries (on I2C error: 5 ms, WAKEUP=0, 21 ms). |
| DISPLAY | `tps6518x_display_enable` 0xffffff8008570888 | `_tps6518x_vcom_set_voltage(vcom_value)` (no-op, see VCOM); `tps6518x_setup_timings`; ENABLE = (shadow & 0x30) or 0x0f = 0x2f; ENABLE = shadow or 0x80 = 0xaf (ACTIVE). Poll PWRGOOD GPIO every 1 ms for max_wait*3 = 72 ms. On timeout read ENABLE and PG (0x0f, 0xfa = all good; accepted as success), else retry twice: display_disable, ENABLE = 0, WAKEUP = 0, 21 ms + 300 ms, V3P3 enable, 2 ms. dmesg shows one such retry (`Reg Enable: [0x1] 0xAF`, `Reg PowerGood: [0xf] 0x0`). |
| VCOM | `tps6518x_vcom_enable` 0xffffff8008570708 | first time after power good: `_tps6518x_vcom_set_voltage`; read VCOM2 (0x04); VCOM_CTRL GPIO 106 = !(VCOM2 bit 5, HiZ) = 1. (Without the GPIO: ENABLE = (shadow & 0x2f) or 0x10.) |
| TMST | `tps6518x_tmst_enable` | no-op |

After the PMIC, `onyx_epdc_LCDIF_enable(1)` -> `sdm660_lcdc_enable` 0xffffff80084a52ac -> IOMMU on and `tc358762_sleep(0)` (0x47c = 0).

### Power down (`onyx_epdc_powerdown` 0xffffff8008487c38, 500 ms after the last frame)

| Order | Function | Action |
| --- | --- | --- |
| 1 | `tps6518x_vcom_disable` 0xffffff8008570a98 | VCOM_CTRL GPIO 106 = 0 (without GPIO: ENABLE &= 0x2f, 1 ms) |
| 2 | `tps6518x_display_disable` 0xffffff800856f7d8 | ENABLE = (shadow & 0x2f) or 0x40 = 0x6f (STANDBY); sleep delay_3v3_highv + max_wait = 27 ms |
| 3 | TMST disable | no-op |
| 4 | `tps6518x_v3p3reg_disable` 0xffffff8008570b14 (skipped if `support_tps_3v3_always_alive`) | ENABLE = 0x00; WAKEUP = 0; 21 ms |
| 5 | `onyx_epdc_LCDIF_enable(0)` -> `sdm660_lcdc_disable` 0xffffff80084a5288 | IOMMU off, TC358762 0x47c = 0x80 |

### VCOM

The regulator path does not program VCOM: `_tps6518x_vcom_set_voltage` 0xffffff800857060c returns without writing if uV <= 199999, and `tps6518x_vcom_value` defaults to -1250000 (0xffffff8009f44974, overridable with kernel parameter `tps6518x=vcom=...`, `tps6518x_setup` 0xffffff8009788278). For uV >= 200000 it would write VCOM1 = 0xff and VCOM2 |= 1 (constant-folded, looks broken).

VCOM is set through sysfs `/sys/devices/soc/c1b8000.i2c/i2c-8/8-0068/tps6518x-sns/vcom_value` (`set_vcom` 0xffffff80089af718), value in 10 mV units (223 = -2.23 V), and burned into the TPS65185 EEPROM:

1. enable V3P3 regulator, read REVID
2. INT_EN1 (0x05) |= 0x01 (PRGC_EN)
3. VCOM1 (0x03) = N & 0xff (0xdf for 223); VCOM2 (0x04) = ((N >> 8) & 0xff) or 0x40 (PROG) = 0x40
4. poll INT1 (0x07) bit 0 (PRGC) up to 5 times, 50 ms apart
5. VCOM1 = 0, VCOM2 = 0, WAKEUP = 0, 10 ms, WAKEUP = 1, read back 0x03/0x04 and compare (reload from NVM); up to 3 attempts, 300 ms apart
6. disable V3P3

`show_vcom` reads `VCOM1 | (VCOM2 << 8)`. For mainline, writing VCOM1 = 0xdf and VCOM2 bit 0 = 0 after power-up (without PROG) is equivalent.

### Temperature

`tps6518x_tmst_get_temperature` 0xffffff800856f924: TMST1 (0x0d) = 0x80 (READ_THERM), poll 0x0d bit 5 (CONV_END) up to 50 x 1 ms, read TMST_VALUE (0x00) as signed degrees C; 0xf6 or I2C error returns 25. Not used by the EPDC here (see section 6).

## 4. TC358762 on i2c-8 @ 0x0b

Programmed over I2C (not DSI): `tc358762_write_reg` 0xffffff80084a6ea8 sends 6 bytes: register address big-endian (2 bytes), value little-endian (4 bytes). `tc358762_read_reg` 0xffffff8008c142d8: write 2-byte address, read 4 bytes. Registers are 32-bit.

GPIOs and supplies (DT `onyx,tc358762`): reset 42 (active low), `vddc_12v_en_gpio` 45 (1.2 V enable), `mode0_gpio` 43 (used as output enable), `osc_enable_gpio` 55 (reference oscillator enable, inferred), `vdd1v8` = pm660_l11, `vddio` = fixed 3.3 V GPIO 35 regulator. `panelvdd` (pm660l_l8) is only enabled and immediately disabled in probe.

Power on (`tc358762_power_ctrl(1)` 0xffffff80084a6fbc): enable vdd1v8; osc_enable = 1, 5 ms; mode0 = 0; reset = 0 (asserted); 1 ms; 1v2 enable = 1; 1 ms; enable vddio; 3 ms; reset = 1; 3 ms. Power off: mode0 = 0, reset = 0, 1 ms, vddio off, 1 ms, 1v2 = 0, 1 ms, vdd1v8 off, osc_enable = 0.

Probe (`tc358762_probe` 0xffffff80084a7644): power on, write 0x47c = 0, wait 30 ms, read 0x4a0 (IDREG) must be 0x6200, then `tc358762_init` 0xffffff80084a75cc writes the table selected by `timing_index`: `CSWTCH.109` (0xffffff8008fb8788)[timing_index-1], so 4 -> `tc358762_reg_1448x1072_kd1` (0xffffff8009f2dad8). Names from `panel-raspberrypi-touchscreen.c`; the readback column is the dmesg dump.

| # | Reg | Name | Value | Readback | Mainline tc358762.c |
| --- | --- | --- | --- | --- | --- |
| 1 | 0x47c | SYSPMCTRL | 0x00000000 (wake) | 0x0 | not written |
| 2 | 0x210 | DSI_LANEENABLE | 0x00000007 (CLK, D0, D1) | 0x7 | 0x3 (1 lane only) |
| 3 | 0x164 | PPI_D0S_CLRSIPOCOUNT | 0x00000021 | 0x21 | 5 |
| 4 | 0x168 | PPI_D1S_CLRSIPOCOUNT | 0x00000021 | 0x21 | 5 |
| 5 | 0x144 | PPI_D0S_ATMR | 0 | 0 | 0 |
| 6 | 0x148 | PPI_D1S_ATMR | 0 | 0 | 0 |
| 7 | 0x114 | PPI_LPTXTIMECNT | 0x00000007 | 0x7 | 3 |
| 8 | 0x450 | SPICMR | 0x00000001 | 0x1 | 0 |
| 9 | 0x454 | SPITCR | 0x00000122 | 0x122 | not written |
| 10 | 0x484 | GPIOO | 0 | 0 | not written |
| 11 | 0x480 | GPIOC | 0x0000001f | 0x1f | not written |
| 12 | 0x400 | APLCTRL | 0 | 0 | not written |
| 13 | 0x410 | RDPKTLN | 0x00000007 | 0x7 | not written |
| 14 | 0x418 | MEMWRCMD | 0x0000003c (DCS write_memory_continue) | 0x3c | not written |
| 15 | 0x440 | DBIBCTRL | 0x00000110 | 0x110 | not written |
| 16 | 0x464 | SYSCTRL | 0x0000040f | 0x40f | 0x40f |
| 17 | 0x420 | LCDCTRL | 0x00100000 (VSDELAY=1; no RGB888, no VTGEN, no EVTMODE, no UNK6) | 0x100000 | VSDELAY(1), RGB888, UNK6, VTGEN, sync polarities |
| 18 | 0x104 | PPI_STARTPPI | 1 | 0 (self-clearing) | 1 |
| 19 | 0x204 | DSI_STARTDSI | 1 | 0 | 1 |
| 20 | 0x468 | SYSPLL1 | 0x00000004 | 0x4 | not written |
| 21 | 0x470 | SYSPLL3 | 0x68420000 | 0x68420000 | not written |

No delays between writes (mainline sleeps 100 ms after SYSCTRL and after START). Meaning of SPICMR/SPITCR, GPIOC/GPIOO, DBIBCTRL and the SYSPLL fields is unknown without the datasheet. The other 13 tables (`tc358762_reg_*`, 0xffffff8009f2d438..0xffffff8009f2dd98) cover other Onyx panels.

Runtime: `tc358762_sleep` 0xffffff80084a755c writes 0x47c = 0x80 (sleep) or 0 (wake) on EPD power down/up; `tc358762_suspend`/`tc358762_resume` do the same, or full power off/on + re-init when suspend state is 3. `tc358762_output_enable` toggles GPIO 43 around every frame.

### What mainline `drivers/gpu/drm/bridge/tc358762.c` lacks

- I2C register access (mainline only uses DSI generic writes) and the chip ID check (0x4a0 = 0x6200).
- Dual-lane DSI (forces `dsi->lanes = 1`, TODO comment).
- DSI command-mode input: mainline hardcodes `MIPI_DSI_MODE_VIDEO | ..._SYNC_PULSE`; needs APLCTRL, RDPKTLN, MEMWRCMD = 0x3c, DBIBCTRL.
- RGB565 input (mainline forces `MIPI_DSI_FMT_RGB888` and LCDCTRL RGB888 + VTGEN + UNK6).
- SYSPLL1/SYSPLL3 programming, SPICMR = 1 / SPITCR, GPIOC/GPIOO, SYSPMCTRL sleep/wake.
- CLRSIPOCOUNT 0x21 and LPTXTIMECNT 7 (mainline 5 and 3, tuned for its DSI clock).
- Extra power control: 1.2 V enable GPIO, reference oscillator enable GPIO, second supply (vdd1v8 + vddio vs single `vddc`), output-enable GPIO toggled per frame, power sequencing with the delays above.
- A way to express a non-video "panel" downstream (EPD timing lives in the pixel data, no `drm_display_mode` sync semantics).

## 5. DSI host side

From DT node `qcom,mdss_dsi_nt35695b_truly_fhd_cmd` (name is a leftover; the "panel" is the TC358762) and dmesg:

| Item | Value |
| --- | --- |
| Mode | command mode (`dsi_cmd_mode`), `mdss_dsi_find_panel_of_node` forces DT parsing ("epdc force parse panel info") |
| Lanes | 2 (lane-0, lane-1), clock lane |
| Format | 16 bpp (`qcom,mdss-dsi-bpp = 16`, RGB565) |
| Resolution sent | 417x1083 (DT 1448x1072 is overridden by `onyx_epdc_set_screen_info`, called from `mdss_dsi_panel_init` 0xffffff8008446bd0) |
| Porches used in clock calc | hbp 1, vbp 30 (hfp 96, hpw 16, vfp 4, vpw 1 in DT, unused for panel type 1) |
| Frame rate | 90 |
| Bit clock | 334.97 Mbit/s per lane; byte clock 41.871060 MHz; pclk 41.871060 MHz; escape 19.2 MHz |
| PHY | `qcom,mdss-dsi-panel-timings-phy-v2` = 24 1e 08 09 05 03 04 a0 (x4 data lanes), 24 1a 08 09 05 03 04 a0 (clock); t-clk-post 0x02, t-clk-pre 0x2d |
| On command | `15 01 00 00 09 00 02 3a 05`: DCS short write with parameter, set_pixel_format (0x3a) = 0x05 (16 bpp), LP mode, 9 ms wait |
| Off command | none |
| Other | EoT append, DMA trigger sw, MDP trigger none, TE pin select 1, `te-using-te-pin`, `te-check-enable`, TE GPIO 59 (`mdp_vsync`), reset GPIO 53 with sequence 1/10 ms, 0/10 ms, 1/10 ms, continuous splash enabled |

Pixel data therefore travels as DCS write_memory_start/continue long packets (command-mode MDP), matching MEMWRCMD = 0x3c on the bridge.

## 6. Other details for a mainline driver

- Temperature: the EPDC does not measure it on this device. DT `sepdc` lacks `temp_deteck_enable`, so `onyx_epdc_draw_mode0` 0xffffff800848b62c sets a fixed 24 C (temp index 8) and the auto-read in `onyx_epdc_update_wb_sg` is skipped. If enabled, the source is `epdc_thermal_get_temp_from_soc` 0xffffff80089b1c1c: average of thermal zones from DT `epdc-thermal-zones` (`battery` / 1000, `emmc_therm` / 1), re-read after `par+0x60` seconds, plus `temp_diff`; or the PMIC TMST regulator with `temp_deteck_from_pmic`. A mainline driver should use the TPS65185 TMST or a thermal zone.
- Initial clear: `onyx_epdc_draw_mode0` queues an INIT (logical 0) full update of white, unless `kernel_init_mode_disable` (set in DT) keeps the bootloader splash (`splash_mem_addr 0x9d400000`, RGB565 converted by `onyx_rgb565_to_4bit`).
- Update queue and collisions: up to 127 concurrent LUTs (bitmask of 4 x u32, `epdc_get_free_lut`), mempools of 64 update descriptors (144 bytes) and 128 LUT descriptors (1168 bytes). The per-row `segmentTable` (`initSegments` 0xffffff80084a1220; runs of {s16 x, s16 len, u8 lut, pad}, lut 0x7f = idle) records which LUT drives each pixel run. Partial updates claim changed 8-pixel blocks of idle runs (`mergeWbBySgPartUpdateBlock_4bit` 0xffffff80084a16ec; single pixels with `mergeWbBySgPartUpdatePixel_4bit` 0xffffff80084a23bc for DU with flags 0 and for 0x40000/0x80000), full updates claim every idle run touching the rect; busy runs make the update collide and be resubmitted when their LUTs finish (verified on device, `notes/epdc-engine.md` sections 6 and 8). Each LUT has its own frame counter (`+0x35`) and frame count (`+0x34`); when it reaches the end its runs return to 0x7f and `cleanSegmentTable` 0xffffff80084a1494 merges adjacent idle runs. Update scheme 2 (NXP QUEUE_AND_MERGE numbering, inferred). update_mode 0 = partial LUT, 1 = full LUT.
- Dithering: Y1 (`do_dithering_processing_Y1_v1_0`, 2-level Atkinson), Y4 (`..._Y4_v1_0`, 16-level Atkinson variant) over the whole frame with a fresh error buffer per update; "flyd" is never called. Burkes/Sierra/Jarvis variants exist but are not called from `onyx_dithering_processing`. Exact kernels: `notes/epdc-engine.md` section 7.
- AA: `onyx_do_aa_processing_v2` (selected because `par+0x258c` = 0) works on the 5-bit working buffer: a white (30) pixel with an 8-neighbour darker than 29 becomes 31, combined with the GLR16/GLD16 LUT patch above (REAGL). `onyx_do_aa_processing_v3` is not used on this device.
- Rotation: none in the kernel (the `argb32_rotation_pos{90,180,270}_neon` helpers only feed the wireless-display buffer); the extbuf and fb0 are in panel layout, 1448x1072 landscape.
- Gamma: optional 256-byte table on the gray byte (`SET_EBC_GAMMA_TAB` 0x7014, enable 0x7015, `onyx_gamma_correction`); only 16 entries matter without dithering.
- Buffers: 4 frame buffers of 909312 bytes (kmalloc, physically contiguous, phys 0xe7800000..), plus a clean template; frames are produced ahead into a queue of 4 (`e_w_b_i(): queue 4 free waveform_desc`).
- Suspend: `onyx_epdc_fb_suspend`/`resume`, TC358762 sleep via 0x47c, PMIC V3P3 off unless `support_tps_3v3_always_alive`.

## Open questions

- Physical wiring TC358762 DPI pins to the panel connector (which RGB bits are SD[7:0] and which control line is which); signal names above are inferred from pulse shapes. Bits 12 and 13 are constant 1 and could be GDOE/SDOE/MODE.
- TC358762 semantics of SYSPLL1/SYSPLL3, DBIBCTRL 0x110, SPICMR/SPITCR, GPIOC 0x1f, and whether its DPI PCLK comes from the PLL or the DSI clock; no datasheet.
- Whether the MDP pingpong dither/other post-processing is off for this 16 bpp command-mode path (it must be for the control bits to survive).
- What `mdss_dsi_panel_reset_te` really toggles (TE GPIO 59 as a software TE is inferred) and how the MDP gets TE.
- Which component writes `/onyxconfig/com.android.vcom` (223) to `vcom_value`; the value is in the PMIC EEPROM (mainline reads VCOM1 0xdf without writing it).
- Whether the SPI flash waveform differs from `/waveform/eink_waveform.wbf`; `/dev/spi_flash` is unused on this unit (wf_init found no device).
- Why the last data row (1078) has no SDLE after it within the frame (it is latched only by the next frame's first SDLE); gate/source alignment may be panel-specific tuning.
