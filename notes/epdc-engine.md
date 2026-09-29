# Stock e-ink update engine (Onyx sepdc): specification

What the stock kernel does between a `/dev/ebc` or fb0 update request and the 2-bit drive codes in each scanned-out frame, precise enough to reimplement. Architecture, waveform file and frame format are in `notes/epdc.md`; how SurfaceFlinger/HWC issue updates is in `notes/stock-userspace.md`. Addresses are kernel VAs in `work/boot/vmlinux.elf`; `par` is `p_onyx_par`. Decompiled sources: `work/decomp/`, `work/decomp2/`. The per-pixel stages are implemented in `tools/epd_ref.py`; the on-device test tool is `stock/ebctest/` (section 13).

Screen constants on this device: W = 1448 (`par+0xe8`), H = 1072 (`par+0xec`), stride = W for every gray and working buffer, `par+0xf0` (row reversal) = 0, panel_width 8, CFA mode 0 (`par+0x54` = 0), REAGL enabled by SurfaceFlinger (`par+0x2a00` != 0), `par+0x6b8` = 1 (5-bit working buffer supported), `par+0x258c` = 0 (selects AA v2), HZ = 100.

## 1. Summary

| Stage | Rule | Verified on device |
| --- | --- | --- |
| Source | full RGBA extbuf (1448x1072, byte 0 = R), converted whole-frame on every request; the rect only selects what is merged | yes |
| Rotation | none in the kernel; extbuf pixel (x, y) is panel row y, source pixel x | yes (frames) |
| Gray | `((77 R + 151 G + 28 B) >> 8) & mask`, mask 0xf0, or 0xff when a dither flag (0x2000, 0x4000, 0x800) is set | bit-exact |
| Gamma | optional 256-byte table on the masked gray, not re-masked | bit-exact |
| Dither | Y1 (0x2000): 2-level Atkinson; Y4 (0x4000, without 0x2000): 16-level Atkinson variant with the error taken from the undithered pixel; whole frame, fresh error buffer per update; update becomes full-screen | bit-exact |
| flyd (0x800) | dead code (never called) | static |
| Region | partial updates shrink to the bounding box of changed pixels, which may grow by up to 7 pixels left/right of the request (8-pixel block search) | yes |
| Merge | segment table of per-row runs; partial = 8-pixel blocks (default) or single pixels (DU with flags 0, 0x40000, 0x80000); full = every idle run touching the rect; busy runs cause a collision and a resubmission | bit-exact |
| Modes | A2 always merges as full; the first A2 after another mode is driven with DU; GLR16/GLD16 use a separate 16-bit REAGL path with AA v2 | yes (A2, DU substitution, REAGL merge); AA static |
| Frames | per pixel `lut[frame][(new << 4) \| old]`, partial table has new == old zeroed; bytes of every word swapped before scanout (data in the high byte) | bit-exact |
| Temperature | fixed 24 C (index 8); `upd.temp` ignored | static + dmesg |
| Power down | 500 ms after the last frame session | static |

## 2. Buffers

| Buffer | Location | Format |
| --- | --- | --- |
| extbuf | ion dma-buf, `par+0x2960` (kernel VA), `par+0x2980` (dma_buf), mmap of `/dev/ebc` | W x H RGBA, stride W*4; byte 0 R, 1 G, 2 B, 3 ignored |
| gray ring | `par+0x558 + 8*i`, 3 slots of W*H (`onyx_get_next_fb_offset` 0xffffff800848f030 picks a slot that is neither the latest `par+0x544` nor the one being merged `par+0x548`); `par+0x540` = index of the latest | one byte per pixel, 4-bit level in bits 7..4 (after dithering/cleaning, low nibble 0) |
| dither/REAGL copy | `par+0x570`, W*H | as gray |
| working buffer, 8-bit | `par+0x6a8`, W*H | `(new << 4) \| old`, 4-bit levels (0 black, 15 white) |
| working buffer, 16-bit | `par+0x698`, W*H u16 | REAGL path: bits 9..5 new5, bits 4..0 old5 (5-bit levels, 4-bit level g = 2g) |
| segment table | `segmentTable`/`resultTable` (two tables, swapped after each merge), per row a list of runs {s16 x, s16 len, u8 lut} (6 bytes); lut 0x7f = idle | section 8 |
| LUTs | `par+0x2228 + 8*wbf_mode`, 512 KiB each (notes/epdc.md section 2) | full table at +0x40010, partial table at +0x10 |
| frame buffers | 4 x `buf_eink` (909312 bytes) | notes/epdc.md section 1 and section 10 here |

