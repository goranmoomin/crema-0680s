# Stock kernel: Onyx-specific code outside the EPD path

Source: `work/boot/vmlinux.elf` (4.4.194-perf-g4294a15-dirty, onyx@onyxUbuntu, 2021-11-16), live DT `notes/live/live.dts`, stock snapshots `work/stocksnap/snap/`, boot log `notes/live/dmesg.txt`. Decompiled functions are in `work/decomp-onyx/` (one `.c` per function, `xrefs.txt`/`xrefs2.txt` list every function that references an Onyx symbol or string, `by-string-misc.c` has the functions found by string). New Ghidra helper: `tools/ghidra_scripts/XrefsMatching.java <regex> <outfile>` (callers of symbols and users of strings matching a regex). `DecompileMatching.java` now writes `name@addr.c` for duplicate function names instead of overwriting.

## Summary

- Onyx code outside the EPD path is small: `onyx_power_hs` (forces TLMM pads and RPM LDOs into fixed states in `suspend_late`), `onyx-hall` (lid sensor as power/wakeup keys), `onyx-misc` (`/sys/onyx_misc`), an Onyx LM3630A frontlight driver, an Onyx touch helper layer (`onyx_tp_*`), and patches in Qualcomm drivers (SMB2 charger, qpnp LEDs, PM core, SCM, GLINK, SELinux, sdhci, audio machine driver, firmware loader paths).
- Stock uses two sleep depths through `/sys/power/autosleep`: `freeze` while the screen is logically on (e-ink keeps the image, frontlight and touch stay powered, touch can wake), `mem` after the power key or cover blanks the framebuffer (everything off). An Onyx `get_suspend_state()` exported from the PM core lets drivers tell the two apart.
- The `suspend-gpio-lists` triples are `<gpio freeze_cfg mem_cfg>`: raw TLMM `GPIO_CFG` values (0x1 input pull-down, 0x3 input pull-up, 0x201 output low), 0xffff means untouched. The regulator 5-tuples are `<ldo init freeze mem delay_us>` with 1 = force on, 0 = force off, 0xffff = untouched. Forcing bypasses the regulator use count.
- In `mem` the stock kernel effectively cuts pm660 L10 (USB PHY 1.8 V), pm660 L11 (1.8 V IO: touch, TC358762, TPS65185, DSI), pm660l L3 (touch 3 V), `onyx-vsys` (GPIO 40), the frontlight enable (GPIO 76), the touch load switches (GPIO 61/62), and parks the touch, I2C and UART pins.
- Frontlight: stock runs the LM3630A at full-scale code 0x0A (about 12.5 mA); mainline `lm3630a_bl.c` hardcodes 0x1F (about 28 mA). The mainline frontlight is driven about 2.3x harder at the same brightness code.
- The board has no speaker: the live DT sets `onyx,audio-no-spk`, which replaces the Awinic amplifier links with stub codecs.

## Inventory

