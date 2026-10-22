# USB host / OTG (parity gap P12)

Goal: host mode with VBUS out when an OTG adapter is attached, peripheral otherwise, described in DT the way mainline wants it. Mainline today is `dr_mode = "peripheral"` on `&usb3_dwc3` (`mainline/sdm636-onyx-poke3.dts`), so the port is gadget-only.

The connector is USB-C and there is no ID pin on this board, so everything hangs off the PM660 charger's Type-C block.

## Stock

Type-C detection (PM660 SMB2, charger base 0x1000):
- `qcom,qpnp-smb2` (`CONFIG_QPNP_SMB2=y`, `notes/live/config.txt:2407`) owns the whole SMB2 block. The Type-C CC logic lives inside the USBIN peripheral at 0x1300, whose last interrupt is `type-c-change` (`notes/live/live.dts:2599`); there is no separate Type-C peripheral.
- Registers (msm-4.4 `drivers/power/supply/qcom/smb-reg.h`, `USBIN_BASE 0x1300`): `TYPE_C_STATUS_1 0x130B` (Rp seen as UFP), `TYPE_C_STATUS_2 0x130C` (Rd/Ra seen as DFP), `TYPE_C_STATUS_4 0x130E` (`UFP_DFP_MODE_STATUS`, `TYPEC_VBUS_STATUS`, `TYPEC_DEBOUNCE_DONE_STATUS`, `CC_ORIENTATION`), `TYPE_C_INTRPT_ENB_SOFTWARE_CTRL 0x1368` (role command bits `UFP_EN_CMD` BIT(2), `DFP_EN_CMD` BIT(1), `TYPEC_DISABLE_CMD` BIT(0), plus VCONN control).
- The port runs as a hardware DRP: `smb2_post_init()` writes `TYPEC_POWER_ROLE_CMD_MASK = 0` ("configure power role for dual-role", `qpnp-smb2.c`), and shutdown forces `UFP_EN_CMD_BIT`. Role commands go through `smblib_set_prop_typec_power_role()` (`smb-lib.c`), which also toggles the PBS workaround register `TM_IO_DTEST4_SEL` (`TYPEC_PBS_WA_BIT` is set for both PMI8998 and PM660 in `smb2_chg_config_init()`).

VBUS output (OTG boost):
- `qcom,otg@1100` with the `otg-fail`, `otg-overcurrent`, `otg-oc-dis-sw-sts` and `testmode-change-detect` interrupts, and the `qcom,smb2-vbus` / `qcom,smb2-vconn` regulators registered by `smb2_init_vbus_regulator()` / `smb2_init_vconn_regulator()` (`notes/live/live.dts:2587`, `:2615`, `qpnp-smb2.c`).
- Registers: `CMD_OTG 0x1140` bit 0 `OTG_EN`, `OTG_CURRENT_LIMIT_CFG 0x1152` (3 bits), `OTG_CFG 0x1153` bit 1 `OTG_EN_SRC_CFG` (software vs hardware control), `OTG_STATUS 0x1109` bit 3 `BOOST_SOFTSTART_DONE`, `OTG_ENG_OTG_CFG 0x11C0` bit 0 `ENG_BUCKBOOST_HALT1_8_MODE` (`smb-reg.h`).
- The OTG current limit is 250 mA minimum, 250 mA step, 2 A maximum, default 1.5 A (`smb2_params.otg_cl` and `chg->otg_cl_ua = MICRO_1P5A` in `qpnp-smb2.c`). Stock's DT does not override `qcom,otg-cl-ua`, so 1.5 A.
- PM660 needs the OTG start workaround: `smb2_chg_config_init()` sets `OTG_WA` for `PM660_SUBTYPE`, so `_smblib_vbus_regulator_enable()` goes through `smblib_enable_otg_wa()`, which enables the boost at 250 mA, 500 mA, 1 A and 1.5 A in turn and waits for `BOOST_SOFTSTART_DONE` before restoring the real limit (`smb-lib.c`). `smb2_init_hw()` also sets a slow OTG soft start in `DC_ENG_SSUPPLY_CFG2 0x14C1` (`ENG_SSUPPLY_IVREF_OTG_SS_MASK = OTG_SS_SLOW`).
- VBUS leaves through USBIN; there is no board-level load switch or OTG enable GPIO anywhere in `notes/live/live.dts`.

