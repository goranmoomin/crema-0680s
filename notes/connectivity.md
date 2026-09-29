# Wi-Fi and Bluetooth (WCN3990)

## Stock

- WCN3990 (`HW_VERSION=40050000`), WLAN firmware `WLAN.HL.1.0.1.c2-00744` (`wlanmdsp.mbn`) runs on the modem DSP (MSS); the host side is the out-of-tree `qca_cld3_wlan.ko` over icnss. Tested: connects to a WPA2 AP on 5 GHz at 433 Mbit/s (VHT80, 1 stream).
- MAC address: not in the chip (driver logs `hw_mac is zero`); it is `onyxconfig/mac_address` (`00:2a:62:fa:b1:03`, the serial number `62FAB103` behind the `00:2a` OUI prefix).
- Board data: `bdwlan.bin` (board id 0) on the `modem` partition. Its regdomain is 0x809c (CN).
- Stock diag (the downstream `diagfwd_socket.c`) is a QRTR server for service 0x1001, instances 0 (CNTL), 2 (DATA) and 4 (DCI) for the modem. The modem is the client and publishes its own CMD servers (instances 1, 3) once these exist.
- Bluetooth: `qca,wcn3990` on BLSP2 UART1 (`c1af000`, `/dev/ttyHS0`), supplies L9A (1.8 V core), L6A (1.3 V PA), L19A (3.3 V), BOB pin1 (chip power-down, 3.6 V) and clock RF_CLK1. No VDDIO rail. Firmware `crbtfw21.tlv` and `crnv21.bin` on the `bluetooth` partition.

### Stock disconnect and sleep behaviour

Seen through cld3's WMI command log (`/sys/kernel/debug/WMI0/wmi_command_log`, the last 100 commands; `WMI0/wmi_event_log` for events). IDs are group << 12 | index: vdev 0x5xxx, peer 0x6xxx, WoW 0x13xxx.
- Wi-Fi off (disconnect) on the station vdev: `VDEV_STOP`, `PEER_FLUSH_TIDS`, `PEER_DELETE`, a `VDEV_SET_PARAM`, `VDEV_DOWN`, then `WOW_DEL_WAKE_PATTERN` and `VDEV_DELETE`.
  - So stock stops the vdev before downing it, and deletes the peer after the stop. Mainline ath10k sent `VDEV_DOWN` first, which crashes this firmware (patch 0005 fixes the order; the peer is still deleted before the stop).
  - The firmware itself is shut down about 10 s later by cld3's idle timer (`hdd_psoc_idle_timeout_callback`).
- Deep sleep (`mem`, power key or screen-off timeout) does not use WoW. Onyx's `WirelessUnit.suspendImpl` turns Wi-Fi off first (`WakelockHelper.shouldTurnOffWf`: Wi-Fi is on and the low-power work mode is off; this device's `lowPowerWakelockTimeout` is -1, so it is always off), waits until it is disabled, and turns it back on at wakeup.
  - Tested: Wi-Fi was off (`wifi_on=0`) while asleep, and cld3 then shut the firmware down (`Wlan transitioned (now CLOSED)`); after wakeup it restarted.
  - Bluetooth is handled the same way.
- Light sleep (`freeze`, s2idle about 3 s after the last input; the display keeps its image and the clock still updates on periodic wakes) keeps Wi-Fi connected and uses WoW:
  - suspend: `hdd_suspend_wlan`, `pmo_core_is_wow_applicable: ... enabling wow`, WMI GTK offload (0x19001), hardware data filter (0x3b001), `VDEV_SET_PARAM`, `STA_POWERSAVE_PARAM`, then `WOW_ENABLE` (suspend type `WOW_IFACE_PAUSE_DISABLED`)
  - resume: `WOW_HOSTWAKEUP_FROM_SLEEP`, then the offloads and filter are undone
  - The stock kernel never suspends while USB power is present (`onyx_charging_lock`), so this was seen with the cable unplugged for a minute (12 suspends in that time).
- So mainline's WoWLAN-in-suspend matches stock's light sleep. Stock's deep sleep equivalent is taking Wi-Fi down before suspend, which works on mainline since patch 0005.

## Mainline

Firmware is extracted to `work/firmware/modem` (modem partition) and `work/firmware/bt` (bluetooth partition). `build.sh` puts into the initramfs:
- `mba.mbn`, `modem.*` and `wlanmdsp.mbn` in `/lib/firmware/qcom/sdm636/onyx/crema/`
- `firmware-5.bin` from linux-firmware, and `bdwlan.bin` as `ath10k/WCN3990/hw1.0/board.bin`
- `qca/crbtfw*.tlv` and `qca/crnv*.bin`

It also adds `rmtfs`, `tqftpserv`, `qrtr-lookup`, `wpa_supplicant`, `iw`, `btmgmt`, and the `diagsink` and `rpmsgdrain` tools, plus all kernel modules (decompressed, because busybox modprobe cannot load `.ko.zst`).

### Wi-Fi: works