| Component | Where | DT | Interfaces | Mainline equivalent |
| --- | --- | --- | --- | --- |
| Suspend pad/LDO forcing | `onyx_suspend_*`, `onyx_power_*`, `onyx_gpio_*`, `onyx_regulator_*` | `qcom,onyx_power_hs` | none | pinctrl sleep states, consumer drivers releasing supplies, pad hogs for unused pins |
| Two-depth autosleep | PM core patches, `get_suspend_state`, `onyx_pm_state_set` | none | `/sys/power/autosleep` log line | s2idle only; policy in userspace |
| Lid sensor | `onyx_hall_*`, `halldet_work_func` | `onyx,onyx-hall` | input `onyx-hall` | `gpio-keys` SW_LID, pm660l BOB always on |
| Misc sysfs | `misc_module_probe` and attrs | `onyx-misc` | `/sys/onyx_misc/*` | not needed |
| Model/GPS config | `onyx_config_*` | `onyx,onyx-config` (absent) | not probed | not needed |
| Charger | `qpnp-smb2` patches | `onyx,hold-wakeup-in-charging` | wakeup source `onyx_charging_lock`, KEY_WAKEUP on plug | not needed (policy) |
| RGB LED | `qpnp_leds_probe`, `qpnp_rgb_set` | `onyx,brightness-percent`, `onyx,indicate-system-run` | `/sys/class/leds/{red,blue}` | `leds-qcom-lpg` |
| Frontlight | Onyx `lm3630a_*` | `onyx,lm3630a` | backlight `warm`, `white` | `ti,lm3630a` (current differs) |
| Touch helper | `onyx_tp_*`, `onyx_ft5436_fw_check` | `onyx-tp,*`, `onyx,edge-*` | `/sys/onyx_misc/onyx_tp_*` | `edt-ft5x06` plus fixed regulators |
| Audio | `msm_int_cdc_init`, `onyx_set_awinic_dai_link_component` | `onyx,audio-no-spk` | none | no speaker path |
| SCM busy watchdog | `scm_call2` | none | none | not needed |
| GLINK Q6 wakeup | `glink_smem_native_probe`, `__rx_worker_onyx` | `onyx,smem_q6-wakeup-time-ms` (absent) | none | not needed |
| SELinux bypass | `onyx_check_inode_path`, `onyx_skip_avc_check` | none | none | not needed |
| Firmware paths | `fw_path[]` | none | none | `/lib/firmware` or `firmware_class.path` |
| Wakeup source dump | `onyx_active_wakeup_source_print_*` | none | dmesg every 30 s | debugfs `wakeup_sources` |

## onyx_power_hs (suspend pad and LDO forcing)

Driver `onyx_suspend`, compatible `qcom,onyx_power_hs`, initcall level 7s, `dev_pm_ops` with only `suspend_late` = `onyx_suspend_late` and `resume_early` = `onyx_resume_early`. State lives in `g_onyx_opm`.

Probe (`onyx_suspend_probe`):
- `suspend-gpio-lists`: must be a multiple of 3 cells. Each entry is stored as `{gpio, freeze_cfg, mem_cfg, saved_io, saved_cfg, changed}` and logged as `GPIO%d: freez:0x%x mem:0x%x` (see dmesg lines 1352-1390).
- `regulator_main_domain` + `suspend-regulator-main-lists`, `regulator_lite_domain` + `suspend-regulator-lite-lists` (`of_parse_regulator_list`): multiple of 5 cells, entry `{name, init, freeze, mem, delay}`; the name is `snprintf("%s%u", domain, ldo)`, e.g. `pm660_l17`. Logged as `%s: init:%d freeze:%d mem:%d delay:%d`.
- `onyx_regulator_init`: `devm_regulator_get(dev, name)`. The node has no `*-supply` properties, so 4.4 falls back to matching the regulator name. `pm660l_l9` and `pm660l_l10` only exist as `_level` regulators, so they resolve to the dummy regulator and have no effect. Then `init` is applied: 1 = `regulator_hw_enable`, 0 = `regulator_hw_disable`, 0xffff = nothing.
- `regulator_hw_enable`/`regulator_hw_disable` are Onyx additions to the regulator core (exported): `_regulator_do_enable`/`_regulator_do_disable` under the rdev mutex, ignoring use counts and consumers.

Suspend (`onyx_power_suspend`, from `suspend_late`), branch on `get_suspend_state()`:
- 1 (freeze): for every regulator with `freeze != 0xffff`, save `regulator_is_enabled()` and force the state if different; then every GPIO with `freeze_cfg != 0xffff`.
- 3 (mem): same with the `mem` fields.
- Pads: save `GPIO_CFG` and `GPIO_IN_OUT`, write `cfg & 0xffff` to `GPIO_CFG` and `(cfg >> 16) & 3` to `GPIO_IN_OUT`. Registers are written directly through `msm_pinctrl_data` (`onyx_gpio_ctrl_reg_get`/`onyx_gpio_io_reg_get`, Onyx additions to `pinctrl-msm.c`), bypassing pinctrl and gpiolib.
- Finally stops the 30 s wakeup-source print work.