Conversions between the two working buffers (`onyx_epdc_wb_convert` 0xffffff800848d1a0): 8 to 16: `u16 = (b & 0x0f) << 1 | (b & 0xf0) << 2`; 16 to 8: `b = (u >> 1) & 0x0f | (u & 0x3c0) >> 2`. On leaving REAGL (`onyx_epdc_update_wb_sg`) the 16 to 8 conversion is `b = (u >> 1) & 0x0f | (u >> 2) & 0xf0`, except new5 == 29 gives new4 = 15.

## 3. Request entry: SET_EBC_SEND_UPDATE (0x700c)

`epdc_ioctl` 0xffffff8008490df4. The 40-byte struct (NXP `mxcfb_update_data` shape) is {u32 top, left, width, height, waveform_mode, update_mode, update_marker, temp, flags, reserved}. fb0 atomic commits carry the same struct (`onyx_epdc_put_image`, HWC path).

Source selection by flags:

| Flags | Source | Then |
| --- | --- | --- |
| 0x40000 (handwrite) | extbuf, handwrite path (`onyx_rgb888_to_4bit_handwrite_neon`, rect only, into `par+0x120`), marker += 0x3e80000; rect clamped to the screen | returns |
| 0x10000 | no pixels: the whole gray buffer is memset to `clear_color_val` | waits for the marker (`onyx_epdc_fb_wait_update_complete` 0xffffff800848942c, 200 jiffies = 2 s timeout) |
| 0x20000 | extbuf | returns immediately |
| none of these | the last fb0 layer buffer (`onyx_epdc_put_last_image` 0xffffff8008472b78) | returns |

`clear_color_val` is set by 0x700e from a 0xRRGGBB word: `((G * 0x9645 + R * 0x4c8b + B * 0x1d30) >> 16) & 0xf0` replicated to 4 bytes.

Waveform mode 12 (DEEP_GC16) first queues a full-screen clear-colour DU update with flags 0x100000 (`_onyx_epdc_buf_put_queue` 0xffffff800848fe3c), then the request itself as GC16 with update_mode 1 and flag 0x100000.

Quirk: if `par+0x2a30` is armed (set by SET_UPDATE_SCHEME 0x7006 with scheme != 3) and the flags are anything other than exactly 0x10000 or 0x20000 (and not 0x40000), the first such request copies the current fb0 image over the extbuf (`onyx_epdc_ext_buf_sync_with_fb` 0xffffff8008472c14) and disarms the flag. A test tool that sets dither flags right after boot therefore sees SurfaceFlinger's frame, not its own pixels, once.

Observed SEND_UPDATE latency with 0x20000: 26 to 150 ms per call (full-frame conversion from the extbuf).

## 4. Queueing: `__onyx_epdc_buf_put_queue` 0xffffff800848f0f4

In order:

1. Skip (return -1) if not initialised (`par+0x248d`), blanked, `update_disable` set, or `onyx_upd_rect_check` 0xffffff800848f0b0 fails: width or height 0, `left + width > W`, or `top + height > H` (no clipping on this path).
2. If the last waveform was DU, or the last merge was pixel mode (and this is not handwrite), and this request is not DU (logical waveform_mode != 1) and no 0x100000 pre-pass is in progress: if the last waveform was DU, all queued requests not yet merged are dropped (pending ones complete their markers, ones still on the new-update list are only unlinked, so their waiters time out); then the call blocks until every update has finished (`onyx_epdc_fb_flush_updates` 0xffffff8008489158); after a pixel-mode merge the segment table is compacted.
3. With UPD_LIST_SIZE active (0x7016 with 1..10, `par+0x29f0`), an A2 request is dropped unless the running LUT has passed frame 4 and no merge is in progress (A2 throttling for scrolling).
4. The descriptor (144 bytes, mempool of 64) copies the struct: +0x10 rect {top, left, width, height}, +0x20 waveform_mode, +0x24 update_mode, +0x28 marker, +0x2c temp, +0x30 flags.
5. Waveform mode: if REAGL is disabled (`par+0x2a00` == 0) logical 5/6 become 0xff (auto). Otherwise the logical mode is mapped to a wbf mode (`onyx_waveform_mode_transform` 0xffffff8008499da8, `wf_trans_info` row 7, logical 0..8 -> wbf 0, 1, 2, none, 6, 4, 5, 3, 7; logical 9 has no entry); unmapped modes become 0xff. The REAGL flag (+0x68) is set if the wbf mode is GLR16 or GLD16 (`is_regal_waveform_mode` 0xffffff8008499ee4) and `par+0x21ec` and `par+0x6b8 == 1`; then update_mode := 1. Mode 0xff finally becomes wbf 2 (GC16). From here on "mode" means the wbf mode.
6. Gray conversion of the whole frame into a free gray slot (section 5), unless clear-colour; gamma; capture types 0/5.
7. The descriptor is appended to the new-update list, a marker object is added if marker != 0, the slot becomes the latest (`par+0x540`), and `onyx_epdc_submit_upd_work_func` 0xffffff8008488514 is queued. That work moves new requests to the pending list (0x2888), dropping the oldest pending partial request when the list holds `par+0x24a4` (UPD_LIST_SIZE) or more, and wakes `epdc_task`.

## 5. Gray conversion and gamma

`rgb32_to_4bit_32_neon` 0xffffff800849ed00 (the C twin `onyx_rgb888_to_4bit` 0xffffff8008495bf8 is identical). For every pixel of the frame, with u8 bytes b0..b2 of the RGBA word:

    g = ((77 * b0 + 151 * b1 + 28 * b2) >> 8) & mask     (u16 sum, truncating shift)
    mask = 0xff if flags & (0x2000 | 0x4000 | 0x800) else 0xf0

Row stride of the source is the `stride` argument (W); the destination is packed W bytes per row. The NEON loop handles widths that are multiples of 8 only (1448 is). The alpha byte is ignored. `par+0x5a0 + slot` records whether the slot was masked with 0xf0.

Gamma (`onyx_gamma_correction` 0xffffff8008495bb4), when enabled with 0x7015 (table loaded with 0x7014 into `par+0x2ad9`): `g = tab[g]` over the whole frame, after the mask. Without a dither flag nothing masks the result again, so a table with non-zero low nibbles leaks them into the working buffer: the merge then never sees `new == gray` and `wb = wb >> 4 | g` leaves 0xf in the old nibble (verified). SurfaceFlinger does not use the kernel gamma table.

The ggg variant (`ggg32_to_4bit_32_neon` 0xffffff800849ef50, byte 0 AND mask) is only used for the fb-to-extbuf sync.

## 6. Scheduling one update: `onyx_epdc_update_wb_sg` 0xffffff800848d4e4

Called from `epdc_task` 0xffffff800848c6e8 for each message. One call merges one (possibly combined) update.

Selection:

1. Collision list (0x2868): the first entry whose collision masks are all zero is taken; other zero-mask entries are combined into it with `epdc_submit_merge` 0xffffff8008488114 (only if no forced waveform, or same mode).
2. If nothing was taken (or `par+0x2a89`), the pending list (0x2888) is scanned the same way: the first entry is taken, later ones are combined.
3. `epdc_submit_merge(a, b)`: refuses (2, stops scanning) if either has 0x100000, or exactly one has 0x40000, or the flags differ and the rects are not identical; returns 1 (b stays queued) if the rects neither overlap nor touch; otherwise a gets the bounding rect, update_mode 1 if they differ (0 if their REAGL flags differ), mode 2 (GC16) if the modes differ, b's flags if the flags differed, and b is freed with its marker completed.
4. If the taken update came from the pending list and is full-screen with update_mode 1 or a dither flag, the whole collision list is dropped (markers completed).

Per-update decisions, in this order:

| Condition | Effect |
| --- | --- |
| update_mode == 1, not REAGL | rect := full screen; wait-for-idle |
| update_mode == 0 and (mode == INIT or flags & 0x8000 or REAGL) | wait-for-idle |
| last mode GLR16 (wbf 4) and this is not | wait-for-idle |
| last mode DU and this is not | wait-for-idle; force full merge unless flags & 0x80000 |
| last mode A2 and this is not | wait-for-idle; force full merge |
| update_mode differs from the previous update's | wait-for-idle |
| mode == A2 or flags & 0x8000 | update_mode := 1 (after the rect decision above, so an A2 partial keeps its rect) |
| flags & 0x6000 | dither (section 7) into `par+0x570`, then rect := full screen and wait-for-idle |
| no dither flag and the slot was not masked with 0xf0 | AND 0xf0 (`gray_buf_clean_neon` 0xffffff800849f070) |

Wait-for-idle means: if any LUT is active, generate frames and block until all LUTs are free (500 jiffies = 5 s timeout after init, then `onyx_epdc_reset` and the update is replaced by a full-screen GC16). Plain partial updates with the same update_mode as the previous one do not wait and may collide.

The gray source is always the latest converted slot at the time of merging (`par+0x540`), not the slot converted for this request.

REAGL switch: if the update is REAGL and the last mode was not GLR16, the 8-bit working buffer is converted to 16 bits and the direct path is used (`par+0x6bc` = 0); if the last mode was GLR16 and this one is not, the 16-bit buffer is converted back (29 -> 15 rule). Otherwise `par+0x6bc` = 1 (segment path). REAGL updates then go through section 9.

Segment path: unless flags & 0x48000 or mode == A2, `epdc_update_region_cal_block` 0xffffff80084a5158 (section 7.3) may shrink a partial rect or report no change (the update then completes at once). Merge selection:

| Case | Merge |
| --- | --- |
| update_mode == 1, or forced full (after DU/A2) | `mergeWbBySgFullUpdate_4bit` 0xffffff80084a2e64 |
| partial, flags & 0x40000 or 0x80000, or flags == 0 and mode == DU | `mergeWbBySgPartUpdatePixel_4bit` 0xffffff80084a23bc (source `par+0x120` for handwrite) |
| other partial | `mergeWbBySgPartUpdateBlock_4bit` 0xffffff80084a16ec |

The LUT id is the lowest free one (`epdc_get_free_lut` 0xffffff800848bbc4, 127 slots; if none, wait up to 5 s). If the merge claimed pixels, a LUT descriptor is activated with the (possibly shrunk) rect, marker, wbf mode, update_mode, frame counter 0 and frame count = frames of the mode at the current temperature (`onyx_get_waveform` 0xffffff800849c33c). A2 substitution happens here: if the mode is A2 and the previous update's mode was not A2, the LUT is built from logical 9 if the file has it, else DU (this file: DU, 22 frames instead of 10; verified).

