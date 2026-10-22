# E-ink display: mainline kernel design (P13)

Kernel design for the EPD path: the kernel owns frame timing, the bridge, the
GPIOs and panel power safety; userspace (epdd, `userspace/epd`) only renders
raw waveform frames and page-flips. Waveform policy stays in userspace, which
is where DRM maintainers want it (`notes/epd-driver-design.md` 2.8,
`notes/epd-ecosystem.md` 5). Builds on `notes/epdc.md`, `notes/display-bringup.md`
and `notes/epd-library.md`. Kernel citations are file:line in the sdm660-mainline
tree `qcom-sdm660-7.2.y` (Linux 7.2.3, `~/linux` in the `crema-build` machine).

## 1. Workarounds to remove

| Id | Today (userspace) | Stock equivalent |
| --- | --- | --- |
| W1 | GPIO 53 raised per frame as a software TE into GPIO 59, after polling the PINGPONG line counter through `/dev/mem` (`hw.rs` LineCounter, `display.rs` flip) | `mdss_mdp_cmd_kickoff_epdc` raises it inside the MDP driver |
| W2 | GPIO 43 (TC358762 MD mode pin) held from userspace while powered (`hw.rs` FrameGpio) | `tc358762_output_enable` in the kernel |
| W3 | TPS65185 rails switched via `regulator-output` sysfs (`hw.rs` pmic_on/pmic_off); a killed process leaves +/-15 V and VCOM on | `epdc_task` powers up, powers down 500 ms after the last frame |
| W4 | TC358762 SYSPMCTRL (0x47c) written over i2c-dev (`hw.rs` bridge_sleep) | `tc358762_sleep` in the kernel |

Also DT crutches: `vreg_l11a_1p8` and the fixed regulators are `regulator-always-on`
until drivers consume them, and `panel-onyx-epd` leaves `output-gpios` to userspace.

## 2. Findings in the mainline tree

### 2.1 Which display driver

The DT compatible is `qcom,sdm630-mdp5` (`sdm630.dtsi:1649`) but this tree binds
it to the DPU driver: `dpu_kms.c:1495` (`{ .compatible = "qcom,sdm630-mdp5",
.data = &dpu_sdm630_cfg }`), catalog `catalog/dpu_3_2_sdm660.h` /
`dpu_3_3_sdm630.h`. So everything below is DPU 3.x, not mdp5.

### 2.2 TE, tear check, vsync sources

- Tear check lives in the PINGPONG block on DPU 3.x. The sdm660 catalog gives
  each pingpong `intr_rdptr` and the sdm845 sblk (`dpu_3_2_sdm660.h:134`); the
  INTF tear check (`has_intf_te`) only exists when the INTF has
  `intr_tear_rd_ptr` (`dpu_encoder_phys_cmd.c:771`), i.e. DPU >= 5.0. Our
  userspace PP line counter at 0xc971000+0x2c is `PP_LINE_COUNT` of pingpong_0
  (DPU base 0xc901000 + 0x70000; `dpu_hw_pingpong.c:27`), which the kernel
  already reads via `dpu_hw_pp_get_line_count` (`dpu_hw_pingpong.c:191`).
- Vsync source: `qcom,te-source` on the DSI output endpoint
  (`dsi_host.c:1945`, binding `dsi-controller-main.yaml:184`; enum
  mdp_vsync_p/s/e, timer0..timer4, default mdp_vsync_p). `dpu_kms.c:542`
  maps the string to `DPU_VSYNC_SOURCE_GPIO_0..2` (the three TE pads) or
  `DPU_VSYNC_SOURCE_WD_TIMER_0..4` (`dpu_hw_mdss.h:61`). On DPU < 5
  `dpu_hw_setup_vsync_sel` (`dpu_hw_top.c:162`, selected at
  `dpu_hw_top.c:266`) writes the per-pingpong field in `MDP_VSYNC_SEL` and
  programs the watchdog timer (`dpu_hw_setup_wd_timer`, `dpu_hw_top.c:105`)
  from `vsync_cfg.frame_rate = drm_mode_vrefresh(adjusted_mode)`
  (`dpu_encoder.c:789`): the timer rate always follows the mode, there is no
  independent control.
