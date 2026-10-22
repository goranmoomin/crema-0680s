# WCN3990 caveats: suspend, diag and Bluetooth ordering

Research for P8, P9 and P10 of `notes/parity.md`. Symptoms and what was already tried are in
`notes/connectivity.md`; this file is what upstream does about them and what to change here.
Kernel references are the sdm660-mainline `qcom-sdm660-7.2.y` tree in `crema-build` (`~/linux`),
which is close enough to mainline that every upstream commit cited below is already in it.

## P8: suspend without WoWLAN

What the two sides do today:

- mac80211 only calls the driver's `suspend` op when a WoWLAN configuration exists
  (`net/mac80211/pm.c`, `__ieee80211_suspend`: the `drv_suspend()` call is inside
  `if (hw->wiphy->wowlan && wowlan)`). Otherwise it stops the device and on resume runs
  `ieee80211_reconfig()` (`net/mac80211/util.c`), which calls `drv_start()`, re-adds the vifs,
  keys and stations and restores the association.
- In ath10k the suspend op only exists for WoWLAN: `ath10k_hif_suspend()` is called from
  `ath10k_wow_op_suspend()` only (`drivers/net/wireless/ath/ath10k/wow.c:534`), and
  `ath10k_snoc_hif_suspend()` just arms the CE wake IRQ. Without WoWLAN the stop path runs
  `ath10k_snoc_hif_power_down()`: QMI `wlan_disable`, then `ath10k_hw_power_off()` (clocks and
  regulators off). Resume re-does the whole QMI/WMI bring-up.
- WCN3990 suspend/resume and WoWLAN were added together by Govind Singh,
  "Add support for suspend/resume and WOW for WCN3990 chipset"
  (https://lore.kernel.org/all/20190206121433.11606-1-govinds@codeaurora.org/,
  commit 185be1c66469). Upstream's answer for this chip is WoWLAN; there is no non-WoWLAN
  suspend path that keeps the firmware alive.

Mainline already has the "reconnect instead of reconfig" mechanism, and it is already enabled
for this chip:

- `ieee80211_hw_restart_disconnect()` was added for exactly this class of firmware in
  7d352ccf1e99 ("mac80211: Add support to trigger sta disconnect on hardware restart", Youghandhar
  Chintala, 2022): ath10k firmwares assign the data sequence numbers, which restart at zero after
  a firmware restart, so the peer drops everything until the old sequence number is reached; the
  fix is to disconnect and reconnect instead of restoring. Tested there on WCN3990 and QCA6174.
- ath10k sets `.hw_restart_disconnect = true` only for the WCN3990 entry
  (`drivers/net/wireless/ath/ath10k/core.c`, the `wcn3990 hw1.0` hw_params), and
  `ath10k_reconfig_complete()` acts on it (`mac.c:8191`), after 75bd32f5ce94
  ("wifi: ath10k: Trigger STA disconnect after reconfig complete on hardware restart", 2023).
- But that path only runs for `IEEE80211_RECONFIG_TYPE_RESTART`. On resume mac80211 calls
  `drv_reconfig_complete(IEEE80211_RECONFIG_TYPE_SUSPEND)` (`util.c:2375`), and by then both
  `local->in_reconfig` and `local->resuming` are false, so neither
  `ieee80211_hw_restart_disconnect()` nor `ieee80211_resume_disconnect()` may be called from it
  (both WARN on those conditions, `util.c:2406`). `ieee80211_resume_disconnect()` is documented
  as callable "only from the resume callback" (`include/net/mac80211.h`), which for ath10k only
  exists in the WoWLAN path. So the suspend/resume case is a genuine hole in the upstream
  mechanism, not something a driver can opt into today.

Before changing any of that, the failing command should be identified, because it suggests the
problem is earlier than the association restore:

- `wmi command 16387 timeout`: 16387 = 0x4003 = `WMI_TLV_SCAN_CHAN_LIST_CMDID`
  (`wmi-tlv.h`: `WMI_TLV_CMD(grp)` is `grp << 12 | 1`, scan group commands are START, STOP,
  SCAN_CHAN_LIST). ath10k sends it from `ath10k_regd_update()`, which runs at the end of
  `ath10k_start()` (`mac.c:5386`), that is inside `drv_start()` on resume, before mac80211
  re-adds the interface, the keys or the peer.