Collisions: if the merge hit busy runs, the update is re-queued on the collision list with its (shrunk) rect and a mask of the LUTs it collided with (restricted to active ones). Each freed LUT clears its bit (`_onyx_epdc_produce_wf_sg` 0xffffff800848bc24); when the mask is zero the update is taken again: region calculation runs again on the latest gray, so only the pixels that still differ are merged (verified: U2 rect (650,700,200,100) collided on its overlap with U1, got LUT 1 for the rest, and after U1 finished was resubmitted as (650,700,100,50) with a new LUT).

Markers: a marker completes when its object is removed: when the first LUT carrying that marker finishes, when its update is combined into another, dropped, or found to have no change. A resubmitted remainder carries the same marker, so a waiter is released when the first part finishes, while the remainder is still being driven (observed).

Temperature: only with `temp_deteck_enable` (`par+0x248a`, off here) is the temperature re-read (every `par+0x60` s) and the waveform set changed, and only when no LUT is active. Otherwise 24 C from `onyx_epdc_draw_mode0`. `upd.temp` is never read.

## 7. Dithering and region calculation

### 7.1 Y1 and Y4 (`onyx_dithering_processing` 0xffffff800848b4ac)

Selected by flags: 0x2000 -> Y1 (`do_dithering_processing_Y1_v1_0` 0xffffff800849a07c), else 0x4000 -> Y4 (`do_dithering_processing_Y4_v1_0` 0xffffff800849a57c), else 0x800 -> flyd; the caller only runs it when flags & 0x6000, so flyd is never used. Input is the 8-bit gray (mask 0xff) of the whole frame, W x H, stride W, raster order (rows top to bottom, left to right). The error buffer (`err_dist`, 3 rows of W+3 ints, row r uses row r % 3, column c at index c+1) is allocated zeroed once and memset to 0 at the start of every update, so nothing persists between updates.

For pixel p at (r, c), `cur = err[r % 3]`, `nxt = err[(r+1) % 3]`, `nx2 = err[(r+2) % 3]`, k = c + 1:

    Y1: v = p + cur[k]
        v > 127: out = 0xf0, e = (v - 255) >> 3     else: out = 0, e = v >> 3
    Y4: v = clamp(p + cur[k], 0, 255); out = v & 0xf0; e = (p - out) >> 3
    cur[k+2] += e; nxt[k+1] += e; cur[k+1] += e; nxt[k-1] += e; nxt[k] += e; nx2[k] = e

`>>` is an arithmetic shift (floor). So both spread e to (c+1, r), (c+2, r), (c-1, r+1), (c, r+1), (c+1, r+1), (c, r+2) (Atkinson, 6/8 of the error); the store to row r+2 overwrites that row's stale data. Error pushed outside columns 0..W-1 is lost. Y1 outputs 0x00/0xf0 (error against 255, output 0xf0). Y4 computes the error from the original pixel p, not from the error-corrected value v, so errors do not accumulate beyond one step. Output is then ANDed with 0xf0 (no-op).

### 7.2 flyd (`do_dithering_processing_flyd` 0xffffff800849a688, unreachable)

In place on bytes, raster order: `q = p & 0xf0`; if p >= 0x80 then out 0xf0, e = q - 0xf0, else out 0, e = q; if c != 0, c != W-1 and r != H-1: bytes (c+1, r) += (7e) >> 4, (c+1, r+1) += e >> 4, (c, r+1) += (5e) >> 4, (c-1, r+1) += (3e) >> 4, all wrapping mod 256.

### 7.3 Region calculation (`epdc_update_region_cal_block_4bit` 0xffffff80084a49fc)

Partial updates only; "changed" means `(wb ^ gray) & 0xf0 != 0` (gray against the new nibble). Rect (t, l, w, h), b = t+h-1, r = l+w-1.

1. If the top row, bottom row, left column and right column of the rect each contain a changed pixel, the rect is kept.
2. Otherwise 8-pixel blocks (u64 at x = 8j) are scanned for j in [l >> 3, r >> 3] on rows t..b: first/last changed row, lowest/highest changed block. No change: the update completes without drawing.
3. Left edge = first changed x in the lowest block, right edge = last changed x in the highest block, over the changed rows.