- Tear check config (`dpu_encoder_phys_cmd_tearcheck_config`,
  `dpu_encoder_phys_cmd.c:342`): `hw_vsync_mode = 1`, `sync_cfg_height =
  2 * vtotal` ("if we lose a TE event ... we won't stall immediately", the
  33 ms self-start we measured), `vsync_count = vsync_clk / (vtotal *
  vrefresh)`, thresholds 4/4 (`dpu_encoder_phys_cmd.c:39`). Written by
  `dpu_hw_pp_enable_te` (`dpu_hw_pingpong.c:79`): `PP_SYNC_CONFIG_VSYNC`
  BIT(19) vsync counter, BIT(20) hw vsync, then `PP_TEAR_CHECK_EN = 1`.
- Bypass: `PP_TEAR_CHECK_EN = 0` makes the kickoff transfer immediately; the
  driver's own comment says "around 14 ms to complete a kickoff cycle if te
  disabled" (`dpu_encoder_phys_cmd.c:374`). `disable_tearcheck`
  (`dpu_hw_pp_disable_te`, assigned at `dpu_hw_pingpong.c:316`) is only
  called at encoder disable; there is no runtime or DT knob to run command
  mode without tear check. `connect_external_te` toggles only BIT(20) and is
  used around idle power collapse (`dpu_encoder_phys_cmd.c:491`).
- Autorefresh: `PP_AUTOREFRESH_CONFIG = BIT(31) | frame_count` re-kicks the
  same buffer every N TE ticks (`dpu_hw_pp_setup_autorefresh_config`,
  `dpu_hw_pingpong.c:110`). Upstream only ever disables it, to clean up
  bootloader splash state (`dpu_hw_pp_disable_autorefresh`,
  `dpu_hw_pingpong.c:230`). Useless for the EPD: every frame is a new buffer.
- Event plumbing, relevant to a TE-less mode: frame done is the PP_DONE irq
  (`dpu_encoder_phys_cmd_pp_tx_done_irq`, `dpu_encoder_phys_cmd.c:87`), page
  flip events are sent from the commit path (`_dpu_crtc_complete_flip` via
  `dpu_crtc_complete_commit`, `dpu_crtc.c:593,758`). Only vblank
  (`dpu_encoder_phys_cmd_te_rd_ptr_irq`, `dpu_encoder_phys_cmd.c:115`) comes
  from the tear-check rd_ptr counter. So with tear check off, flips and
  frame-done still work; vblank waits would not.
- Pins: TLMM GPIO 53 has only `phase_flag6` and `qdss_cti1_a` as alternate
  functions (`pinctrl-sdm660.c:1330`), no gp clock, PWM or vsync: nothing can
  generate the TE edge on the loop in hardware. GPIO 59 has `mdp_vsync` and
  `gcc_gp3` (`pinctrl-sdm660.c:1336`), but the GP clocks are 8-bit MND RCGs
  from 19.2 MHz (`gcc-sdm660.c`), minimum about 5 kHz, far above 85 Hz.
- Panels without a TE line upstream: exactly the `timer0..4` values of
  `qcom,te-source`; shipping DTs otherwise use the TE pads
  (`sdm845-google-blueline.dts:60`).

TE options, with the E2 measurements (`notes/display-bringup.md`):

| Option | Rate | Kernel change | Notes |
| --- | --- | --- | --- |
| (A) timer0 | 79 Hz max (vtotal 1250), a few missed ticks; 85 Hz ticks need pclk 47.5 MHz which overruns the bridge line buffer | none (DT only) | works today; below the waveform's 85 Hz, so slightly lower gray accuracy |
| (B) tear check bypass, new `qcom,te-source = "none"` | 85 Hz paced by the daemon's commits (back to back is 87.5 Hz) | small DPU patch: skip `tearcheck_config` and `update_vsync_source`, leave `PP_TEAR_CHECK_EN` 0 | transfer starts at CTL_START ("14 ms if te disabled" comment); needs E7 on the device |
| (C) kernel raises GPIO 53 after `trigger_start` | 85 Hz | hook in `dpu_encoder_kickoff`, panel GPIO callback | what stock does, but no upstream shape for a per-kickoff panel callback: downstream only |
| (D) today: userspace GPIO 53 + `/dev/mem` | 85 Hz | n/a | never upstreamable |

