# E-ink library and hardware demo (Rust)

`userspace/` is a Cargo workspace: `epd`, the e-ink display library (the Stage 1 engine of `notes/epd-driver-design.md`, in Rust instead of C), and `hwdemo`, a test app that draws with touch and runs Wi-Fi and Bluetooth scans. The library only depends on `libc`; the demo adds `rustybuzz` and `ab_glyph` for text.

## Build and run

- Toolchain in the `crema-build` machine: rustup in `~/.cargo` with the `aarch64-unknown-linux-musl` target, so the binary is static.
- `build.sh` builds `hwdemo` into the initramfs (`/bin/hwdemo`) and copies the waveform file to `/lib/firmware/eink_waveform.wbf` (from `work/fs/system/waveform/`, not redistributable).
- By hand: `orb -m crema-build sh -c 'cd userspace && CARGO_TARGET_DIR=$HOME/crema-target ~/.cargo/bin/cargo build --release --target aarch64-unknown-linux-musl'`, then `tools/push` the binary (and the `.wbf` if the initramfs lacks it) and run `hwdemo [--wbf <file>] [--selftest]`. Tests: `cargo test --release` in the same machine (they compare with `work/mainline/template.bin` and the `tools/wbf_export.py` LUTs).
- One `Display` per panel: a second `Display::open` (same or another process, or `epdtest`) fails with `EBUSY` when it requests GPIO 43 and 53, and the first keeps running (tested). It only fails there because the GPIO request comes before the modeset; without it, the second would pulse GPIO 53 (the software TE) before failing at `SETCRTC` (DRM master only). SIGINT/SIGTERM finish the running waveforms and power the panel down.

## Library

- API: `Display::open(wbf, temperature)`, `update(image, rect, waveform, Partial | Full)` with an 8-bit gray portrait image of 1072x1448 (0 black), `wait_idle()`, `power_down()` (show everything queued, then power the panel off at once, for system suspend). Waveforms are the file's modes (INIT, DU, GC16, GL16, GLR16, GLD16, A2, DU4). Gray to level is `g >> 4`, like stock without dithering.
- `wbf.rs`: port of `tools/wbf_parse.py` (mode version 0x19 only); LUTs identical to `wbf_export.py`.
- `panel.rs`: the control template (transcription of `ebc_set_timing_buf`, identical to `template.bin` after the byte swap) and geometry (portrait (x, y) is panel row 1071 - x, column y).
- `drm.rs`, `hw.rs`: raw ioctls for DRM dumb buffers, modeset and page flips, GPIO v2 lines 43 and 53, the TC358762 SYSPMCTRL write over i2c-2, the PINGPONG line counter through `/dev/mem`, and the TPS65185 `regulator-output` nodes, all as in `epdtest`.
- `engine.rs`: per pixel a working byte `new << 4 | old` and a slot (0 idle, up to 255 running waveforms with their own frame counters). Partial updates claim the idle pixels that change and start at once; all partial requests of one waveform that arrive within a frame share a slot. Full updates wait until nothing runs, and everything queued behind them waits too. A pixel mid-waveform finishes; a request that found such pixels with another target stays queued and claims them after a slot finishes. Each frame is rendered over the active area plus what the buffer held before, so drive codes are cleared with idle frames.
- `display.rs`: a frame thread owns everything. Per frame: page flip, wait until the line counter leaves 1083 (kickoff reached the MDP), pace to the file's 85 Hz, raise GPIO 53, render the next frame into the other buffer, wait for the flip event, lower GPIO 53. GPIO 43 stays high while the panel is powered. Power up before the first frame (bridge sleep, PMIC on, bridge wake, 30 ms; 77 to 86 ms in total), down 500 ms after the last frame; also on drop and on panic unwinding.

## Measurements (2026-09-30)