USB PD:
- `qcom,usb-pdphy@1700` (`qcom,qpnp-pdphy`) with 7 PD interrupts, `vdd-pdphy-supply` = PM660 L7 (phandle 0x7b, `notes/live/phandles.txt:123`), `vbus-supply` = `qcom,smb2-vbus`, `vconn-supply` = `qcom,smb2-vconn`, `qcom,default-sink-caps = <5000 3000 9000 3000>` (`notes/live/live.dts:2630`). `CONFIG_USB_PD=y`, `CONFIG_USB_PD_POLICY=y`.
- The policy engine is msm-4.4 `drivers/usb/pd/policy_engine.c`. It reads `POWER_SUPPLY_PROP_TYPEC_MODE` from the charger psy in `psy_changed()` and maps SOURCE_* to PR_SINK and SINK/SINK_POWERED_CABLE to PR_SRC; as a source it does `regulator_enable(pd->vbus)` (`pd->vbus = devm_regulator_get(parent, "vbus")`), i.e. the charger's OTG boost.

How roles reach dwc3:
- `ssusb@a800000` (`qcom,dwc-usb3-msm`) has `extcon = <0x176>`, and phandle 0x176 is `qcom,usb-pdphy@1700` (`notes/live/live.dts:8913`, `notes/live/phandles.txt:374`). The policy engine registers that extcon on the parent node and drives `EXTCON_USB`, `EXTCON_USB_HOST`, `EXTCON_USB_CC` and `EXTCON_USB_SPEED` from `start_usb_host()` / `start_usb_peripheral()` (mutually exclusive USB vs USB_HOST).
- `CONFIG_USB_DWC3_DUAL_ROLE=y`, `CONFIG_USB_XHCI_HCD=y`, no extcon GPIO driver (`CONFIG_EXTCON_USB_GPIO is not set`), `notes/live/config.txt:3634`, `:4457`.
- Live evidence: `usbpd usbpd0: Type-C Source (high - 3.0A) connected` (`notes/live/dmesg.txt:1148`), from `psy_changed()`'s `POWER_SUPPLY_TYPEC_SOURCE_HIGH` branch. `qpnp-pdphy ...: usbpd_create failed: -517` at `:860` is just the probe deferral before the charger exists.
- No ID pin: `qcom,misc@900` on PM660 is the plain `qcom,qpnp-misc` revid block with no `usb_id`/`usb_vbus` interrupts (`notes/live/live.dts:2259`), and TLMM 58 (the only "usbplug-cc" GPIO) belongs to the disabled `qcom,dp_ctrl@c990000` node (`:12174`, `:14533`).

## What mainline has today (7.2.3, `qcom-sdm660-7.2.y`)