Resume (`onyx_power_resume`, from `resume_early`): restore saved `GPIO_CFG`/`GPIO_IN_OUT` of changed pads, restore each changed regulator to its saved state, `udelay(delay)` after each (all delays are 0 here), re-arm the print work.

TLMM `GPIO_CFG` layout (SDM660): bits 1:0 pull (0 none, 1 down, 2 keeper, 3 up), 5:2 function, 8:6 drive (2 mA x (n+1)), 9 OE. `GPIO_IN_OUT` bit 1 is the output level. All values here have zero upper bits, so outputs are driven low.

| Value | Meaning |
| --- | --- |
| 0x001 | GPIO function, input, pull-down, 2 mA |
| 0x003 | GPIO function, input, pull-up, 2 mA |
| 0x201 | GPIO function, output low, pull-down, 2 mA |
| 0xffff | untouched |

`mgpio_tlmm_config(gpio, func, ?, pull, drv, oe)` is an exported helper that composes this word; it has no in-kernel callers.

### GPIO table

Board use is from `live.dts` and existing notes. "none" means no consumer in the live DT (unused pad).

| GPIO | freeze | mem | Board use |
| --- | --- | --- | --- |
| 4, 5 | - | 0x1 | BLSP1 UART2 console TX/RX (`ttyMSM0`) |
| 6, 7 | - | 0x3 | BLSP1 I2C2 (`i2c@c176000`, enabled, no devices) |
| 14, 15 | - | 0x1 | BLSP1 I2C4 (FT5436 touch bus) |
| 21 | 0x1 | 0x1 | none |
| 22, 23 | - | 0x1 | BLSP2 I2C6 (LM3630A, Wacom) |
| 24, 25 | - | 0x1 | reference `sec_mi2s` / BLSP2 UART2 pins, unused (no speaker amp) |
| 29 | 0x1 | 0x1 | reference NFC `nq-ven`, not populated |
| 30 | - | 0x1 | BLSP2 I2C8 SDA (TC358762, TPS65185) |
| 31 | 0x1 | 0x1 | BLSP2 I2C8 SCL (pulled down even in freeze) |
| 32, 33 | 0x1 | 0x1 | camera MCLK0/1, no camera |
| 40 | - | 0x1 | `onyx-vsys` enable (LM3630A supply, input of the GPIO 35 `vddio_3v3` rail) |
| 41 | 0x1 | 0x1 | none |
| 46 | 0x1 | 0x1 | none |
| 48 | 0x1 | 0x1 | camera `rear2`, no camera |
| 53 | - | 0x1 | DSI `platform-reset-gpio`, used as software TE for the TC358762 path |
| 54 | 0x1 | 0x1 | SD card detect, `sdhci@c084000` disabled (no slot) |
| 61 | - | 0x201 | FT5436 VCC load switch (`onyx-tp,vcc-ctrl-gpio`) |
| 62 | - | 0x201 | FT5436 VDD load switch (`onyx-tp,vdd-ctrl-gpio`) |
| 63, 64 | - | 0x201 | Wacom VCC/VDD switches, Wacom not populated |
| 66 | - | 0x1 | FT5436 reset |
| 67 | - | 0x1 | FT5436 IRQ |
| 68-71 | 0x1 | 0x1 | none |
| 74, 75 | - | 0x1 | Wacom IRQ/reset, not populated |
| 76 | - | 0x201 | LM3630A HWEN |
| 77 | - | 0x1 | USB-C analog audio switch EN2 (`msm_cdc_pinctrl_usbc_audio_en2`) |
| 86 | 0x1 | 0x1 | none |
| 90 | 0x1 | 0x1 | none |
| 93 | 0x1 | 0x1 | TPS65185 `gpio_pmic_v3p3` (probably PWRUP), held low |

Not in the list (left as they are): 35 (`vddio_3v3`, but its input `onyx-vsys` is cut), 42/43/45/55 (TC358762, handled by its driver), 52/106/113 (TPS65185), 105 (hall, must stay a wake source).

### Regulator table

Runtime state is from `work/stocksnap/snap/regulators.txt` (screen on). Force actions on regulators that are already off at runtime are no-ops in practice.