- Full-screen GC16 frame render: 9.2 to 9.5 ms on one core (budget 11.76 ms at 85 Hz). Steady full-screen frames take 12.4 ms (about 81 Hz; epdtest 82 Hz): the transfer plus flip event take 11.9 ms after TE, the kickoff 0.3 ms.
- Rendering on 2 or 4 threads cuts the render to 6.2 or 5.5 ms but slows the frames (TE to flip event 12.1 and 12.4 ms), so it stays single-threaded.
- A SCHED_FIFO frame thread delayed kickoffs by up to 1 ms (its busy-wait competes with msm's commit worker), so it runs at normal priority.
- Claiming or releasing a full-screen update takes about 24 ms once per update (a gap between two updates, or a late frame for updates running beside it).
- Startup (INIT 79 frames and GC16 38 frames at the TPS65185's 30 C): 119 frames in 1.49 s.

## hwdemo

- Pages behind a tab bar: Sketch (up to ten fingers at once, three pen sizes, eraser, Clear flashes the paper), Gallery (a ray-traced scene rendered on all cores in about 0.6 s, Floyd-Steinberg dithered to 16 levels, tap to orbit; the gray ramp; type samples), Life (Game of Life on a 63x71 grid, one A2 update per changed grid row every 150 ms; cells can be drawn with a finger) and System (display, battery, frontlight sliders, Wi-Fi networks to connect to, Bluetooth scan).
- Text: Inter Medium and SemiBold (SIL Open Font License, `hwdemo/fonts/`), shaped with rustybuzz so the font's GPOS kerning applies, rasterized with ab_glyph at quarter-pixel positions, edge coverage raised to the power 0.8 so antialiased strokes do not look pale. Layout is on 8 px steps with 56 px rows; text is centered in its row by the font's cap height.
- Refresh rules: DU and A2 only for areas whose changed pixels are black or white (strokes, cells, sliders); GL16 for text, GC16 for images, a full GC16 flash on page changes. Buttons give feedback with DU on a thresholded copy, and GC16 redraws their antialiased edges 100 ms later (both in one intake would give DU the gray targets).
- Touch: multi-touch protocol B slots (`ABS_MT_SLOT`, `ABS_MT_TRACKING_ID`, positions) of the FT5436, scaled from 1448x1072 to portrait.
- Wi-Fi: opening System scans (`wifi-up` if `wlan0` is missing, then `iw dev wlan0 scan`; SSIDs unescaped from iw's `\xNN`, secured if the BSS has RSN, WPA or the Privacy capability, one entry per SSID). Tapping a secured network opens a password keyboard; connecting writes `/tmp/hwdemo-wpa.conf` (hex SSID, WPA-PSK/SAE or open), starts `wpa_supplicant`, waits for `wpa_state=COMPLETED` (a wrong password shows as `WRONG_KEY` in `/tmp/hwdemo-wpa.log`) and runs `udhcpc`. Not tested with a password yet.
- Bluetooth: `hci_uart`, then `btmgmt le on`, `power on`, `find` for 12 s. btmgmt (bluez 5.85 bt_shell) does nothing when stdin is at EOF, so it runs with a stdin pipe held open and its own `--timeout`; discovery without `le on` fails with status 0x0b (Rejected).
- Wi-Fi status row has Disconnect (stops `wpa_supplicant` and `udhcpc`, flushes the address). The Internet and Weather rows (tap to test; also run after connecting) prove the connection over plain HTTP/1.0 without TLS: `http://ip-api.com/json/` for the public address, ISP, city and UTC offset, `http://wttr.in/<lat>,<lon>?format=...` for the weather, then SNTP to pool.ntp.org sets the system clock (busybox has no ntpd) and the top bar shows local time. Tested: 426 ms to ip-api.com, clock set from 1970. Connecting with a password through the keyboard worked (tested by hand).
- Sleep: the power key or closing the cover (SW_LID) sleeps, on battery also 5 minutes without input (stock does not sleep on USB power either). The demo saves the frontlight and turns it off, draws a sleep screen (the last ray-traced picture and a wake hint), calls `Display::power_down`, and writes `mem` to `/sys/power/state` (s2idle). After waking it restores the frontlight and redraws the page; power key events within 1.5 s of waking are the wake press and are ignored. Tested with an RTC alarm: woke after 14 s for a 15 s alarm (wakeup IRQ 105), msm re-ran the panel's prepare on resume (`TC358762 initialized`), the page redrew, and Wi-Fi stayed associated (WoWLAN) with the internet reachable. The demo creates `/tmp/no-usb-reboot` so init does not reboot to stock when used without USB. The power key works too: four sleeps of 10 s to 2 h 15 min, each woken by it (wakeup IRQ 109, `pm8941_pwrkey`), 6 suspends and no failures in `/sys/power/suspend_stats`. The cover path is not tested (no magnet).
- `--selftest` tours every page with synthetic touches; SIGUSR1 writes the screen in the panel's 16 levels to `/tmp/hwdemo.pgm` (fetch it with busybox `httpd -p 8080 -h /tmp`); SIGUSR2 sleeps (arm `/sys/class/rtc/rtc0/wakealarm` first to wake without the power key).

## Open

- Visual check by eye of the demo screen, and touch orientation with a finger (only synthetic touches were tested so far).
- Render speed: a NEON or table-driven inner loop (4 pixels to one data byte), a faster full-screen claim and release; CPU clocks (Gold cores at 600 MHz).
- The daemon (epdd) around the library, the client protocol and suspend (`notes/epd-driver-design.md` Stage 1), temperature re-reads, periodic GC16 cleanup, dithering, REAGL.