Because whole blocks are scanned, the result can extend up to 7 pixels outside the request on either side, and the merge then picks up extbuf pixels there (verified: request (100,103,50,40) became (105,97,59,26); request (300,203,60,30) became (305,201,61,20)).

## 8. Segment table and merges

Initially every row is one idle run [0, W). Runs are split by merges; when a LUT finishes its runs become idle and adjacent idle runs are joined (`cleanSegmentTable` 0xffffff80084a1494). Runs of the same busy LUT are not joined. The pixel update of a claimed pixel or block is always `wb = (wb >> 4 & 0x0f) | gray` (old := current new, new := gray). Pixels not claimed keep their working-buffer value. Busy runs are never modified; any busy run the merge touches sets the collision bit of its LUT.

Block merge (default partial): the column range is aligned out to [floor(l/8)*8, ceil((l+w)/8)*8). In each row of the rect, every 8-pixel block of an idle run inside that range whose 8 new nibbles differ from gray in any pixel is claimed as a whole (unchanged pixels of the block become new == old, which the partial LUT does not drive). Idle runs shorter than 8 pixels, and busy runs shorter than 8, are skipped without effect. Block positions are counted from the run start, so they are only 8-aligned while all runs are (pixel merges can break this; `tools/epd_ref.py` follows the code literally).

Pixel merge: as block merge but per pixel over exactly the (shrunk) rect columns; only changed pixels are claimed.

Full merge: in each row of the rect, every idle run that overlaps the rect columns is claimed entirely, including its pixels outside the rect, and all its 8-pixel blocks are updated, changed or not. For a full-screen rect that is every idle pixel. For an A2 partial update the idle runs are usually whole rows, so the update covers the full width of its rows (verified: an A2 rect (500,500,16,8) rewrote rows 500..507 over their whole width).

## 9. REAGL (GLR16, GLD16) path

Entry conditions and conversions: section 6. REAGL updates are always update_mode 1 but keep their rect, always wait for idle, and never go through region calculation or the segment table.

1. AA (`onyx_do_aa_processing_v2` 0xffffff80084986f8, selected because `par+0x258c` = 0; confirmed by the printk "AA V2 algorithm" on every GLR16 update), on the 16-bit buffer before the merge, i.e. on the currently displayed levels: inside the rect (rect width and height >= 2), every pixel whose new5 is 30 (white) and that has an 8-neighbour inside the rect with new5 < 29 gets new5 = 31. The result does not depend on the scan order.
2. Direct merge (`_epdc_update_wb_direct` 0xffffff800848d2c8, `par+0x6b8` = 1): every pixel of the rect, changed or not: `u = (u >> 5 & 0x1f) | (gray & 0xf8) << 2` (old5 := new5, possibly 31; new5 := 2 * gray4).
3. Frames (`onyx_get_waveform_one_frame_direct` 0xffffff80084a48dc, `onyx_get_waveform_one_frame_rect_8bit` 0xffffff8008494000): only the first LUT in the list, only its rect; the code of pixel u is `m[f][u]` with m the decoded 32x32 wbf frame matrix of the mode (index new5 * 32 + old5); if the update's flags are 0 the diagonal is zeroed first (`onyx_get_waveform_part` 0xffffff800849c0ac). (Assumes `par+0x7d8` != 1, else a 4-bit variant; inferred.)
4. `onyx_convert_waveform_data_pvi` 0xffffff800849bfe4 patched GLR16 and GLD16 at load: m[30*32+31] := m[31*32+31] and m[30*32+29] := m[29*32+29]. In this file wbf[30][30] is all zero for GLR16/GLD16 and wbf[31][31] drives in 17 of 38 frames, so a white pixel next to a dark one that stays white gets that 17-frame cleaning pulse; other white-to-white pixels are not driven.