(B) is the design choice: it deletes GPIO 53, GPIO 59, the board loop
dependence and the line-counter poll, and "this board has no TE wire,
userspace paces frames" is a sellable, generic semantic for the existing
binding enum. (A) is the zero-patch fallback.

### 2.3 TC358762 bridge (GPIO 43, sleep register)

Mainline `drivers/gpu/drm/bridge/tc358762.c` (332 lines): a DSI-attached
bridge, registers written over DSI generic writes (`tc358762_write`,
`tc358762.c:89`), video mode only (`MIPI_DSI_MODE_VIDEO |
..._SYNC_PULSE`, `tc358762.c:283`), 1 lane forced ("TODO: Find out how to
get dual-lane mode working", `tc358762.c:281`), RGB888, one `vddc` supply and
an optional reset GPIO, bridge type DPI. What our chip use needs on top
(details in `notes/epdc.md` 4): I2C register access and the 0x4a0 == 0x6200 ID
check, 2 lanes, RGB565 input, DSI command mode (DBI) input (APLCTRL, RDPKTLN,
MEMWRCMD 0x3c, DBIBCTRL), SYSPLL1/3, SPITCR, GPIOC/GPIOO, SYSPMCTRL
sleep/wake, CLRSIPOCOUNT 0x21 / LPTXTIMECNT 7 for our DSI rate, and the power
tree (vdd1v8 + vddio supplies, 1.2 V enable GPIO 45, oscillator enable GPIO
55, reset GPIO 42, MD mode GPIO 43).

Precedents in the same directory: `chipone-icn6211.c` supports both I2C and
DSI control in one driver (`icn6211.c:568`), and eight bridges are
I2C-attached but register their own `mipi_dsi_device` on the host
(`devm_mipi_dsi_device_register_full` in lt8912b, lt9211, lt9611, lt9611uxc,
ps8640, tc358767, tc358775). So the clean shape is: TC358762 as an I2C device
with an input port to the DSI host and an output port to a panel, registering
its DSI device itself; I2C is also what the hardware wants (the datasheet
forbids DSI packets during I2C access, and sleep/wake happens while the link
is down).

GPIO 43 is the chip's MD0 mode-select pin (DPI vs DBI, datasheet in
`work/tc358762xbg-datasheet.pdf`); E1 showed it can be raised once per update,
so it maps to `atomic_enable`/`atomic_disable` (a `toshiba,dbi-mode-gpios` or
similar bridge property), and SYSPMCTRL sleep to
`atomic_post_disable`/`atomic_pre_enable`. Both workarounds (W2, W4)
disappear into the bridge driver, tied to the pipe's enable state.

### 2.4 Panel power ownership

- The mainline TPS65185 driver (`drivers/regulator/tps65185.c`, binding
  `ti,tps65185.yaml`) provides `v3p3`, `vposneg` (waits for power good) and
  `vcom` regulators plus a hwmon temperature sensor with
  `HWMON_C_REGISTER_TZ` (`tps65185.c:55,427`). E4 verified it on this board
  (53 ms power-up, VCOM from EEPROM, hwmon). A kernel consumer replaces the
  `regulator-output` nodes: the raw panel driver takes the three supplies and
  sequences them in `prepare` (v3p3, 3 ms, vposneg, vcom; stock order) and
  releases them in `unprepare`. A killed daemon can then never leave the
  rails on: only the kernel switches them.