`wifi-up <ssid> <psk>` (`mainline/initramfs/wifi-up`) runs these steps in order:
1. Creates `/dev/disk/by-partlabel`.
2. Loads qrtr, qrtr-smd, `qcom_pd_mapper` and `rmtfs_mem`.
3. Starts `rmtfs -r -P` (read-only: the modem's EFS writes stay in memory) and `tqftpserv`.
4. Starts `diagsink`.
5. Loads `qcom_q6v5_mss` and starts the remoteproc through sysfs; it does not boot by itself.
6. Loads `ath10k_snoc` and sets the MAC address.
7. Runs wpa_supplicant and `udhcpc -s /bin/udhcpc-script`.

Measured: 5 GHz VHT80 MCS9 (433 Mbit/s link), about 230 Mbit/s TCP from a LAN host (100 MB in 3.5 s), DNS and internet work, and there was no modem crash over several minutes of traffic.

The modem crash fix is `mainline/tools/diagsink.c`. Without host diag servers the modem crashes a few seconds after association with `dog_hb.c:266:Task starvation: diag` (the same crash Dmitry Baryshkov reported for SDA660 in the WiFi series, unsolved there), and then again in `wlan_process` on each recovery. `diagsink` publishes the three diag servers and discards what arrives, which is enough.
- Opening the GLINK `DIAG_*` channels instead (`mainline/tools/rpmsgdrain.c`) is wrong: the modem asserts in `glink_channel_migration.c`.
- A kernel port would be a tiny QRTR diag sink driver, or diag-router in userspace.

Firmware crash on disconnect (fixed, patch 0005):
- Symptom: disconnecting (for example killing wpa_supplicant) or taking the interface down after association made the WLAN firmware crash (`err_qdi.c:459:EX:wlan_process ... PC=b00c9b50`), taking the modem down with it.
- Traced with ath10k debug logging (`debug_mask` 0x302132): the crash comes about 100 ms after `wmi tlv vdev down`, which ath10k sends at disassoc while the station vdev is still started (the vdev is stopped later, when the channel context is released).
- Ruled out with debug parameters in the driver:
  - removing the keys before the peer delete
  - the TXBF and TX-power updates after vdev down
  - power save
  - cutting the rails
  - the QMI `WLAN_MODE_OFF` request (my first guess: the test that seemed to confirm it was invalid, because the interface never connected)
- Sending `vdev down` after `vdev stop` avoids it. Stock also only destroys vdevs on Wi-Fi off, and shuts the firmware down 10 s later on an idle timer (`hdd_psoc_idle_timeout_callback`, then `cds_post_disable` sends a pdev suspend, WMI/HTC stop, then the icnss power off).
- Patch 0005 adds a WCN3990 hw_params flag (`sta_vdev_down_after_stop`). Tested: disconnect, interface down/up, reconnect, DHCP and ping, repeatedly, with no crash.

Still crashing: suspend without WoWLAN.
- mac80211 then stops the device in suspend and, on resume, restarts the firmware and restores the association without reconnecting. The firmware crashes during that restore (after a `wmi command 16387 timeout`), the same pattern as the old crash-recovery loops.
- Resume itself now completes, but Wi-Fi ends up disabled.
- Workaround, kept in `wifi-up`: enable WoWLAN (`iw phy phy0 wowlan enable disconnect magic-packet`). mac80211 then suspends through `ath10k_wow_op_suspend` and the firmware keeps running. Tested: s2idle for about 60 s with an RTC wake, still associated afterwards, pings work.

Notes:
- `ath10k_snoc` warns `vdd-3.3-ch1 not found` (stock has no ch1 supply either).
- The ath10k board-2.bin from linux-firmware is not used; the device's own `bdwlan.bin` is loaded as `board.bin`.
- Qualcomm's `qcom,snoc-host-cap-8bit-quirk` and `qcom,no-msa-ready-indicator` from `sdm630.dtsi` are needed and already there.
- The modem publishes the usual services (sysmon, rmtfs client, TFTP client, service registry, thermal, time, ATH10k WLAN firmware service 69).

### Bluetooth: works once ath10k is up

DT: `&blsp2_uart1` with `qcom,wcn3990-bt`, stock's supplies and `clocks = <&rpmcc RPM_SMD_RF_CLK1_PIN>`, plus alias `serial1 = &blsp2_uart1`. Without the alias both UARTs get line 0 and the BT UART probe fails with -EINVAL.

- First power-up at probe works: firmware `crbtfw21.tlv` and `crnv21.bin` download, and the controller comes up (product 0x0a, SoC 0x40020140, ROM 0x201).
- The controller comes up unconfigured: WCN3990 has no BD address. Stock has none either; its HAL logs `No preset BDA!` and generates `22:22:5A:C2:42:65` into `persist.vendor.service.bdroid.bdaddr`. On mainline the DT sets `local-bd-address` to that address (btqca honours it), so the controller comes up configured.
- Every later power cycle (reconfiguration, auto power-off, `btmgmt power off/on`) needs the WLAN side to be up. Once the modem runs and `ath10k_snoc` has done its QMI handshake, BT works fully, even with `wlan0` down: power on, LE on, and a 15 to 20 s `btmgmt find` sees 78 to 86 devices; power cycles work.
- Without that, power-ups after the first fail with `Reading QCA version information failed (-110)` and hardware error 0x91.
- Ruled out as causes:
  - the RF_CLK1 vote (now in the DT, as stock)
  - BOB at 3.6 V (stock raises BOB through `bob_pin1` while BT is on; mainline now keeps BOB at 3.6 V)
  - L5A (CX/MX)
  - the modem running alone without ath10k
- So the WLAN firmware brings up something in the WCN3990 that BT needs. Stock's icnss does that handshake at every boot even with Wi-Fi off. Practical rule: run `wifi-up` (without arguments it stops after loading ath10k) before `modprobe hci_uart`.
- Stock with BT on and WLAN off enables L9A (1.8 V), L6A (1.304 V), L19A (3.312 V) and `pm660l_bob_pin1` at 3.6 V; L5A stays off.
- One `rmmod hci_uart` after failed power cycles was followed by a full hang (no ping, shell or reset; ramoops shows nothing after the BT errors). Init now arms the APSS watchdog for this case.