- No driver for the SMB2 (gen1) Type-C block. `drivers/usb/typec/tcpm/qcom/` matches only `qcom,pm8150b-typec` and `qcom,pmi632-typec`, and its port backend uses the later standalone Type-C peripheral layout (`TYPEC_SNK_STATUS_REG 0x06`, `TYPEC_MISC_STATUS_REG 0x0B`, `TYPEC_MODE_CFG_REG 0x44` relative to 0x1500), which does not match PM660's 0x1300 layout.
- The PD PHY backend (`qcom_pmic_typec_pdphy.c`) is the same hardware as PM660's 0x1700 block, so it is reusable as is (stated in the in-flight series, see below).
- `qcom_smbx` (our charger driver) has no Type-C and no VBUS regulator. Its init sequence leaves a FIXME: "By default configure us as an upstream facing port. FIXME: This will be handled by the type-c driver", and it writes `TYPE_C_INTRPT_ENB_SOFTWARE_CTRL` with the role bits cleared (that is DRP, not UFP: downstream maps 0 to `POWER_SUPPLY_TYPEC_PR_DUAL`), `VCONN_EN_SRC_BIT` set, and `OTG_CFG` `OTG_EN_SRC_CFG_BIT = 0` ("Configure VBUS for software control"). It never writes `CMD_OTG`, so VBUS is never sourced.
- Upstream VBUS regulator: `drivers/regulator/qcom_usb_vbus-regulator.c` with `qcom,pm8150b-vbus-reg` (and pm4125/pm6150/pm7250b/pmi632 fallbacks). Its `CMD_OTG 0x40`, `OTG_CURRENT_LIMIT_CFG 0x52`, `OTG_CFG 0x53` offsets and the `OTG_EN_SRC_CFG` bit are identical to SMB2's OTG peripheral, but its current table is 500 mA to 3 A in 500 mA steps, while SMB2 is 250 mA to 2 A in 250 mA steps, and it has neither the PM660 soft-start ramp nor the `OTG_ENG_OTG_CFG` halt-mode bit. So it is close prior art, not a drop-in.
- Extcon providers that exist: `extcon-qcom-spmi-misc` (`qcom,pm8941-misc`, USB ID / VBUS interrupts of the PMIC misc block, only used by `pm8916.dtsi`) and `linux,extcon-usb-gpio` and `gpio-usb-b-connector` (`usb-conn-gpio`). All of them need an ID or VBUS GPIO/interrupt that this board does not have.
- dwc3 role sources: `dwc3_drd_init()` prefers `usb-role-switch` (then `dwc3_setup_role_switch()`, with `allow_userspace_control = true`), else an `extcon` phandle. `extcon` is still documented in `snps,dwc3-common.yaml`, and a `port` or `ports` graph node for the role switch is documented there too.
- How other SDM630/660/MSM8998 boards do it:
  - upstream `msm8998-mtp.dts:433`: `dr_mode = "host"; /* Force to host until we have Type-C hooked up */`
  - upstream `sda660-inforce-ifc6560.dts`: `usb2_dwc3` is `dr_mode = "host"` (Type-A), `usb3_dwc3` is peripheral with `extcon = <&extcon_usb>` where the extcon is `linux,extcon-usb-gpio` with `id-gpios = <&tlmm 58 ...>`; same pattern in `msm8998-fxtec-pro1.dts` (TLMM 38).
  - in the sdm660-mainline fork, the same `linux,extcon-usb-gpio` with `id-gpios = <&tlmm 58 ...>` is copied into sdm630-nokia-pl2, sdm636-asus-x00td, sdm636-motorola-beckham, sdm660-vsmart-zangyapro, sdm660-xiaomi-jasmine/jason/platina, all with the comment "Until we hook up type-c detection, we have to stick with this".
  - upstream `pm660.dtsi` / `pmi8998.dtsi` have neither a `typec` node nor a VBUS regulator.