- If the on-device log confirms that order, the restarted firmware is already dead before any
  association restore, and this is the same failure as firmware crash recovery, not a mac80211
  problem. Upstream expects restarts to work on WCN3990 (that is the premise of
  `hw_restart_disconnect`, and of 1650d32b92b0, "ath10k: snoc: fix unbalanced IRQ enable in crash
  recovery", Caleb Connolly 2025), so a restart that always dies here is a local bug.

Recommendation, in order:

1. Separate the two failures on the device: force a plain firmware restart with no suspend
   (`echo soft > .../ath10k/simulate_fw_crash`, then `hard`) and compare the log with the resume
   log. Whichever reproduces `wmi command 16387 timeout` is the thing to fix.
2. If plain restarts fail too: this is a power/QMI sequencing bug on this board, and the
   candidates are the same ones as P10 (the chip is never really power-cycled because its rails
   are shared, see below), plus the known timing quirks around re-init: b70b3a36ec33
   ("ath10k: qmi: Sleep for a while before assigning MSA memory", Bjorn Andersson: without a
   sleep the sdm845 modem firmware triggers a security violation on re-assign) and 6d67d18014a8
   ("do not always wait for MSA_READY indicator", which we already use through
   `qcom,no-msa-ready-indicator`). Fixing it removes the suspend caveat as a side effect.
3. If only the resume path fails, the minimal upstream-shaped change is a pair:
   mac80211 lets a driver request a reconnect from the resume reconfig (the simplest form is to
   call `drv_reconfig_complete(IEEE80211_RECONFIG_TYPE_SUSPEND)` while `local->resuming` is still
   true, so `ieee80211_resume_disconnect()` becomes legal there, since the flag is consumed right
   after by `ieee80211_sta_restart()`, `mlme.c:9396`), and ath10k extends `ath10k_reconfig_complete()` to handle
   `RECONFIG_TYPE_SUSPEND` under the existing `hw_params.hw_restart_disconnect` flag. That is a
   generalisation of 7d352ccf1e99 with the same rationale, which makes it arguable upstream; it
   needs Johannes Berg's agreement on the mac80211 side.
4. Keeping WoWLAN enabled is what upstream users of this chip actually do, but it is userspace
   policy (`iw phy0 wowlan enable ...`, NetworkManager `wifi.wake-on-wlan`), so it does not close
   P8 by itself; it does close it for the device package.

## P9: the modem needs the diag services

This is a known, documented modem firmware requirement, and the standard answer is the userspace
diag router.

- Bjorn Andersson, 2019-12-20, while bringing up the msm8998 MSS, hitting the same
  `dog_hb.c:266` starvation: "it turns out that this version of the modem firmware requires diag
  to be present. So after launching diag-router the modem is up and running."
  (https://lore.kernel.org/all/20191220180217.GF3755841@builder/).
- Dmitry Baryshkov hit it on SDA660 with the WCN3990 WLAN firmware and left it unresolved in the
  cover letter of "arm64: qcom: sda660-ifc6560: enable GPU and WiFi support"
  (https://lore.kernel.org/all/20240907-sdm660-wifi-v1-0-e316055142f8@linaro.org/):
  "while WiFI starts up and can work for a short amount of time, MSS starts crashing with
  dog_hb.c:266:Task starvation: diag".
- diag-router is https://github.com/linux-msm/diag. Its QRTR peripheral publishes, per
  subsystem, service 4097 (0x1001) at instance base + 0 (CNTL), + 2 (DATA) and + 4 (DCI), and
  looks up instance + 1 (CMD); modem base is 0 (`router/peripheral-qrtr.c`,
  `qrtr_perif_init_subsystem()`). That is exactly the set `mainline/tools/diagsink.c` publishes,
  which is why the sink is enough: diag-router additionally speaks the CNTL protocol, forwards
  DATA to a USB/unix/socket client and handles masks.
- There is no kernel-side diag anywhere upstream, and no sign of anyone proposing one. The one
  precedent for moving a QRTR service into the kernel is the protection domain mapper
  (1ebcde047c54, "soc: qcom: add pd-mapper implementation", Dmitry Baryshkov 2024, with SDM630/636
  support in d4471b988582), and its justification was specific: the userspace implementation
  parsed JSON next to the firmware files and broke with `CONFIG_EXTRA_FIRMWARE` and late mounts.
  A "publish three servers and drop the traffic" driver has none of that, and it would also throw
  away the data a real diag client wants.
- Nobody packages diag: Alpine (and therefore postmarketOS) has `qrtr`, `rmtfs` and `tqftpserv`
  in community but no diag aport, and the pmOS SoC packages pull only `pd-mapper`, `tqftpserv`,
  `msm-modem` and `bootmac` (`device/community/soc-qcom-sdm845/APKBUILD`). Devices that hit this
  are the ones whose WLAN firmware runs on the MSS with this firmware generation.

Recommendation: treat P9 as a userspace service, not a kernel gap. Ship diag-router in the device
package (it also gives a real diag channel for debugging the modem) and keep `diagsink` as the
initramfs stop-gap; record in `notes/parity.md` that this is the upstream-sanctioned answer with
the two lore citations above, rather than an open kernel question.

## P10: Bluetooth only works after ath10k is up

Upstream has since described this exact hardware properly, and all of it is already in our
kernel:

- Dmitry Baryshkov, "power: sequencing: extend WCN driver to support WCN399x device"
  (https://lore.kernel.org/all/20260106-wcn3990-pwrctl-v2-0-0386204328be@oss.qualcomm.com/):
  "they still incorporate a very simple PMU on die. It controls internal on-chip power networks,
  but, most importantly, it also requires a certain start-up procedure (first bring up VDD_IO,
  then bring up other voltages)."
- Pieces: binding `Documentation/devicetree/bindings/regulator/qcom,wcn3990-pmu.yaml`;
  pwrseq support 0eb85f468ef5 ("power: sequencing: qcom-wcn: add support for WCN39xx");
  Bluetooth 9f168e4de5fd ("Bluetooth: qca: enable pwrseq support for WCN39xx devices");
  Wi-Fi afcf3ec615c9 ("wifi: ath10k: snoc: support powering on the device via pwrseq");
  board conversions for qrb2210-rb1, qrb4210-rb2, sdm845-db845c, sm8150-hdk and, most relevant
  here, c81ed57f6139 ("arm64: dts: qcom: sda660-ifc6560: describe WiFi/BT properly"), the same
  SoC family with BT on `blsp2_uart1`.
- What the sequencer gives: one device owns the chip, the order is VDD_IO, then
  vddxo/vddrf/vddch0/vddch1, then the reference clock
  (`pwrseq_qcom_wcn3990_unit_deps`, `drivers/power/sequencing/pwrseq-qcom-wcn.c`), and the
  sequence is reference counted across the `bluetooth` and `wlan` targets, which have no separate
  enable pins on this generation. `hci_qca` uses it when the node has no `enable-gpios`
  (`qca_serdev_probe()`), `ath10k_snoc` when `devm_pwrseq_get(dev, "wlan")` succeeds, in which
  case ath10k keeps only `vdd-0.8-cx-mx` as its own regulator (that one powers part of the SoC,
  not the PMU).
- Matching is by phandle: the sequencer claims the BT device through its `vddio-supply` and the
  Wi-Fi device through its `vdd-1.8-xo-supply`, both of which must point at the PMU's own
  `regulators` sub-node (`pwrseq_qcom_wcn3990_match()`).

How our DT differs from every upstream WCN3990 board:

- No `vddio-supply` on the Bluetooth node. The binding requires it, `hci_qca` requests it
  (`qca_soc_data_wcn3990`: vddio 15 mA, vddxo 80 mA, vddrf 300 mA, vddch0 450 mA), so today it
  silently gets a dummy regulator, and the "VDD_IO first" rule is satisfied only by luck. Stock
  has no VDD_IO rail either, so the chip's VDD_IO is presumably on an always-on 1.8 V rail;
  ifc6560 uses L13A for it, and our L13A is the always-on LPDDR4 I/O rail, which makes it the
  obvious candidate but should be confirmed against the schematic.
- `clocks = <&rpmcc RPM_SMD_RF_CLK1_PIN>` sits on the Bluetooth node. The BT binding describes
  that property as the 32.768 kHz sleep clock, not the 19.2 MHz XO (only
  msm8998-sony-xperia-yoshino does the same thing upstream). The XO belongs to the chip as a
  whole: the SoC-level `wifi` node already votes it as `cxo_ref_clk_pin` (`sdm630.dtsi`), and the
  PMU binding has a `clocks` property for exactly this.
- BT and Wi-Fi vote the same PMIC LDOs independently, and those LDOs have other consumers: L6A is
  also `mdss_dsi0` `vdda-supply` here (stock shares it the same way: the BT PA supply and the DSI
  `vdda-1p2` are the same phandle in `notes/live/live.dts`), and BOB is kept always-on at 3.6 V
  for the hall sensor. So a Bluetooth power cycle only drops part of the chip's rails whenever
  anything else is using them, which is a plausible cause of the observed failure and fits the
  rest of the evidence: with ath10k up nothing is dropped at all and BT power cycles work.
- `Reading QCA version information failed (-110)` is the documented symptom of a power cycle the
  controller did not survive: 0ebcddd8e06e ("Bluetooth: hci_qca: Add delay after power-off pulse",
  Matthias Kaehlcke) fixed the identical message by waiting 10 ms after the power-off pulse.
  Historically the same class of failure on this chip was also traced to UART RFR handling
  (bba79fee7a54, revert of the wcn3990 stability delay).

Recommendation: no driver change, DT only.

- Add a `wcn3990-pmu` node at the root, modelled on `sda660-inforce-ifc6560.dts`:
  `compatible = "qcom,wcn3990-pmu"`, `vddio-supply` (the always-on 1.8 V, L13A unless the
  schematic says otherwise), `vddxo-supply = <&vreg_l9a_1p8>`, `vddrf-supply = <&vreg_l6a_1p3>`,
  `vddch0-supply = <&vreg_l19a_3p3>`, no `vddch1` (this board has none, as stock), the
  `clocks = <&rpmcc RPM_SMD_RF_CLK1_PIN>` vote moved here, and a `regulators` node with
  `ldo0`..`ldo3` named `vreg_pmu_io`, `vreg_pmu_xo`, `vreg_pmu_rf`, `vreg_pmu_ch0`.
- Point the Bluetooth node at the PMU outputs (`vddio`, `vddxo`, `vddrf`, `vddch0`) and delete its
  `clocks` property: with the sequencer, `qca_regulator_enable()` returns early and never enables
  the driver's own `susclk`, so leaving the clock there would drop the XO vote.
- Point `&wifi` at the PMU outputs for `vdd-1.8-xo`, `vdd-1.3-rfa` and `vdd-3.3-ch0`, keeping
  `vdd-0.8-cx-mx-supply = <&vreg_l5a_0p848>` on the SoC rail.
- Nothing needs a new `swctrl-gpios`: db845c and ifc6560 use it, but it only reports the chip's
  clock state, and stock's `bt_wcn3990` node has no such GPIO.
- `CONFIG_POWER_SEQUENCING` must be in `mainline/poke3.config` and `pwrseq-qcom-wcn.ko` in the
  initramfs, otherwise `devm_pwrseq_get()` defers forever and both drivers stop probing.
- Worth knowing while testing: the WCN39xx target data in `pwrseq-qcom-wcn.c` sets
  `pwup_delay_ms = 50` but does not install `post_enable`, so no settle delay is applied after
  power-on for this generation.

This may not be sufficient by itself, since the regulator core already reference counts shared
rails: what the sequencer adds is the ordering, the XO ownership and a single owner for the chip.
If BT still fails after the conversion, the next thing to measure is whether the rails actually
drop.

## What to test on the device

1. P10: convert the DT as above, then with the modem and ath10k not loaded at all:
   `modprobe hci_uart`, `btmgmt power off`, `btmgmt power on`, repeat a few times, and a
   `btmgmt find`. That is the exact case that fails today.
2. P10 diagnosis if it still fails: watch `/sys/kernel/debug/regulator/regulator_summary` and
   `/sys/kernel/debug/clk/clk_summary` across a BT power cycle and see which of L9A, L6A, L19A and
   `rf_clk1` actually go to zero, and whether the display pipeline is what holds L6A.
3. P8: with WoWLAN explicitly disabled, trigger `simulate_fw_crash` (soft and hard) while
   associated and capture the log with `debug_mask` 0x302132; compare with a suspend/resume log.
   The question to answer is whether `wmi command 16387 timeout` happens inside `ath10k_start()`
   (firmware restart is broken) or after the vif and peer are re-added (association restore is
   broken). Everything in P8 depends on that answer.
4. P8, if restarts are broken: retest after the P10 DT change, since a chip that is never really
   power-cycled is a candidate cause for both.
5. P9: replace `diagsink` with diag-router from linux-msm/diag and confirm the modem survives
   WLAN traffic for the same duration; it should, since it publishes a superset of the services.
