# CPU frequency scaling (P3)

Why the Gold cores sit at 600 MHz and the Silver at 1.38 GHz on mainline, what stock
does instead, what upstream has (nothing, twice over), and how to get DVFS without
cooking the SoC.

Sources: live DT `notes/live/live.dts` (OSM node line 4441, CPRh nodes 7600 and 7665),
stock boot log `notes/live/dmesg.txt:222-280`, stock config `notes/live/config.txt:2745-2751,4258`,
msm-4.4 CAF source (`clo/la/kernel/msm-4.4`, branch `LA.UM.7.2.c28`, the device runs
4.4.194: `drivers/clk/qcom/clk-cpu-osm.c`, `drivers/regulator/cprh-kbss-regulator.c`,
`drivers/regulator/cpr3-regulator.c`, `Documentation/devicetree/bindings/regulator/cprh-kbss-regulator.txt`),
mainline tree `~/linux` in `crema-build` (sdm660-mainline `qcom-sdm660-7.2.y`, Linux 7.2.3),
lore.kernel.org, and sdm660-mainline PR #239.

## Summary

- DVFS on SDM630/636/660 is done by two hardware blocks: OSM (Operating State Manager,
  frequency, one instance per cluster inside APCS) and CPRh (Core Power Reduction
  Hardened, voltage, one controller per cluster) which drives the PMIC through the
  L2 SAW PVC port. Neither is set up by the bootloader on this generation: the OS has
  to write the OSM lookup table, the CPRh corner table, the APM thresholds and then
  flip both enable bits. From SDM845 onwards XBL/TZ does all of this, which is why
  mainline's `qcom-cpufreq-hw` is only a p-state writer.
- Mainline 7.2 has nothing for this: no OSM driver, no CPR3/CPR4/CPRh driver
  (`drivers/pmdomain/qcom/cpr.c` only matches `qcom,qcs404-cpr`, cpr.c:1710), and
  `qcom-cpufreq-hw` only knows the SDM845-and-later register layout
  (qcom-cpufreq-hw.c:402-441). MSM8998, which is the same CPUSS silicon, has no
  cpufreq upstream either.
- Two upstream series would have fixed this and both stalled, not rejected:
  AngeloGioacchino Del Regno's "cpufreq-qcom-hw: Implement full OSM programming" (v6,
  2021) and the CPR3/CPR4/CPRh driver series, taken over by Konrad Dybcio and last
  posted as v15 in July 2024, which Ulf Hansson said looked okay subject to a resend.
- Recommended path: rebase the v15 CPRh driver, add SDM660 fuse data, run it
  open-loop first, then program the OSM from the OPP table (own driver or a new
  `qcom-cpufreq-hw` compatible with its own schema, as Rob Herring asked). Gate every
  step on reading back what the hardware did, and never write a voltage above the
  fused per-corner ceiling.

## 1. How DVFS works on this SoC

### 1.1 Blocks

- APC PLLs: one per cluster, `pwrcl_pll` at 0x17916000 and `perfcl_pll` at 0x17816000
  (live.dts:4443). Frequency = L value * 19.2 MHz. Below the PLL minimum
  (`PLL_MIN_LVAL` 43, clk-cpu-osm.c:132) the cluster runs off `hmss_gpll0_clk_src`,
  which mainline models at 300 or 600 MHz (gcc-sdm660.c:634-652).
- OSM: a sequencer plus a 40-row LUT per cluster in the APCS window at 0x179c0000
  (pwrcl) and 0x179c0000 + 0x2000 (perfcl); the stride comes from
  `OSM_CORE_TABLE_SIZE 8192` (clk-cpu-osm.c:115, clk_osm_resources_init). The OS picks
  a row by writing its index to `DCVS_PERF_STATE_DESIRED` 0x1F10 (clk_osm_set_rate);
  the hardware then drives the PLL/GFMUX and asks CPRh for the matching voltage, and
  also reacts on its own to core-count changes, droop, power collapse and WFx through
  its FSMs.