| LDO | Runtime | Consumers (live DT) | init | freeze | mem |
| --- | --- | --- | --- | --- | --- |
| pm660 L1 | off | UFS ref clock (no UFS) | - | - | off |
| pm660 L2 | off | none | off | - | - |
| pm660 L3 | off | none | off | - | - |
| pm660 L7 | off, 1.2 V | none | off | - | - |
| pm660 L10 | on, 1.8 V, 4 users | QUSB/SS PHY, MMCC, DP | - | - | off |
| pm660 L11 | on, 1.8 V, 3 users | FT5436/Wacom vdd, TC358762 vdd1v8, TPS65185 vddi2c, DSI vddio, `spi_vddio` (EPD flash) | - | - | off |
| pm660 L12 | off | none | off | - | - |
| pm660 L14 | off | camera vaf | - | off | off |
| pm660 L15 | off | none | off | - | - |
| pm660 L17 | off | none | off | - | - |
| pm660l L2 | off | SD card vdd-io | - | off | off |
| pm660l L3 | on, 3.0 V, 1 user | FT5436/Wacom vcc | - | - | off |
| pm660l L4 | off, 2.95 V, 0 users | `sdhci@c0c4000` vdd in DT (unused at runtime) | - | - | off |
| pm660l L5 | off | SD card vdd | off | - | - |
| pm660l L9 | dummy | (only `_level` exists) | - | - | off (no effect) |
| pm660l L10 | dummy | (only `_level` exists) | - | - | off (no effect) |

Effective actions: at boot the unused LDOs L2, L3, L7, L12, L15, L17 (pm660) and L5 (pm660l) get an explicit off vote. In `mem`, L10, L11 (pm660) and L3 (pm660l) are cut behind their consumers. In `freeze`, nothing that is on at runtime is cut.

## Power management flow

- Userspace writes `/sys/power/autosleep`. Observed: `freeze` while the UI is up (toggles `on`/`freeze` every few seconds, `work/stocksnap/snap/dmesg.txt`), `mem` after `fb_blank(POWERDOWN)` from the power key or cover (`notes/live/dmesg.txt` line 3783). `/sys/power/state` offers `freeze mem`.
- `autosleep_store` and `state_store` (kernel/power) call `onyx_pm_state_set(state)`, which stores `g_onyx_pm_suspend_state` and logs `ONYX_PM_STATE from %s[%d] to %s[%d]` (labels on/freeze/standby/mem). `is_onyx_pm_mem_state()` returns `state == 3`; only GLINK uses it.
- `pm_suspend` sets `pm_state_cur = state` before `suspend_devices_and_enter`; exported `get_suspend_state()` returns it (the value stays set after resume). Users and their freeze (1) behavior:
  - `backlight_suspend`/`backlight_resume` (backlight class): skipped in freeze, so the frontlight stays on.
  - `sdhci_msm_suspend`/`resume`: skipped in freeze.
  - `fts_pm_suspend`: in freeze (not mem) the touch IRQ is made a wake IRQ, so touch wakes the device. In mem the touch is already powered off by the framebuffer notifier.
  - `fg_gen3_resume`: lighter path in freeze.
  - `onyx_power_suspend`: freeze or mem lists.
  - `onyx_hall_suspend`: see below.
  - Also branch on it: `tc358762_*`, `tps6518x_*`, `max17135_*`, `mxo_*`, `lfe5u_*`, `mdss_fb_pm_resume`, `cyttsp5_core_*`, `pt_core_*`, `wacom_*`, `qseecom_*`, `ufshcd_pltfrm_*` (display ones: see `notes/epdc.md`, TC358762 is fully powered off only in mem).