- Rails off whenever no frames: the self-refresh helper is already wired into
  DPU. `dpu_crtc_init` calls `drm_self_refresh_helper_init`
  (`dpu_crtc.c:1932`), and the CRTC enable/disable paths handle
  `self_refresh_active` (`dpu_crtc.c:1207,1232,1298`); today only the eDP
  connector sets `self_refresh_aware` (for PSR, `dp_drm.c:82`). The helper
  disables the pipe after an idle delay of 2 x (average entry + exit time),
  EWMA seeded at 200 ms each (`drm_self_refresh_helper.c:55,218`), so with
  our measured 80-115 ms power-up it converges near stock's 500 ms
  power-down delay. For a panel that keeps its image without power,
  "self refresh" is literally true, and this is what Maxime Ripard suggested
  for EPDs ("power the EPD like panel self refresh",
  `notes/epd-driver-design.md` 2.8). During SR entry the pipe fully disables
  (allowed per the helper doc, `drm_self_refresh_helper.c:41`), running the
  panel `unprepare` (rails off, bridge sleep); the daemon's next flip exits
  SR automatically. Missing piece: the DSI connector (created through
  drm_bridge_connector) has no way to declare `self_refresh_aware`; a small
  core or msm patch must set it from the panel/bridge.
- DRM master drop: closing the last fd runs `drm_lastclose ->
  drm_client_dev_restore` (`drm_file.c:406`), and the fbdev client skips
  non_desktop connectors (`drm_client_modeset.c:234`), so the restore
  disables the EPD CRTC, which unprepares the panel. Even without fbdev
  emulation the SR idle timer still powers the panel down. System suspend
  disables the CRTC through the normal atomic suspend path, after the daemon
  (a logind delay inhibitor) has drawn the sleep image and waited for idle;
  "userspace controls when" is just the daemon flushing before it lets
  suspend proceed, no special API.

### 2.5 Exposing the raw panel

- `panel-summit.c:53` (Apple Touch Bar, mainline since 6.15) sets
  `display_info.non_desktop = true` and the connector property in
  `get_modes`; `appletbdrm.c:716` does the same. `drm_connector_enabled`
  returns false for non_desktop (`drm_client_modeset.c:234`), so fbcon/fbdev
  and every well-behaved compositor (wlroots, mutter) ignore the connector,
  and a dedicated daemon drives it (tiny-dfr precedent). Our panel driver
  adds the same two lines to `get_modes` next to the raw 417x1083 mode it
  already exposes (`mainline/drivers/panel-onyx-epd.c`, onyx_epd_mode).
- Panel facts for the daemon: the waveform (`eink_waveform.wbf`, extracted
  from the device at install time, not redistributable) and geometry are
  keyed off the board: the daemon reads `/proc/device-tree/compatible`
  ("onyx,poke3") and uses its own tables, like tiny-dfr does. Optionally the
  panel node carries `firmware-name` for the .wbf (visible in sysfs
  devicetree), since files are calibrated per panel batch. VCOM is already in
  the PMIC EEPROM on this unit; units that need programming would set the
  `vcom` regulator constraints in DT. Temperature: the tps65185 hwmon
  (`temp1_input`), which `hw.rs` already reads; a DT thermal zone would need
  `#thermal-sensor-cells` added to the binding, but hwmon alone is enough
  since temperature policy (waveform selection) is userspace's.

## 3. Design

### 3.1 Components and ownership

| Piece | Owns | Shape |
| --- | --- | --- |
| tc358762 bridge driver (extended mainline driver, I2C-attached variant) | I2C init table + ID check, SYSPMCTRL sleep/wake, MD GPIO 43, reset/osc/1.2V GPIOs, vdd1v8/vddio supplies, DSI cmd-mode RGB565 2-lane input | `drivers/gpu/drm/bridge/tc358762.c` |
| raw EPD panel driver | 417x1083 mode, non_desktop, bpc 8 (keeps pingpong dither off), TPS65185 v3p3/vposneg/vcom sequencing in prepare/unprepare, self_refresh_aware | new `drivers/gpu/drm/panel/panel-eink-*.c` (grown from panel-onyx-epd) |
| TPS65185 regulator driver | rails, PG wait, VCOM gate, hwmon temperature | mainline, already works (E4, patch 0006) |
| DPU | tear check off for `qcom,te-source = "none"`; SR enter/exit on the CRTC (already there) | 2 small patches (dpu_kms te-source map + tearcheck_config skip; bridge-connector SR awareness) |
| epdd (userspace) | engine, waveform file, policy, pacing atomic commits at 85 Hz, client protocol, suspend inhibitor | `userspace/epd`, loses all of `hw.rs` except hwmon |