- CPRh: `cprh-ctrl@179c8000` (apc0/pwrcl) and `cprh-ctrl@179c4000` (apc1/perfcl)
  (live.dts:7600, 7665). It holds a per-corner register with the open-loop voltage,
  the floor voltage, an RO select, a quotient delta and a per-corner
  "disable closed loop" bit (`CPRH_REG_CORNER`, cpr3-regulator.c
  `cpr3_regulator_init_cprh_corners`). Voltages are encoded in steps of
  `qcom,voltage-step` = 4000 uV above `qcom,voltage-base` = 400000 uV (live.dts:7623-7624).
  `CPRH_REG_CTL` bit 0 (`CPRH_CTL_OSM_ENABLED`) is what connects the OSM to CPR
  ("Enable OSM block interface with CPR", cpr3-regulator.c:1397).
- Delivery to the PMIC is through the L2 SAW PVC interface in mV
  (`qcom,cpr-saw-use-unit-mV`, live.dts:7625; binding text: "the unit used in SAW PVC
  interface is mV"). The SAW blocks are at 0x17912000 (silver L2) and 0x17812000
  (gold L2); their PMIC status registers 0x179_2c18 are in the CPR panic list
  (live.dts:7627, 7692). Mainline already supports these SAWs:
  `qcom,sdm660-gold-saw2-v4.1-l2` and `-silver-` in drivers/soc/qcom/spm.c:478-481.
- APM (Array Power Mux) switches the CPU arrays between VDD_APC and VDD_MX around
  `qcom,apm-threshold-voltage` = 872000 uV (live.dts:4478, and the same value plus
  crossover 872000 and hysteresis 20000 in both CPRh nodes). Its control and status
  registers are at 0x179d0004/0x179d000c (pwrcl) and 0x179d0010/0x179d0018 (perfcl).
- MEM ACC: each LUT row carries a MEM ACC level 1..3 in its spare field; the OSM is
  told the two corner pairs where the level changes (`clk_osm_program_mem_acc_regs`).
  This board has no `qcom,*-apcs-mem-acc-*` properties, so the values come from TZ.
- LMh: `qcom,msm-hw-limits` children of the OSM node, IRQs SPI 37 and 38
  (live.dts:4491-4505). Hardware thermal/current limiting, equivalent to the LMh
  interrupt support `qcom-cpufreq-hw` has for later SoCs.

### 1.2 What the kernel has to write (msm-4.4, this board's config)

`CONFIG_CLOCK_CPU_OSM=y` plus `CONFIG_REGULATOR_CPR3=y`, `CONFIG_REGULATOR_CPRH_KBSS=y`
(config.txt:4258, 2747-2751). Order, from `clk_cpu_osm_driver_probe`:

1. CPRh probes first and computes per-corner open-loop voltages from QFPROM, then
   programs `CPRH_REG_CORNER(i)` and enables the loop. The OSM driver reads the
   results back with `regulator_list_corner_voltage()` per virtual corner
   (`clk_osm_resolve_open_loop_voltages`), i.e. the OSM LUT voltage column is derived
   from CPRh, not independent of it.
2. Read the speed bin from the efuse at 0x784130 bits 29-31 (shift 29, mask 0x7,
   clk-cpu-osm.c:229-232) and pick `qcom,{pwrcl,perfcl}-speedbin<N>-v0` from DT.
3. Write 40 rows per cluster, 32 bytes apart (`clk_osm_setup_hw_table`):
   INDEX 0x1150+i*32, FREQ 0x1154 (the row's freq_data), VOLT 0x1158
   (`virtual_corner << 16 | open_loop_mV`), OVERRIDE 0x115C, SPARE 0x1164. Rows past
   the end of the table repeat the last entry.
4. Policy: core-count/hysteresis (`SPM_CC_*`), LLM frequency and voltage voting,
   boost/safe/PS/droop/WFx/PC FSM timers (`clk_osm_set_cc_policy`,
   `clk_osm_set_llm_*_policy`, `clk_osm_setup_fsms`), cycle counter 0x1F00 with the
   OSM-to-XO ratio.
5. APM crossover/threshold corners and the MEM ACC corner pairs. With TZ present these
   go through `scm_io_write` (SEQ_REG 15/31/55-58/72/76/32); only with
   `qcom,osm-no-tz` does the kernel also load the sequencer microcode and the
   PLL/GFMUX/ITM handoff registers itself (`clk_osm_do_additional_setup`,
   `clk_osm_setup_sequencer`). This board's DT has no `qcom,osm-no-tz`
   (live.dts:4441-4495), so stock assumes TZ did the microcode.
6. Set index 0 (300 MHz), write 1 to ENABLE 0x1004 per cluster, then set the boot
   rates (1401.6 MHz pwrcl, 1747.2 MHz perfcl for a plain `qcom,clk-cpu-osm`;
   1382.4/1670.4 for the `-sdm630` compatible), and finally register an OPP table and
   the `qcom,msm-cpufreq` driver on top.

### 1.3 What the bootloader leaves, and what mainline sees

Mainline has no consumer of any of this, so the CPUs keep whatever XBL set: the
boot (Silver) core at 1382.4 MHz = 72 * 19.2 MHz from the pwrcl PLL, and the Gold
cluster at 600 MHz, which is `hmss_gpll0_clk_src` undivided through the APCS RCG,
i.e. the perfcl PLL is not in use. Neither 1382.4 nor 600 MHz is a LUT row for speed
bin 3, which is consistent with the OSM not running. The numbering in
`notes/mainline.md` (Silver = cpu0, 5-7; Gold = cpu1-4) follows from the boot CPU
being physical 0 (Silver) and taking logical 0, while sdm630.dtsi lists the perf
cluster first (cpu@100 at sdm630.dtsi:61, cpu@0 at :126).

On whyred (SDM636, same OSM) ENABLE and FREQ read back as zero before Linux touches
them (PR #239 driver header comment). Read 0x179c1004 and 0x179c3004 on this device
before writing anything: whyred reads 1 there only after its driver runs.

### 1.4 This device's numbers (speed bin 3, CPR fuse revision 2)

`cprh_kbss_read_fuse_data: apc0_pwrcl_corner: speed bin = 3` and the same for apc1
(dmesg.txt:222, 235), with `clk-cpu-osm ... using pwrcl/perfcl speed bin 3 and
pvs_ver 0` (dmesg.txt:262-263).

LUT, `qcom,pwrcl-speedbin3-v0` (live.dts:4451), decoded as
freq / freq_data / L value / source / core count / MEM ACC level / virtual corner.
Field layout per the upstream patch: L value bits 7:0, core count bits 18:16,
PLL post-div bits 25:24, source bits 27:26 (`LUT_SRC_8998`, `LUT_PLL_DIV` in the v6
OSM patch).

| pwrcl | freq_data | L | src | memacc | vc | perfcl | freq_data | L | memacc | vc |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 300.0 MHz | 0x0004000f | 15 | GPLL0 | 1 | 1 | 300.0 MHz | 0x0004000f | 15 | 1 | 1 |
| 633.6 MHz | 0x05040021 | 33 | PLL | 1 | 2 | 1113.6 MHz | 0x0404003a | 58 | 1 | 2 |
| 902.4 MHz | 0x0404002f | 47 | PLL | 1 | 3 | 1401.6 MHz | 0x04040049 | 73 | 2 | 3 |
| 1113.6 MHz | 0x0404003a | 58 | PLL | 2 | 4 | 1747.2 MHz | 0x0404005b | 91 | 2 | 4 |
| 1401.6 MHz | 0x04040049 | 73 | PLL | 2 | 5 | 1804.8 MHz | 0x0404005e | 94 | 2 | 5 |
| 1536.0 MHz | 0x04040050 | 80 | PLL | 2 | 6 | | | | | |
| 1612.8 MHz | 0x04040054 | 84 | PLL | 2 | 7 | | | | | |

So bin 3 is 1612.8 MHz Silver and 1804.8 MHz Gold. The `qcom,msm-cpufreq` tables in
the live DT (live.dts:4511-4512) list up to 1843.2 and 2457.6 MHz, but those are the
unbinned superset; the per-bin LUT is the limit. Other bins in the same DT go to
1843.2/2457.6 (bin 0), so picking the wrong speed bin table overclocks by ~650 MHz on
the Gold cluster.

CPR corner data for this part (live.dts:7649-7650 and 7714-7715), voltages in mV:

| | corner 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| pwrcl ceiling | 724 | 724 | 724 | 788 | 868 | 1068 | 1068 | 1068 |
| pwrcl floor | 588 | 588 | 596 | 652 | 712 | 744 | 784 | 844 |
| perfcl ceiling | 724 | 724 | 788 | 868 | 988 | 988 | 1068 | - |
| perfcl floor | 588 | 596 | 652 | 712 | 744 | 784 | 844 | - |

Fused open-loop voltages read by stock on this unit (dmesg.txt:224-244):
pwrcl LowSVS 614, SVS 644, SVSPLUS 688, NOM 758, TURBO_L1 908 mV;
perfcl SVS 684, SVSPLUS 728, NOM 798, TURBO 888 mV (TURBO_L2 is skipped because
speed bin 3 does not have it, cprh-kbss-regulator.c in `..._calculate_open_loop_voltages`).
Fuse corner to corner mapping is `qcom,cpr-corner-fmax-map` = 2 3 4 5 8 (pwrcl,
live.dts:7648) and 2 3 4 6 7 (perfcl, live.dts:7713), with interpolation between them
(`qcom,allow-voltage-interpolation`). Stock also sets
`qcom,cpr-scaled-open-loop-voltage-as-ceiling`, so the effective ceiling is the
per-part open-loop voltage, not the static ceiling column: at 1612.8 MHz the part
runs near 858 mV interpolated, not 1068 mV. Closed-loop CPR then trims further, with
the floor raised to at most `qcom,cpr-floor-to-ceiling-max-range` (32 to 66 mV) below
it.

Relevant fuses, QFPROM at 0x780000 (mainline `qfprom@780000`, sdm630.dtsi:600; stock
CPR `fuse_base` 0x784000, live.dts:7602), row N at offset 0x4000 + N*8:

| Datum | Row | Bits | Offset |
| --- | --- | --- | --- |
| CPU speed bin | 38 | 29-31 | 0x4130 |
| CPR fusing revision | 71 | 28-30 | 0x4238 |
| pwrcl open-loop volt (5 corners) | 67, 67, 71, 67, 67 | 34-39, 28-33, 3-8, 22-27, 16-21 | 0x4218, 0x4238 |
| perfcl open-loop volt (5 corners) | 69, 69, 69, 69, 70 | 17-22, 23-28, 11-16, 5-10, 42-47 | 0x4228, 0x4230 |

(from `sdm660_kbss_init_voltage_param`, `sdm660_cpr_fusing_rev_param`,
`kbss_speed_bin_param` in cprh-kbss-regulator.c:252-404; target quotients, quotient
offsets and RO selects live in the neighbouring rows in the same file.)

OSM policy values from the live DT worth copying: up/down timer 1000 (ns units via
`clk_osm_count_ns`), LLM freq/volt timers 0x4fffb, cc-reads 10, cc-delay 5,
cc-factor 100, `qcom,set-ret-inactive`, boost/safe/PS/droop/WFx/PC FSMs all enabled,
osm-clk-rate 200 MHz, xo-clk-rate 19.2 MHz (live.dts:4457-4478).

## 2. Upstream state

### 2.1 Merged in 7.2

- `qcom-cpufreq-hw`: only `qcom,cpufreq-hw` (SDM845-style, LUT at 0x110/0x114,
  p-state at 0x920), `qcom,cpufreq-epss` and `qcom,shikra-epss`
  (qcom-cpufreq-hw.c:402-441). It refuses to probe unless the hardware is already
  enabled ("Domain-%d cpufreq hardware not enabled", qcom-cpufreq-hw.c:560), so it
  cannot drive an unprogrammed OSM.
- CPR: only the original CPRv1 driver, `qcom,qcs404-cpr` (drivers/pmdomain/qcom/cpr.c:1710).
  No cpr3.c, no cpr-common.c.
- Useful pieces that did land out of this effort: the YAML conversion of the cpufreq-hw
  binding and `qcom,freq-domain` in cpus.yaml (Documentation/devicetree/bindings/arm/cpus.yaml:412),
  and SPM/SAW v4.1 support including `qcom,sdm660-{gold,silver}-saw2-v4.1-l2`
  (drivers/soc/qcom/spm.c:478-481).
- sdm630.dtsi has tsens and thermal zones (tsens 3-6 are the four Gold cores,
  7 is the pwr cluster, sdm630.dtsi:712, 2680-2830) but no CPU cooling maps, no CPU
  OPP tables, no OSM or CPR node. `qcom,sdm630/636/660` are not in the
  cpufreq-dt-platdev blocklist (only `qcom,msm8998` is), which matters as soon as CPU
  OPP tables are added.

### 2.2 CPR3/CPR4/CPRh series (stalled at v15)

Angelo (SoMainline) posted "Add support for Core Power Reduction v3, v4 and Hardened"
up to v7 in Sep 2021 (https://lore.kernel.org/lkml/20210901155735.629282-1-angelogioacchino.delregno@somainline.org/),
tested on Xperia XA2/XA2 Ultra/10 (SDM630) and XZ Premium (MSM8998). Konrad took it
over at v8 and the last posting is v15, 2024-07-08
(https://lore.kernel.org/all/20240708-topic-cpr3h-v15-0-5bc8b8936489@linaro.org/):
10 patches, `drivers/pmdomain/qcom/cpr3.c` (2711 lines) plus cpr-common split out of
cpr.c, a `qcom,cpr3.yaml` binding, OPP `qcom,opp-{cloop,oloop}-vadj` properties, and
an MSM8998 DT. Review history: Bjorn asked for the split into smaller series (v4),
Viresh objected to passing APM/MEM ACC thresholds through the OPP API so it moved to
genpd drvdata (v6), Dmitry Baryshkov reviewed v10 in detail, Rob Herring acked the
bindings at v15, and Ulf Hansson's reply of 2024-09-05 was "Nothing that I found
really stands out, so overall this looks okay to me... please update the prefix to
pmdomain: qcom*" (https://lore.kernel.org/all/CAPDyKFpo+nr+jSVZoxVVhLwi_FZfwg3cPTGfQOpjOG5np_cMPQ@mail.gmail.com/).
No v16 was ever posted; nothing is merged. v15 also dropped plain CPR3 support to cut
the series down, keeping CPR4/CPRh. SDM660 data is not in it (only MSM8998 silver and
gold descriptors), but the shape is pure data: ref/max/min uV per fuse corner, RO
scaling factors, init voltage step 10000 uV and width 6 bits, which is exactly what
cprh-kbss-regulator.c has for SDM660.

The DT shape from that series transfers directly: the CPRh node is
`power-controller@179c8000` with `reg = <0x179c8000 0x4000>, <0x179c4000 0x4000>`
(the same two addresses this device uses), `clocks = <&gcc GCC_HMSS_RBCPR_CLK>` at
19.2 MHz, `operating-points-v2 = <&cprh_opp_table>`, `#power-domain-cells = <1>`, a
long `nvmem-cells` list, and each CPU gets `power-domains = <&apc_cprh 0|1>` with
`power-domain-names = "perf"` (patch 10/10 of v15). Mainline sdm660 has
`GCC_HMSS_RBCPR_CLK` (59) and `HMSS_RBCPR_CLK_SRC` (109) already.

### 2.3 OSM programming in qcom-cpufreq-hw (stalled at v6)

"cpufreq-qcom-hw: Implement full OSM programming", v6 2021-07-01
(https://lore.kernel.org/all/20210701105730.322718-1-angelogioacchino.delregno@somainline.org/).
The cover letter states the problem exactly: from SDM845 on, SAW, CPRh and OSM are set
up by the bootloader/TZ and the hypervisor blocks writes, while on MSM8998 and
SDM630/636/660 nothing is set up and everything is writable, so the OS must do it.
Patch 6/9 adds ~1050 lines to qcom-cpufreq-hw.c: a `qcom,cpufreq-hw-8998` compatible
with `reg_enable 0x4, reg_index 0x150, reg_freq_lut 0x154, reg_volt_lut 0x158,
reg_perf_state 0xf10` (the OSM window base is the cluster base + 0x1000, so these are
the same registers as downstream's 0x1004/0x1150/0x1154/0x1158/0x1F10), the FSM/boost/
droop/LLM/cycle-counter setup, ACD programming (MSM8998 only; this SoC has no ACD
region in its DT), and generation of the LUT rows from the CPU OPP table plus
voltages obtained by attaching to the CPRh genpd. Patches 1 and 2 blocklist
SDM630/636/660 and MSM8998 in cpufreq-dt-platdev.
Review: Rob Herring wanted SoC-specific compatibles ("Certainly we should be using
the new binding for any new SoCs") and a separate schema file because the register
layout differs that much
(https://lore.kernel.org/all/20210714213946.GA3568065@robh.at.kernel.org/); Viresh
commented on the transition-latency patch. The series was never reposted; only the
YAML conversion, `qcom,freq-domain` and the MSM8998 blocklist entry landed later
through Konrad's series. A working-ish rebase lives at
https://github.com/SoMainline/linux/commits/topic/cpr3hh/ (referenced from the v15
cover letter); that branch's sdm630.dtsi has no OSM node, so the SDM630 DT bits were
never published there.

### 2.4 sdm660-mainline PR #239 (open, October 2026)

https://github.com/sdm660-mainline/linux/pull/239 adds
`drivers/clk/qcom/clk-cpu-osm-sdm660.c` (1158 lines), a
`qcom,sdm660-cpu-clock-osm` binding and OSM nodes for sdm630/636/660, based on
`qcom-sdm660-7.2.y`. It is a straight port of the downstream OSM driver minus ACD and
LLM, including the sequencer microcode, and it deliberately has no CPR: the LUT
voltage column is filled from a `qcom,{pwrcl,perfcl}-corner-uv` DT array whose comment
says "The corner-uv values are CPR ceilings, not real open-loop voltages". Two things
to learn from it:
- Reported behaviour is "OSM enabled (ENABLE reads 1) but the CPU stays at ~597 MHz
  whatever `scaling_max_freq` says" (issue comments of 2026-10-10/11, Xiaomi jason).
  That is what you would expect if the voltage side never answers: CPRh is never
  programmed and `CPRH_CTL_OSM_ENABLED` is never set. The thread ends with an untested
  "try these three commits", so it is unproven either way.
- Its sdm636.dtsi deletes the speedbin1/3 properties and falls back to the speed bin 0
  table when the part's bin has no table ("qcom,perfcl-speedbin3-v0 not found, retrying
  speedbin0" in the log, with `scaling_max_freq` then showing 2457600). On this device,
  bin 3, that would mean 2457.6 MHz on a 1804.8 MHz part. Do not copy that fallback.

Related: issue #33 in the same repo tracks the upstream CPRh work. msm8998-mainline's
6.18 branch has no cpr3.c either, so no sibling tree has this solved.

## 3. Plan

### 3.1 Option comparison

| Option | What it is | Upstreamable | Risk |
| --- | --- | --- | --- |
| A | CPRh driver (cpr3 v15 + SDM660 data) and OSM programming from the OPP table | yes, this is the path both series took | medium, voltages come from fuses |
| B | OSM only, LUT voltages from the static ceiling column (PR #239) | no (new vendor-shaped DT properties, duplicate driver) | voltage path probably dead, and if it works it runs up to 1068 mV where stock uses ~858 mV |
| C | No OSM: drive the APC PLLs directly as a clock plus a regulator, cpufreq-dt | no, fights the hardware (OSM owns the GFMUX after reset) | high |
| D | Leave as is | - | none, but Gold stays at a third of its 1804.8 MHz bin limit, and Silver cannot drop below 1382.4 MHz when idle |

Take A. B is acceptable only as a throwaway experiment to learn whether the OSM moves
at all, and only with the LUT clamped to corners at or below the boot voltage.

### 3.2 Stages

Stage 0, read-only, no writes to anything (can be done from the existing initramfs
shell with `devmem`):
- Read OSM ENABLE 0x179c1004 and 0x179c3004, the first LUT rows (0x179c1150..0x179c1164
  and the perfcl copies at +0x2000), `DCVS_PERF_STATE_DESIRED` 0x179c1f10/0x179c3f10,
  and the sequencer area 0x179c0300.. to find out whether TZ programmed the microcode
  on this device (stock DT has no `qcom,osm-no-tz`, so it should have).
- Read `CPRH_REG_CTL` at 0x179c8000 and 0x179c4000 to see if CPR is off.
- Read the speed bin fuse (0x784130 bits 29-31, expect 3) and the open-loop voltage
  fuses listed above; check they reproduce the values stock printed.
- Read the SAW PMIC status 0x17912c18 and 0x17812c18 and note the boot voltages; these
  are the reference for "did my voltage write do anything".

Stage 1, voltage before frequency:
- Rebase the v15 CPRh series onto 7.2 (`drivers/pmdomain/qcom/{cpr-common.c,cpr3.c}`,
  `qcom,cpr3.yaml`, the OPP vadj properties).
- Add SDM660 descriptors: 5 fuse corners per cluster, ref voltages 644/724/788/868/1068
  (pwrcl) and 724/788/868/988/1068 (perfcl) from `sdm660_kbss_fuse_ref_volt`, step
  10000 uV, width 6 bits, RO scaling factors and quotient parameters from
  cprh-kbss-regulator.c, speed-bin aware corner counts.
- Bring it up open-loop first: set the per-corner CPR_CL_DISABLE bit (the driver has
  `use_open_loop`) so the corner voltage is just the fused open-loop value. No
  quotients, no aging, no RO maths to get wrong.
- Verify by requesting each performance state from the genpd debugfs and reading the
  SAW PMIC status plus the PM660 SMPS voltage over SPMI, while the CPUs stay at their
  boot frequencies. A voltage that does not move means the CPRh/SAW path is not
  wired up, and the OSM must not be enabled.

Stage 2, frequency:
- Program the OSM from the CPU OPP table. Either extend `qcom-cpufreq-hw` with a
  `qcom,sdm660-cpufreq-hw` compatible plus a separate schema (Rob's request) or write
  `drivers/cpufreq/qcom-cpufreq-osm.c`; the former reuses the policy, LUT read-back,
  clk_hw and LMh code and is what the earlier series did.
- Use the speed bin fuse through nvmem and `opp-supported-hw` so only bin 3 OPPs are
  enabled; make an unknown bin fatal rather than falling back to bin 0.
- Start with a short LUT: 300 MHz and one corner at or below NOM (1113.6 MHz Gold,
  902.4 MHz Silver). Confirm the frequency moved with the OSM cycle counter
  (0x1F00/0x1F04) and an independent measurement (`perf stat` cycles, or a fixed-work
  benchmark), and confirm the voltage moved at the same time. Only then add the top
  corners.
- Blocklist `qcom,sdm630`, `qcom,sdm636`, `qcom,sdm660` in cpufreq-dt-platdev in the
  same series, since the CPU nodes gain OPP tables.

Stage 3, make it safe to use:
- CPU cooling maps in sdm630.dtsi for the existing passive trips (70 C) using
  tsens 3-6 for the Gold cores and tsens 7 for the pwr cluster, plus `#cooling-cells`
  which the CPU nodes already have. This is P2 and must land with or before Stage 2's
  top corners.
- Then optionally closed-loop CPR (target quotients, step quot, aging), then LMh
  interrupts (SPI 37/38) for hardware limiting.

### 3.3 DT sketch (sdm630.dtsi plus a sdm636 override for the bin tables)

- `apc_cprh: power-controller@179c8000` as in the v15 MSM8998 patch, with
  `reg = <0x179c8000 0x4000>, <0x179c4000 0x4000>`, `clocks = <&gcc GCC_HMSS_RBCPR_CLK>`,
  `assigned-clock-rates = <19200000>`, `#power-domain-cells = <1>`,
  `operating-points-v2 = <&cprh_opp_table>` and nvmem cells for the speed bin, fusing
  revision, init voltages, quotients, quotient offsets and RO selects added to
  `qfprom@780000` at the offsets in 1.4.
- `cprh_opp_table` with one `opp-N` per corner (8 pwrcl, 7 perfcl), `opp-level`,
  `qcom,opp-fuse-level` from the fmax map, and zero vadj to start.
- Two CPU OPP tables, `opp-shared`, one OPP per LUT row with `opp-hz`,
  `required-opps = <&cprh_oppN>` and `opp-supported-hw` for the speed bin; each CPU
  node gets `operating-points-v2`, `power-domains = <&apc_cprh 0|1>`,
  `power-domain-names = "perf"` and `qcom,freq-domain = <&cpufreq_hw 0|1>`.
- The cpufreq node needs both windows per cluster if the OSM-programming driver keeps
  the v6 layout: freq-domain at 0x179c1000/0x179c3000 and the osm-domain bases
  0x179c0000/0x179c2000 (the sequencer is addressed physically for SCM writes), plus
  `clocks = <&rpmcc RPM_SMD_XO_CLK_SRC>, <&gcc HMSS_GPLL0_CLK_SRC>`. Set
  `hmss_gpll0_clk_src` to 300 MHz before enabling, because LUT row 0 is sourced from it.

### 3.4 Risks

- Wrong voltage damages the SoC. Rules: never program a corner above the static
  ceiling column in 1.4; prefer the fused open-loop voltage (what stock uses as its
  effective ceiling); never go below the floor column; keep the APM threshold at
  872 mV consistent between OSM and CPRh, otherwise the arrays can be left on the
  wrong rail at low corners.
- Wrong speed bin table overclocks the part. Bin 3 is 1612.8/1804.8 MHz; bin 0 tables
  reach 1843.2/2457.6 MHz at the same corner voltages.
- Writing OSM/CPRh registers that TZ owns can take an SError or a reset. Probe with
  reads first (Stage 0); use `qcom_scm_io_writel` for the SEQ registers downstream
  writes through SCM, not direct writes.
- Enabling the OSM changes idle and power collapse behaviour (PC/WFx FSMs,
  `qcom,set-ret-inactive`, SPM core retention mapping), so re-run the s2idle and
  idle-residency tests from `notes/power.md` after Stage 2, and expect interactions
  with P6.
- Recovery: there is no serial console. Keep the watchdog running, boot with
  `panic=0` for a long-press reset with ramoops intact, and test with the initramfs
  5-minute auto-reboot back to stock enabled (`notes/mainline.md`).
- Thermal first. Without cooling maps the only protection at the top corners is the
  110 C critical trip, and the e-ink engine runs with no fan and a sealed case.