- `onyx_suspend_late`/`onyx_resume_early` run the pad and LDO forcing above after all normal `->suspend` callbacks.
- Wakeup-source dump: `wakeup_sources_debugfs_init` starts a work that prints `ONYX: Pending Wakeup Sources: ...` every 3000 jiffies (30 s at HZ=100); cancelled in `suspend_late`, re-armed in `resume_early`.
- `console_suspend` (`/sys/onyx_misc/console_suspend`) sets `console_suspend_enabled` (equivalent of `no_console_suspend`).
- `Set_suspend`/`Get_suspend`/`bis_Suspend`: only `onyx_config_suspend` sets the flag, `Set_suspend` clears it, no in-kernel reader; `onyx_config` does not probe on this board. Irrelevant.
- Wake sources on this board (snapshot `wakeup_sources.txt`, `interrupts.txt`): `onyx-hall` (GPIO 105, both edges), PON KPDPWR, SMB2 `usbin-*` IRQs, FT5436 IRQ (freeze only), plus wakeup sources `onyx_charging_lock` (held while USB is present, so the device never sleeps while charging), `epdc_update`, `epdc_power`.
- Cmdline has `lpm_levels.sleep_disabled=1`; presumably cleared later by a vendor script (not in the pulled rc files).

## onyx-hall

Driver `onyx-hall`, compatible `onyx,onyx-hall`, initcall 6. DT: `irq-gpio` = 105, optional `power-gpio` (absent: "power_gpio not found"), `hall_vdd-supply` = pm660l BOB (set to 3.3 V and enabled for good), pinctrl `tlmm_gpio_hall_active`/`tlmm_gpio_hall_suspend` (both GPIO function, pull-up, 2 mA), optional `onyx,disable-alt-key` (absent, so Alt is used).

- Input device `onyx-hall`, phys `m1kbd/input2`, keys KEY_POWER (116), KEY_WAKEUP (143), KEY_LEFTALT (56). Also registered as the global Onyx key device (`onyx_key_event_dev_init`), which `onyx_send_power_key`/`onyx_send_wakeup_key` use.
- IRQ: both edges, oneshot. If the level equals the last reported state it is ignored; otherwise a 2 s wakeup event and a delayed work 120 jiffies (1.2 s) later (debounce).
- Work: low (closed) reports KEY_POWER with a 2 s wakeup event, unless autosleep is already `mem`; high (open) reports KEY_WAKEUP. Every report is wrapped in KEY_LEFTALT press/release so userspace can tell the cover from the real power key.
- Suspend: `irq_set_irq_wake` if wakeup is enabled; if the cover is closed and the target state is not mem, it reports KEY_POWER (escalates a freeze with a closed cover to a full screen-off).
- Exports: `get_onyx_hall_state()` (last level), `hall_key_control(on)` (enable/disable the IRQ, used by `/sys/onyx_misc/hall_ctl`).

Mainline: `gpio-keys` with SW_LID on GPIO 105 active low, pull-up, `wakeup-source` (already in `mainline/sdm636-onyx-poke3.dts`). The sensor is powered from pm660l BOB, which gpio-keys cannot hold, so `vreg_bob` needs `regulator-always-on`. KEY_POWER/Alt semantics are userspace policy.

## onyx-misc (/sys/onyx_misc)

Driver `onyx_misc`, compatible `onyx-misc` (the match table symbol is misnamed `onyx_usb_typec_of_match`). Creates kobject `/sys/onyx_misc`. Permissions are set by `init.target.rc`.

| File | Behavior |
| --- | --- |
| `boardrev` (ro) | index from kernel parameter `boardrev=` into {0x64da, 0x849b, 0x862c, 0xbaf3, ...}; no parameter here, so 0x64da |
| `captp_disable` (rw) | calls the cap-touch disable callback registered via `onyx_register_touch_disable_callback`; only the Wacom driver registers one, so a no-op on this board |
| `stylus_disable` (rw) | same for the stylus (Wacom, not populated) |
| `captp_fwver`, `stylus_fwver` (ro) | from the `onyx_tp` layer (stock: 0x18, unknown) |
| `console_suspend` (rw) | `console_suspend_enabled` |
| `cytp_lo_filter` (rw) | flag for the Cypress driver (not on board) |
| `hall_ctl` (rw) | 1/0 enables/disables the hall IRQ, reads `HallKeyState: [n]` |
| `key_control` (rw) | parses two integers, does nothing |
| `onyx_reboot` (rw) | `1`: immediate `do_msm_restart`; `0`: `kernel_restart(NULL)` after 250 ms |
| `onyx_tp_fw_update` (rw) | `tp_type=<Capacitive|Stylus> [force=1] path=<fw>`: request_firmware and vendor flash |
| `onyx_tp_info` (ro) | touch identification dump |
| `vibrator_ctl` (wo) | sets `gVibrator_enabled`, never read |