The kernel owns frame timing in the sense that matters: with tear check
bypassed there is no per-frame signal at all, the transfer starts at kickoff
and ends with the flip event; with timer0 the DPU watchdog owns it. Either
way userspace keeps only what it must keep (when to send which frame).

### 3.2 DT sketch

```
&blsp_i2c8 {
    bridge@b {
        compatible = "toshiba,tc358762";        /* i2c-attached variant */
        reg = <0x0b>;
        vdd1v8-supply = <&vreg_l11a_1p8>;
        vddio-supply = <&vddio_3v3>;
        reset-gpios = <&tlmm 42 GPIO_ACTIVE_LOW>;
        vdd1v2-enable-gpios = <&tlmm 45 GPIO_ACTIVE_HIGH>;
        osc-enable-gpios = <&tlmm 55 GPIO_ACTIVE_HIGH>;
        mode-gpios = <&tlmm 43 GPIO_ACTIVE_HIGH>;   /* MD0: DBI while enabled */

        ports {
            port@0 { bridge_in: endpoint { remote-endpoint = <&mdss_dsi0_out>; }; };
            port@1 { bridge_out: endpoint { remote-endpoint = <&panel_in>; }; };
        };
    };

    pmic@68 { /* ti,tps65185 as today, minus the regulator-output nodes */ };
};

/ {
    panel {                                      /* ED060KD1 raw EPD */
        compatible = "eink,ed060kd1";
        v3p3-supply = <&epd_v3p3>;
        vposneg-supply = <&epd_vposneg>;
        vcom-supply = <&epd_vcom>;
        firmware-name = "eink_waveform.wbf";     /* optional, for the daemon */
        port { panel_in: endpoint { remote-endpoint = <&bridge_out>; }; };
    };
};

&mdss_dsi0_out {
    data-lanes = <0 1>;
    qcom,te-source = "none";                     /* option B; "timer0" fallback */
};
```

The GPIO 53/59 pinctrl, the `regulator-output` nodes, and the
`regulator-always-on` on `vreg_l11a_1p8` / the fixed regulators all go away
(each EPD consumer holds its supply). The DSI "panel" node moves off the DSI
bus; the bridge registers the DSI device itself (lanes 2, RGB565,
non-continuous clock), as lt9611 and friends do.

### 3.3 What changes where

| Change | Driver | Effort | Upstream odds |
| --- | --- | --- | --- |
| I2C attach + cmd-mode/RGB565/2-lane input, power tree, sleep, MD GPIO, ID check | bridge/tc358762.c | medium (register values known, no datasheet for SYSPLL/DBIBCTRL semantics; the file already contains guesswork comments) | medium; Marek Vasut took the driver over RPi guesswork, but cmd-mode input is novel |
| Raw EPD panel: mode, non_desktop, rails sequencing, SR aware | new panel driver | small | medium (panel-summit precedent; "rails off unless enabled" answers the damage objection) |
| `qcom,te-source = "none"`: skip tearcheck, immediate kickoff | dpu_kms.c, dpu_encoder_phys_cmd.c, binding enum | small | medium; generic (any cmd panel without a TE wire), needs E7 proof and drm/msm review |
| self_refresh_aware for a panel-backed connector | drm_bridge_connector or msm dsi | small | medium; helper and CRTC support already in tree, eDP PSR precedent in msm (`dp_drm.c:82`) |
| TPS65185 leftovers (probe wakeup wait, patch 0006) | regulator | tiny | good (coordinate with Kemnade/megi) |
| Board DTS | arch/arm64 qcom | small | good once bindings exist |
| timer0 fallback | DT only | none | already supported |

### 3.4 What userspace sees