- So nobody upstream does Type-C role switching on this PMIC generation yet, and the extcon-ID trick that the fork's phones use is not available here.
- Kernel config is already fine: `sdm660_defconfig` has `CONFIG_USB_DWC3_DUAL_ROLE=y`, `CONFIG_USB_ROLE_SWITCH=y`, `CONFIG_TYPEC=y`, `CONFIG_TYPEC_TCPM=y`, `CONFIG_TYPEC_QCOM_PMIC=y`, `CONFIG_USB_XHCI_PLATFORM=y` (verified in the build's `.config`). Nothing to add to `mainline/poke3.config`.

## In flight

[PATCH RFC 00/12] "Qualcomm Type-C support for 1st generation", David Heidelberg and Alexey Minnekhanov, 2026-09-26, https://lore.kernel.org/all/20260926-typec-v1-0-31adc19f32c6@ixit.cz/ :
- `usb: typec: qcom: Add gen1 Type-C port support` adds `qcom_pmic_typec_port_gen1.c`: the CC logic at USBIN base 0x1300, a single aggregate `type-c-change` interrupt whose handler re-reads `TYPEC_STATUS_4`, `get_cc()` returning -EBUSY until the hardware reports tCCDebounce done, source Rp limited to default/1.5 A, and the `TM_IO_DTEST4_SEL` PBS workaround on every power role change. The PD PHY at 0x1700 reuses `pm8150b_pdphy_res` unchanged.
- `dt-bindings: usb: Add Qualcomm 1st-gen PMIC Type-C` adds `qcom,pmic-typec-gen1.yaml` with `qcom,pm660-typec` / `qcom,pmi8998-typec`, `reg = <0x1300>, <0x1700>`, nine interrupts (`type-c-change` plus the eight PD PHY ones including `fr-swap`), required `vdd-pdphy-supply` and a required `connector` subnode.
- `arm64: dts: qcom: pm660: Add USB Type-C port controller node` (by Alexey Minnekhanov) adds a disabled `pm660_typec: typec@1300` to `pm660.dtsi`; the pmi8998 patch is the same for `pmi8998.dtsi`.
- Board patches (sdm845 oneplus/shift/google, sdm670 google) switch `&usb_1_dwc3` from `dr_mode = "peripheral"` to `dr_mode = "otg"; usb-role-switch;` and graph-link the dwc3 HS endpoint to the connector's `port@0`.
- VBUS is explicitly out of scope in v1: the cover letter says "VBUS support will be added in a follow-up series ... Supporting VBUS will likely require refactoring parts of the SMBX charger support". The gen1 port driver does take an optional `vbus` regulator from the connector node (`devm_of_regulator_get_optional(dev, connector, "vbus")`) and wires `tcpc.set_vbus`, so a board that provides `vbus-supply` can source.
- Review state (RFC, not merged): Dmitry Baryshkov asks whether the PMIC TCPM driver should become a composite driver because the charger and the Type-C block share the same register region, and notes "it might be better to sort that out from the beginning"; Bryan O'Donoghue would rather land the TCPM part first. The "gen1" name is also disputed: Dmitry says "Just use PMIC name, please" (https://lore.kernel.org/all/lbi4udyoro3757veeshhm2ou7ocx4ykwr444ljdpx6na7vjrlv@ud7z6vk7ggmm/). Expect the compatible to stay `qcom,pm660-typec` but the file/driver naming to change.

sdm660-mainline PR #214 "pm660 typec usbpd" (open, branch `alexeymin/7.2-pm660-typec-usbpd`, based on our `qcom-sdm660-7.2.y`), https://github.com/sdm660-mainline/linux/pull/214 : the eight FROMLIST patches above plus the missing VBUS half:
- `power: supply: qcom_smbx: add PM660 VBUS regulator` adds a `vbus` regulator (of_match "vbus", fixed 5 V) to the charger driver with the full downstream start sequence: suspend USBIN (`USBIN_CMD_IL` bit 0), set `ENG_BUCKBOOST_HALT1_8_MODE`, then the 250 mA / 500 mA / 1 A / 1.5 A ramp waiting for `BOOST_SOFTSTART_DONE`, and `DC_ENG_SSUPPLY_CFG2 = OTG_SS_SLOW` at registration. It is registered only for `qcom,pm660-charger` and only when the DT has a `vbus` child.
- `WIP: arm64: dts: qcom: pm660: add vbus-regulator` puts `pm660_vbus_vreg: vbus { ... }` inside `pm660_charger`, with the commit message admitting "It is currently unknown whether it's more correct to have it as subnode of charger node or as separate device on the PMIC".
- The lavender and clover (Mi Pad 4) board patches delete the `linux,extcon-usb-gpio` node, enable `pm660_typec` with `vdd-pdphy-supply = <&vreg_l7b_3p125>` and a `usb-c-connector` (`power-role = "dual"`, `try-power-role = "sink"`, `vbus-supply = <&pm660_vbus_vreg>`, a `port { endpoint }` to dwc3), and set `dr_mode = "otg"; usb-role-switch;` plus a `port { usb_dwc3_hs_out: endpoint }` on `&usb3_dwc3`.
- Credited prior art: https://github.com/northbridgetechnology/pixel3axl-usbc-role-switching (PMI8998 on sdm670).

Note that the stock supply choice matches: `vdd-pdphy-supply` is PM660 L7, which our DTS already uses as `qusb2phy0`'s `vdda-phy-dpdm-supply` (`vreg_l7b_3p125`).

## Recommendation

Use TCPM through the PM660 Type-C block, which is the only mainline-shaped source of roles on a board with no ID pin, and the direction upstream is already going. Concretely:

1. Carry the eight FROMLIST patches from PR #214 (RFC v1 of the lore series) as `mainline/patches/00xx-*`, unchanged, so they rebase onto the next respin. They apply to our branch by construction.
2. Carry the two VBUS patches from the same PR (qcom_smbx `vbus` regulator plus the `qcom,pmi8998-charger.yaml` binding hunk) as local patches, marked as not-yet-upstream. Before sending anything upstream, fix two things that the PR's version gets wrong for a 1500 mAh e-reader: expose `.set_current_limit`/`.get_current_limit` over the real SMB2 table (250 mA minimum, 250 mA step, 2 A maximum) instead of hardcoding 1.5 A, so `regulator-max-microamp` in DT caps the boost; and keep the `DC_ENG_SSUPPLY_CFG2` and `OTG_ENG_OTG_CFG` writes inside the charger driver, since those registers are outside the 0x1100 OTG peripheral and therefore cannot be described by a standalone `usb-vbus-regulator@1100` node the way `pm8150b.dtsi` does. That is also the honest answer to the "subnode or separate device" question in the PR: subnode of the charger.
3. DT, in `mainline/sdm636-onyx-poke3.dts` only (no `sdm630.dtsi` change needed: the dwc3 role-switch graph can be a single `port`):

       &pm660_typec {
               vdd-pdphy-supply = <&vreg_l7b_3p125>;

               status = "okay";

               connector {
                       compatible = "usb-c-connector";
                       label = "USB-C";

                       power-role = "dual";
                       data-role = "dual";
                       try-power-role = "sink";
                       self-powered;

                       vbus-supply = <&pm660_vbus_vreg>;

                       source-pdos = <PDO_FIXED(5000, 900, PDO_FIXED_DUAL_ROLE |
                                                PDO_FIXED_USB_COMM | PDO_FIXED_DATA_SWAP)>;
                       sink-pdos = <PDO_FIXED(5000, 3000, PDO_FIXED_DUAL_ROLE |
                                              PDO_FIXED_USB_COMM | PDO_FIXED_DATA_SWAP)>;
                       op-sink-microwatt = <2500000>;

                       port {
                               pm660_typec_hs_in: endpoint {
                                       remote-endpoint = <&usb_dwc3_hs_out>;
                               };
                       };
               };
       };

       &pm660_vbus_vreg {
               regulator-max-microamp = <500000>;   /* with step 2 above */
               status = "okay";
       };

       &usb3_dwc3 {
               dr_mode = "otg";
               usb-role-switch;

               port {
                       usb_dwc3_hs_out: endpoint {
                               remote-endpoint = <&pm660_typec_hs_in>;
                       };
               };
       };

   plus `#include <dt-bindings/usb/pd.h>`. Keep the sink PDO list at 5 V only: unlike the lavender patch, do not advertise a 9 V sink PDO, because `qcom_smbx` has HVDCP disabled and nothing configures the charger for a high-voltage input (`notes/power.md`), and stock itself forces 5 V on this device (`CONFIG_ONYX_BAD_USB_CHARGING_ENABLE`). 500 mA of OTG boost is the conservative start for a 1500 mAh cell; raise it if a device needs more.
4. Expect no new kernel config. `CONFIG_TYPEC_QCOM_PMIC` is already built in.

Known risks to watch:
- The charger driver and the Type-C driver write the same registers. `qcom_smbx`'s init sequence touches `TYPE_C_INTRPT_ENB_SOFTWARE_CTRL` (role bits and VCONN) and `OTG_CFG`, and runs whenever the module is loaded, which on our initramfs is after boot. If `qcom_smbx` is (re)loaded while TCPM has a contract, the role bits get reset to DRP under TCPM. This is exactly Dmitry's composite-driver objection; for bring-up just load the charger before the Type-C driver probes, or build both in.
- `dwc3-qcom-legacy` sets the QSCRATCH VBUS override (`LANE0_PWR_PRESENT`) at probe for any `dr_mode != host` and only clears it from an extcon notifier, so with `usb-role-switch` it stays set in host mode. The same is true for the already-posted sdm845 boards, so it is apparently harmless, but it is the first thing to check if host mode enumerates nothing.
- Our USB GDSC retention patch 0004 matters more once host mode exists: a suspend with an attached device must not lose the glue's QSCRATCH setup (`notes/power.md`).
- Whether the OTG boost path is actually populated on this board cannot be checked from the DT alone (stock's `qcom,otg@1100` and `qcom,smb2-vbus` come from the Qualcomm reference DT). The first host test with a bus-powered device answers it.

Test plan (the gadget shell disappears in host mode, so plan around it):
1. `touch /tmp/no-usb-reboot` first: init reboots to stock after 5 minutes without a configured gadget host (`notes/mainline.md`).
2. With nothing attached: `dmesg | grep -i -e typec -e tcpm`, `ls /sys/class/typec/`, `cat /sys/class/typec/port0/{power_role,data_role,power_operation_mode}`, `cat /sys/class/usb_role/a800000.usb-role-switch/role` (expect `device`), and the TCPM state log in `/sys/kernel/debug/tcpm-*`.
3. Plug the Mac: expect the port to stay sink, `power_role` `sink`, charging unchanged. Re-check the charger registers against `notes/power.md` (`0x1061 = 0x1e`, `0x1070 = 0x73`, `0x1370`), since TCPM now also drives `USBIN` state.
4. Plug an OTG adapter with a bus-powered device (USB stick or keyboard): expect `usb_role` to become `host`, `xhci-hcd` to register, the device to enumerate at high speed, and `cat /sys/class/regulator/*/name | grep vbus` plus that regulator's `state` to read `enabled`. Since the gadget is gone, read the result after unplugging, or over Wi-Fi (`wifi-up`, telnet 172.16.42.1 does not survive the role switch: the NCM gadget goes away too, so prefer Wi-Fi or just read `dmesg` after unplug).
5. Unplug: expect the role to fall back to `device`, the ACM shell and NCM to come back, and no OTG overcurrent or boost-start errors in `dmesg`.
6. Regressions: battery drain check with the boost on for a few minutes (the boost draws from VPH_PWR), one `mem` suspend/resume cycle with an OTG device attached, and one with the charger attached.
7. Interim, without any of the driver patches: setting only `dr_mode = "otg"; usb-role-switch;` on `&usb3_dwc3` still registers a userspace-controllable role switch (`allow_userspace_control = true` in `dwc3_setup_role_switch()`), so `echo host > /sys/class/usb_role/a800000.usb-role-switch/role` can be used with a self-powered hub to prove the host path (xHCI, PHY, clocks) before any VBUS work.