Mainline: nothing needed.

## onyx_config

Compatible `onyx,onyx-config`, not present in the live DT, so it does not probe. It would read `onyx,model` (default `note2`), drive `gps_rf_gpio` low and `power_gpio` high, enable `vdd` always-on and ramp `vdig` 1.8 V to 3.15 V, and expose `arm_status` plus `/sys/kernel/onyx_config/sys_onyx` (parses `%x`, discards). `get_onyx_model_name`, `onyx_config_{get,set}_arm_status` are exported with no in-kernel users. Nothing for mainline.

## Charger and fuel gauge (qpnp-smb2, fg-gen3)

- `onyx,hold-wakeup-in-charging` (present): `smb2_probe` registers wakeup source `onyx_charging_lock`; `smblib_usb_plugin_locked` and `smblib_usb_plugin_hard_reset_locked` hold it while VBUS is present and release it on unplug.
- Every plug and unplug calls `onyx_send_wakeup_key()` (KEY_WAKEUP on the `onyx-hall` device) so the UI wakes.
- Bad HVDCP check: when the HVDCP enable vote goes on, `onyx_bad_hvdcp_check_work` runs 10 s later. Only for charger type 8 (HVDCP 2.0). While USB voltage is below 7.2 V it retries every 10 s, up to 20 times. If USB is no longer online it declares a bad HVDCP charger: clears bit 5 (autonomous HVDCP) in 0x1362, writes 0x08 (force 5 V) to CMD_HVDCP_2 0x1343 and sets its bit 7, toggles bit 7 of 0x1380 around a 1.4 A vote (`LEGACY_UNKNOWN_VOTER`, probably the USB ICL votable). The counter resets on Type-C removal.
- Board settings from the live DT, useful for the mainline charger/FG nodes: `qcom,fcc-max-ua` 750000, battery profile `4616355_idea_h6630_cholipow_1500mah`, max voltage 4.35 V, FG cutoff 3400 mV, cutoff current 100 mA.

Mainline: the mainline SMB2 charger driver has no HVDCP support, so the workaround is not needed. The charging wake hold and the wake-on-plug key are policy (userspace can take a wakelock on power_supply uevents).

## RGB LED (qpnp leds)

- `onyx,brightness-percent` (per RGB LED, default 5, clamped to 100): `qpnp_rgb_set` scales the PWM duty by it: duty = brightness / 255 x period x percent / 100. The property is absent, so a brightness of 255 gives 5% duty.
- `onyx,indicate-system-run` on the blue LED: the string does not exist in this kernel, so it is unused. The blue LED is lit at boot by `qcom,default-state = "on"`.
- Userspace (`init.onyx.rc`): properties `vendor.onyx.blue_led`/`vendor.onyx.red_led` write 0 or 255 to `/sys/class/leds/{blue,red}/brightness`.

Mainline: `leds-qcom-lpg` on pm660l. To match stock intensity, use about 5% of full scale (e.g. brightness 13 of 255), or limit `max-brightness`. A `default-state = "on"` or a `linux,default-trigger` on blue gives the boot indicator.

## Frontlight (Onyx LM3630A driver, `onyx,lm3630a`)

DT: `lm3630-vdd-supply` = `onyx-vsys`, `lm3630,en_gpio` = 76, optional `lm3630,pwr_gpio` (absent), `bank_sel` 6 (both banks), `bank_swap` 0, `linear_output` 0 (exponential), `max_current` 0x0a, `default_brightness` 0, `max_brightness` 255, `pwm_enable` 0.