One msm card. The EPD connector is DSI-1, non_desktop, one 417x1083 mode.
epdd opens card0, becomes master, enables the CRTC once and page-flips dumb
buffers prefilled with the control template, pacing commits at the waveform's
85 Hz; the flip event marks end of transfer as today (`display.rs`
finish_frame). No GPIOs, no `/dev/mem`, no i2c-dev, no sysfs regulators.
Idle: stop flipping; the SR helper powers the panel down about 0.5 s later,
the next flip powers it up (about 100 ms, like today's 77-86 ms). Exclusivity
comes from DRM master instead of the GPIO EBUSY trick (`notes/epd-library.md`).
Temperature from the tps65185 hwmon; waveform from the installed .wbf, keyed
by DT compatible or `firmware-name`. Clients keep the epdd socket protocol;
nothing here adds kernel uAPI.

### 3.5 Unsolved

- 85 Hz hinges on E7 (tear check bypass). If it fails, timer0 caps the device
  at about 79 Hz with rare missed ticks, or GPIO 53 stays as a downstream
  kernel hack (option C).
- No fbcon or boot splash, ever, by design (non_desktop); the boot logo stays
  whatever the bootloader drew.
- SR idle delay is helper-computed (2 x entry+exit EWMA), not the stock
  500 ms; long update sequences with gaps above the delay would power-cycle
  per gap (E8). If it thrashes, the panel can stretch its reported entry
  times, or SR is dropped in favor of the daemon disabling the CRTC itself
  (safety then rests on master-drop restore only).
- A root KMS client can still deliberately enable the CRTC and scan garbage
  while the rails are up; non_desktop only prevents accidents. Ripard's
  "don't expose at all" position may resurface in review.
- The engine's CPU budget still wants cpufreq (P3); unrelated to this design.
- Waveform redistribution: unchanged, extracted on device at install time.

## 4. Implementation order

Each step is testable on the device and removes one workaround.

1. GPIO 43 and bridge sleep into panel-onyx-epd (W2, W4). The driver already
   has the optional `output-gpios` and writes SYSPMCTRL in
   prepare/unprepare; add `output-gpios` to the DTS, drop GPIO 43 and
   `bridge_sleep` from `hw.rs`. Test: hwdemo update bursts stay clean; a
   second `Display::open` now fails at SETCRTC instead of the GPIO request.
2. TPS65185 rails into the panel driver (W3): consume
   v3p3/vposneg/vcom in prepare/unprepare with stock's order and delays;
   delete the `regulator-output` nodes; epdd disables the CRTC (atomic
   active=0) 500 ms after the last frame and re-enables per burst. Test:
   update bursts work; `kill -9` the daemon and check PG (GPIO 52) and
   VCOM_CTRL (106) drop once the fbdev restore disables the CRTC; measure the
   per-burst enable cost against today's 77-86 ms (E9).
3. TE (W1): run E7, the deciding experiment: patch DPU to skip
   `dpu_encoder_phys_cmd_tearcheck_config` (or write `PP_TEAR_CHECK_EN = 0`)
   with GPIO 53 never raised, pace epdd's commits at 85 Hz, count
   frame-done-to-flip times and missed frames over INIT and GC16 runs, and
   confirm flip events still arrive from the commit path with vblank never
   enabled. If clean: delete GPIO 53/59 handling and the LineCounter from
   `hw.rs`, add the `te-source = "none"` patch. If not: switch the DTS to
   `qcom,te-source = "timer0"` with vtotal 1250 (79 Hz, E2) and accept the
   rate until a better idea.
4. non_desktop + self-refresh: set non_desktop in get_modes, wire
   `self_refresh_aware`, drop epdd's explicit CRTC disable, measure the SR
   idle delay convergence and power-cycle behavior over a KOReader-like
   update cadence (E8). From here a daemon crash at any point leaves the
   panel powered down by the kernel.
5. Upstream: split the bring-up panel into the tc358762 extensions and the
   raw panel driver, write the three bindings (bridge additions, eink panel,
   te-source "none"), post with the board DTS, and carry the measurements
   from steps 2-4 as justification.

Device experiments referenced: E7 (tear check bypass, decides option A vs B),
E8 (SR idle timing vs stock's 500 ms), E9 (per-burst CRTC enable cost; also
answers old E6 on idle current). E1/E2/E4 are done (`notes/epd-driver-design.md`
stage 0).
