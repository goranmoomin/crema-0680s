# Stock parity on mainline

Goal: everything the stock kernel does, in a form mainline would accept (DT-described hardware, documented bindings, no command-line or userspace workarounds). Gaps come from `notes/mainline.md`, `notes/stock-kernel.md`, `notes/stock-userspace.md`, `notes/firmware.md` and stock's `notes/live/config.txt`.

## Gaps

| Id | Gap | Stock | Mainline-shaped fix | Status |
| --- | --- | --- | --- | --- |
| P1 | `clk_ignore_unused pd_ignore_unused` on the command line | n/a | every clock and power domain the hardware needs has a consumer in DT | done: booted without both, display, touch, Wi-Fi, Bluetooth and s2idle work; the only clock warning (`mdp_clk_src: rcg didn't update its configuration` at DPU probe, present before too) is fixed by patch 0007 |
| P2 | Thermal | tsens, KTM, LMh | `sdm630.dtsi` tsens and thermal zones; cooling maps once cpufreq exists | sensors work (10 zones, 25 to 30 C idle); cooling waits for P3 |
| P3 | CPU frequency (Gold stuck at 600 MHz, Silver at 1.38 GHz) | OSM (`CLOCK_CPU_OSM`) with CPRh (`cprh_kbss`, closed loop) | rebase the CPR3/CPR4/CPRh v15 series with SDM660 data, then OSM programming from OPP tables (stalled upstream series); `notes/cpufreq.md` | planned |
| P4 | GPU (Adreno 509) | kgsl, gfx CPR4 open loop | `adreno_gpu` in `sdm630.dtsi`, zap shader from the stock image | open |
| P5 | Video codec (Venus) | `msm_vidc` | `qcom,sdm660-venus` binding exists | open |
| P6 | Deep sleep (system power collapse) | lpm-levels system-pc 0x42000343 with MPM | OSI CPU/cluster/system power domains plus `qcom,mpm` (patches 0008, 0009); system state entered in idle; first s2idle with it did not wake | in progress |
| P7 | Rails and pads in sleep | `onyx_power_hs` forces pins and LDOs | each driver releases its supplies in suspend; sleep pinctrl states; unused pads parked by a TLMM hog | open |
| P8 | Wi-Fi suspend without WoWLAN crashes the firmware | stock uses WoWLAN-like keep-alive | first decide restart versus restore failure; then mac80211 resume-disconnect plus an ath10k flag; `notes/wcn3990-caveats.md` | planned |
| P9 | Modem needs our `diagsink` | Android's diag daemon | firmware requirement; ship linux-msm `diag-router` as a service; `notes/wcn3990-caveats.md` | planned |
| P10 | Bluetooth only after ath10k is up | | `qcom,wcn3990-pmu` node driven by pwrseq, as sda660-ifc6560; `notes/wcn3990-caveats.md` | planned |
| P11 | Software reboot loses ramoops; no reboot modes | warm reset, reboot reasons | `qcom,pon` reboot modes; warm reset path | open |
| P12 | USB host / OTG | `USB_DWC3_DUAL_ROLE`, xHCI | gen1 Type-C RFC series plus VBUS regulator (sdm660-mainline PR #214), `usb-role-switch`; `notes/usb-otg.md` | planned |
| P13 | E-ink display in the kernel | engine in the msm-4.4 MDP driver | tear check off (`qcom,te-source = "none"`), I2C TC358762 bridge, panel consumes the TPS65185 rails with self-refresh; `notes/epd-kernel.md` (E7 decides) | planned |
| P14 | Hall sensor untested | KEY_POWER/KEY_WAKEUP | `gpio-keys` SW_LID (already), test with a magnet | open |
| P15 | Touch: 76 to 151 ms before the second report of a stroke | | FT5436 power-mode registers in `edt-ft5x06` | open |
| P16 | Existing patches 0002 to 0007 in upstream form, and a DTS clean under `dtbs_check` | | DT binding updates, commit messages, checkpatch; the panel node's `reg` warnings (`avoid_default_addr_size`) | open |

## Order

1. P1, P2: small, make every later test meaningful.
2. P3, then P4 and P5: depend on thermal.
3. P6, P7: power.
4. P8 to P12: connectivity and platform.
5. P13: largest, design first.