`onyx_do_aa_processing_v3` 0xffffff8008498cb4 (used when `par+0x258c` != 0) is order-dependent: row-major; if new5(P) < 29 every neighbour with new5 30 gets +1; else if new5(P) == 30 and gray(P) >> 4 == 15 and a neighbour N has new5 30 and gray(N) < 0xe8, P gets +1. It reads gray with a stride of (rect width + 7) & ~7 from (top * stride + left), which is only right for full-width rects. Implemented as `aa_v3` in `tools/epd_ref.py`, not verified.

## 10. Frame generation

`epdc_task` powers up the PMIC if needed, produces frames ahead into the 4 buffers (`onyx_epdc_produce_wf_segment` 0xffffff800848c290 -> `_onyx_epdc_produce_wf_sg`), and hands them to the MDP one per frame-done interrupt. For the segment path, `onyx_get_waveform_one_frame_segment_8bit` 0xffffff80084a436c:

- The first active LUT slot (lowest id) decides the whole frame: if its update_mode is 1, every pixel of the screen gets `full[f][wb]` of that LUT (f = its frame counter), ignoring the segment table; else each busy run gets `partial[f_run][wb]` of its own LUT at that LUT's frame counter, and idle pixels get 0. Because full updates wait for idle, a full LUT is normally alone.
- `full[f][(n << 4) | o] = wbf[f][2n * 32 + 2o]`; `partial` is the same with n == o forced to 0 (`onyx_get_waveform_allframes_4bit` 0xffffff800849c190). GC16 at 24 C has 498 non-zero diagonal entries, so the distinction matters (verified: captured partial GC16 frames had 0 on unchanged pixels of claimed blocks).
- Pixel x of working-buffer row y goes to frame word `2925 + 28 + y * 417 + x / 4`, bits `(3 - x % 4) * 2` of the data byte (`par+0xf0` = 0: no row reversal).
- After all LUTs advanced one frame, runs of LUTs that reached their frame count become idle, the table is cleaned, and the LUTs are freed (collision masks updated, markers completed).
- Byte swap: with panel_width 8 (`CONFIG_ONYX_EPDC_PANEL_DATA_CTRL_END_SWAP`) `_onyx_epdc_produce_wf_sg` swaps the two bytes of every 16-bit word of the whole frame after writing the drive codes. The template has the control signals in the high byte and the data is written into the low byte, so the buffer handed to the MDP has control in the low byte and data in the high byte, the layout mainline uses. Captured stock frames: idle word 0x003c, data-clock word 0x0034, 0x5534 = four pixels driven with code 1 (verified against the `ebc_set_timing_buf` template for all control bytes of 458 rows).

Frame production runs at about 10 to 11 ms per frame measured from LUT activation to LUT free (it runs up to 4 frames ahead of the scanout).

## 11. Power down and timeouts

When a frame session ends and all lists are empty, `epdc_task` queues the power-down work after `par+0x2390` ms (500; `onyx_epdc_powerdown` 0xffffff8008487c38, sequence in notes/epdc.md section 3). 0x7011 sets the delay, 0x7012 reads it, and 0x7016 (UPD_LIST_SIZE) with 1..10 sets it to -1 (never power down) until 0x7016 is called with another value, which restores the saved delay. Timeouts: marker wait 2 s, wait for a free LUT or for idle 5 s (after init), PMIC watchdog timer 900 s.

## 12. Capture interface (used for verification)

"Capture all" (0x7118 start with {u32 type mask, u32 count[7], u32 saved[7]}, 0x711a read config, 0x711b name {in u32 type; out u32 at +4 = marker or counter, u64 at +8 = time}, 0x711c buffer {in u32 type at offset 0; out data}, 0x7119 stop, 0x711d free), ring per type:

| Type | Content | Size read | Saved by |
| --- | --- | --- | --- |
| 0 | gray slot after conversion and gamma (before dither), name = marker | W*H | `__onyx_epdc_buf_put_queue` (not for 0x40000) |
| 1 | 16-bit working buffer after each segment-path merge that claimed pixels, name = merge counter `par+0x29ec` | W*H*2 | `onyx_epdc_update_wb_sg` |
| 5 | extbuf converted by the fb sync | W*H | `_onyx_epdc_extbuf_convert_gray` |
| 6 | gray fed to the segment merge (after dither), name = merge counter | first W*H/4 bytes (268 rows) | `capture_descp_bak_save` 0xffffff800848d3b8 |
| 2, 3, 4 | unused | | |

Type 1 is produced by converting the 8-bit buffer into the 16-bit one (`onyx_epdc_wb_convert(par, 1)`) and copying that, so while it is enabled a REAGL update's 16-bit state is overwritten by stale 8-bit data (and the frames are generated from it). Keep type 1 off during REAGL updates.

Legacy capture (0x7018 start {u32 type}, 0x7019 wait and get name, 0x701a read, 0x701b stop), one type at a time: 0 gray, 1 16-bit working buffer, 2 scanned-out frames (77 buffers, first W*H/4 = 388072 bytes of each frame = DSI rows 0..465, panel rows 0..457, name = frame index in the session `par+0x221a`, copied in `__onyx_refresh_waveform_one_frame` 0xffffff800848b36c). 0x701a always copies W*H*2 bytes (W*H for type 0), which overruns the 388072-byte vmalloc buffer for type 2; `ebctest fget` places the user buffer so that the copy faults on the user side after 388096 bytes (the source is page aligned and the copy loop reads at most 128 bytes ahead, the buffer is 95 pages). The frame capture is switched off at the next wake of `epdc_task`, so start it right after submitting the update. 0x7019 returns 0 with a stale name when interrupted by a signal.

`/sys/devices/sepdc/debug_level` enables printk groups: 0x10 LUT activation (rect after shrinking, wbf mode, update_mode, frame count), 0x8 collisions and masks, 0x4 timing of `update_wb_sg`, 0x800 waits.

## 13. Verification

Tools: `stock/ebctest/ebctest.c` (commands chained with ","), `stock/ebctest/patterns.py` (test images), `stock/ebctest/run_tests.sh OUTDIR build dither merge collision reagl frames` (runs everything with SurfaceFlinger stopped and checks it with `check_dither.py`, `check_merge.py`, `check_reagl.py`, `check_frames.py`), `tools/epd_ref.py` (model). Results (all on the full 1448x1072 frame unless noted):

| Test | Checked | Result |
| --- | --- | --- |
| gray, mask 0xf0 | random RGBA noise, capture 0 | bit-exact |
| gray, mask 0xff; gamma (inverting table) with and without Y4 | ramp + RGB noise, capture 0 | bit-exact |
| Y1, Y4, gamma + Y4 | capture 6 (268 rows) and new nibble of capture 1 | bit-exact |
| GC16 partial, block merge + region shrink | capture 1 vs `region_cal` + `merge_block` | bit-exact |
| DU partial with 0x80000, pixel merge | capture 1 | bit-exact |
| A2 partial twice (full merge; first driven as DU 22 frames, second A2 10 frames per dmesg) | capture 1 | bit-exact |
| collision of two overlapping GC16 partials and resubmission | capture 1 after each merge, dmesg masks and rects | bit-exact, rects match |
| GLR16 partial: direct merge and exit conversion | capture 1 of the next GC16 partial | bit-exact |
| scanout frames of a GC16 partial (38 frames) and a DU partial (22 frames), random 4-bit levels | legacy capture 2 vs wbf LUTs | bit-exact drive codes and control bytes (458 rows) |

Not verified on device: AA v2 marks (invisible through the captures: they only affect old5, which the exit conversion folds, and capture type 1 destroys the REAGL state), AA v3 and flyd (unused), combining of several pending updates, frames of full updates beyond row 457, the pixel merge next to busy runs, temperature changes, handwrite (0x40000) and CFA paths.