- Backlight devices: bank A is `warm`, bank B is `white` (with `bank_swap` 0). A brightness below 4 counts as off.
- When the first bank turns on: enable `onyx-vsys`, HWEN high, then write FILTER_STRENGTH (0x50) = 0x03, CONFIG (0x01) = 0 (no PWM), BOOST (0x02) = 0x58, I_A (0x05) = 0x0a, I_B (0x06) = 0x0a, ON_OFF_RAMP (0x07) = 0x0a, RUN_RAMP (0x08) = 0x0a, CTRL (0x00) = bank enables (plus 0x18 linear mapping if `linear_output`).
- When both banks are off: about 0.5 s later HWEN low and `onyx-vsys` released.

Mainline `lm3630a_bl.c` writes BOOST = 0x38 and I_A/I_B = 0x1F, has no supply handling and keeps HWEN high. Per the LM3630A datasheet (full scale about 5 mA + code x 0.75 mA) that is about 28 mA against stock 12.5 mA, and the OVP field (bits 6:5) is 01 instead of stock 10. A mainline port should patch the driver (or add a DT property) to program I_A/I_B = 0x0a and BOOST = 0x58, and ideally drop HWEN and `onyx-vsys` when both banks are off.

## Touch (onyx_tp layer)

- Common DT for the Focaltech, Cypress, Parade and Wacom drivers (`onyx_tp_dt_parse`): `onyx-tp,irq_gpio`, `onyx-tp,rst_gpio`, `onyx-tp,vdd-ctrl-gpio`, `onyx-tp,vcc-ctrl-gpio`, `vdd-supply` (set to 1.8 V), `vcc-supply` (set to 3.0 V). Power on (`onyx_tp_power`): enable vdd, vcc, then drive the ctrl GPIOs to their active level (DT flags 0, so high). FT5436: IRQ 67, reset 66, vdd switch 62 (from L11), vcc switch 61 (from pm660l L3).
- Focaltech additions: `onyx,edge-{x,y}-{min,max}` margins; points within the margin of the edge are moved 20 units outside the range (dropped). Only `onyx,edge-y-max = <5>` is set. The framebuffer notifier powers the touch off on blank and on at unblank.
- Built-in FT5436 firmware images `POKE3_SHENGDIRUI_5DMM` and `POKE3_HENGLONGSHUN_5DMM`, selected by the vendor byte and flashed at boot if newer (`onyx_ft5436_fw_check`). Stock reads firmware 0x18, manufacturer 0x7, thickness 5, product 0x6.
- Exported `onyx_register_touch_disable_callback`, `onyx_save_touch_fw_ver`, `onyx_check_touch_probed` (touch-type bitmask): only the Wacom driver calls them.
- Wacom I2C (`onyx,wacom_i2c`, i2c-6 0x09) probes and fails: not populated.

Mainline: `edt-ft5x06` with the two load switches as fixed regulators already works; no firmware update needed.

## Audio

`msm_int_cdc_init`: `onyx,audio-spk-mono` would attach the mono Awinic codec to SEC_MI2S RX/TX; `onyx,audio-no-spk` (present) resets those links to `msm-stub-codec` (dmesg: "set audio-no-spk"). So the Crema S has no speaker; audio is only USB-C (analog via the MBHC USB-C switch GPIO 77, or USB audio). `notes/hardware.md` lists an AW881xx amplifier; that is the Poke3 design, not this board.

## Other Qualcomm driver patches

- SCM busy watchdog (`scm_call2`): an SCM call that still returns busy after 68 retries (30 ms apart) increments `g_onyx_scm_call_busy_count`. From 6 on, every SCM call fails: 6-10 schedules a normal reboot (`onyx_kernel_reboot(0)`), 11-30 forces `do_msm_restart`, above 30 BUG.
- GLINK SMEM (`glink_smem_native_probe`, `__rx_worker_onyx`): optional `onyx,smem_q6-wakeup-time-ms` (absent, so 0 and disabled) would hold wakeup source `onyx_smem_q6_lock` for that time on some Q6 commands unless autosleep is mem.
- SELinux: `selinux_inode_permission` and `audit_inode_permission` skip checks for paths containing any of `/input`, `/partitions`, `/onyx`, `/onyx_misc`, `/class/backlight/`, `/dev/input/event`, `/vcom_value`, the WLED brightness path, `/class/net/wlan0/`, `/tx_bytes`, `brightness`, `/carrier`, `/wacom_ts/`, `/local/assets`, `pstore`, `waveform.wbf`, `qualsound.wav`, `/usb/devices`. `onyx_skip_avc_check` returns 1 for any non-NULL audit data, so `avc_has_perm` with audit data always grants.
- Firmware loader: `fw_path[]` has `/vendor/waveform`, `/onyxconfig`, `/onyxconfig/waveform`, `/waveform`, `/vendor/firmware/awinic/` before the standard paths (waveform loading).
- `sdhci_msm_populate_pdata`: `onyx,use-polling-scan` (absent) switches SD card detect to polling. No SD slot.
- `clock_debug_print_enabled`: prints "Onyx Enabled clocks:" before the list at suspend.
- `rockchip_i2c_is_suspend()` exported stub returning 0 (for Onyx modules).
- PON: no Onyx code. Live DT: KPDPWR S1 6720 ms + S2 2000 ms, S2 type 4 (shutdown); RESIN is mapped to KEY_BACK (not verified that a button is wired).
- Reference-design leftovers in the DT, not Onyx: sunwave fingerprint, NQ NFC, cameras, `gpio-keys` volume-up on pm660l GPIO 7.

## What mainline needs

1. Sleep: mainline SDM660 only has s2idle, so the stock `mem` depth has to come from drivers powering down in their own suspend callbacks, not from forcing rails in `suspend_late`:
   - Touch: `edt-ft5x06` suspend must release `ts_vdd`/`ts_vcc` (GPIO 62/61 low) and pm660l L3/pm660 L11, with sleep pinctrl for 14/15 and 66/67 (pull-down).
   - Frontlight: power off LM3630A (HWEN 76 low) and release `onyx-vsys` (GPIO 40) when both banks are 0 or on suspend; the mainline DTS currently makes `onyx_vsys` and `vddio_3v3` always-on for bring-up.
   - EPD path (TC358762, TPS65185, DSI): the future EPD driver should release L11, `vddio_3v3` and park 30/31, 53, 93 like stock mem.
   - USB PHY L10 is released by the PHY driver when the gadget is suspended.
   - I2C/UART pads: `sleep` pinctrl states on BLSP1 UART2 (4/5), I2C2 (6/7 pull-up), I2C4 (14/15), I2C6 (22/23), I2C8 (30/31).
2. Unused pads 21, 24, 25, 29, 32, 33, 41, 46, 48, 54, 63, 64, 68-71, 74, 75, 86, 90 can be parked permanently as GPIO inputs with pull-down (a TLMM pinctrl hog), which covers both stock lists. Keep 77 low (USB-C audio switch) if audio is unused.
3. Unused RPM LDOs (pm660 L2, L3, L7, L12, L15, L17, pm660l L5): stock votes them off at boot. Mainline does not vote unused RPM regulators; if their state matters for power, list them in the DT (a `regulator-boot-on` on an unused regulator makes the core turn it off at late init).
4. Hall: `gpio-keys` SW_LID on GPIO 105 with `wakeup-source`, and `vreg_bob` must be `regulator-always-on` (hall supply).
5. Frontlight: program I_A/I_B = 0x0a and BOOST = 0x58 (patch `lm3630a_bl.c` or a new DT property); until then keep brightness low. Bank A is warm, bank B is white.
6. LEDs: `leds-qcom-lpg` (red LPG channel 3, blue channel 1); stock caps duty at 5%, so use low brightness values; blue on at boot as a power indicator.
7. Charger/FG: `fcc-max` 750 mA, 1500 mAh, 4.35 V, FG cutoff 3.4 V; no HVDCP workaround needed. A charging wakelock and wake-on-plug are userspace policy.
8. Not needed: `onyx-misc`, `onyx_config`, SCM busy watchdog, GLINK Q6 wakeup, SELinux bypass, wakeup-source dump, touch firmware update, audio speaker path (none on this board). Waveforms for the EPD driver go to `/lib/firmware` (stock also searches `/onyxconfig/waveform`).
