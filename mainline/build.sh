#!/bin/sh
# Build the mainline boot image inside the crema-build OrbStack machine.
# usage: orb -m crema-build sh mainline/build.sh [kernel|dtb]
set -e
R=$(cd "$(dirname "$0")/.." && pwd)
K=$HOME/linux
O=$R/work/mainline
mkdir -p "$O"

cp "$R/mainline/sdm636-onyx-poke3.dts" "$K/arch/arm64/boot/dts/qcom/"
cp "$R/mainline/drivers/panel-onyx-epd.c" "$K/drivers/gpu/drm/panel/"
grep -q PANEL_ONYX_EPD "$K/drivers/gpu/drm/panel/Kconfig" || cat >> "$K/drivers/gpu/drm/panel/Kconfig" <<'KC'

config DRM_PANEL_ONYX_EPD
	tristate "Onyx Boox Poke 3 EPD bring-up panel"
	depends on OF && DRM_MIPI_DSI && I2C
	help
	  Bring-up driver for the TC358762-based e-ink path of the Onyx Boox Poke 3.
KC
grep -q panel-onyx-epd "$K/drivers/gpu/drm/panel/Makefile" || echo 'obj-$(CONFIG_DRM_PANEL_ONYX_EPD) += panel-onyx-epd.o' >> "$K/drivers/gpu/drm/panel/Makefile"
cd "$K"
# Start every patched file from HEAD, so stacked patches apply in order
for p in "$R"/mainline/patches/*.patch; do
	git apply --numstat "$p" | cut -f3
done | sort -u | xargs git checkout HEAD --
for p in "$R"/mainline/patches/*.patch; do
	git apply "$p"
done
if [ "$1" = dtb ]; then
	make -s -j10 qcom/sdm636-onyx-poke3.dtb
else
	make -s sdm660_defconfig
	scripts/kconfig/merge_config.sh -m -O . .config "$R/mainline/poke3.config" >/dev/null
	make -s olddefconfig
	make -s -j10 Image.gz qcom/sdm636-onyx-poke3.dtb
fi

T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin"
cp /bin/busybox "$T/bin/"
# Extra dynamically linked tools, with their libraries
for b in gpioset gpioget gpioinfo i2ctransfer i2cdump evtest rmtfs tqftpserv qrtr-lookup qrtr-cfg wpa_supplicant wpa_cli iw btmgmt; do
	p=$(command -v "$b") || { echo "build.sh: missing tool $b" >&2; exit 1; }
	cp "$p" "$T/bin/"
	for l in $(ldd "$p" | grep -oE '/[^ ]+'); do
		mkdir -p "$T$(dirname "$l")"
		cp -L "$l" "$T$l"
	done
done
# Modules (WLAN, modem remoteproc and friends are modules)
if [ "$1" != dtb ]; then
	rm -rf "$O/modules"
	make -s -j10 modules
	make -s INSTALL_MOD_PATH="$O/modules" INSTALL_MOD_STRIP=1 modules_install
	# busybox modprobe cannot load compressed modules
	find "$O/modules" -name '*.ko.zst' -exec zstd -q -d --rm {} \;
	depmod -b "$O/modules" "$(make -s kernelrelease)"
fi
cp -a "$O/modules/lib" "$T/"
# Firmware: modem (from the modem partition) and the ath10k host side
F=$T/lib/firmware/qcom/sdm636/onyx/crema
mkdir -p "$F" "$T/lib/firmware/ath10k/WCN3990/hw1.0"
cp "$R"/work/firmware/modem/image/mba.mbn "$R"/work/firmware/modem/image/modem.* "$R"/work/firmware/modem/image/wlanmdsp.mbn "$R"/work/firmware/modem/image/adsp.* "$F/"
cp "$R/work/firmware/ath10k/firmware-5.bin" "$T/lib/firmware/ath10k/WCN3990/hw1.0/"
cp "$R/work/firmware/modem/image/bdwlan.bin" "$T/lib/firmware/ath10k/WCN3990/hw1.0/board.bin"
mkdir -p "$T/lib/firmware/qca"
cp "$R"/work/firmware/bt/image/crbtfw*.tlv "$R"/work/firmware/bt/image/crnv*.bin "$T/lib/firmware/qca/"
cp "$R/mainline/initramfs/init" "$T/init"
cp "$R/mainline/initramfs/tcdump" "$R/mainline/initramfs/wifi-up" "$R/mainline/initramfs/udhcpc-script" "$T/bin/"
chmod 755 "$T/bin/tcdump" "$T/bin/wifi-up" "$T/bin/udhcpc-script"
for t in diagsink rpmsgdrain; do
	gcc -O2 -Wall -Wextra -static -o "$T/bin/$t" "$R/mainline/tools/$t.c"
done
cp /lib/firmware/regulatory.db /lib/firmware/regulatory.db.p7s "$T/lib/firmware/"
# shellcheck disable=SC2046
gcc -O2 -Wall -Wextra -o "$O/epdtest" "$R/mainline/tools/epdtest.c" $(pkg-config --cflags --libs libdrm)
cp "$O/epdtest" "$T/bin/"
for l in $(ldd "$O/epdtest" | grep -oE '/[^ ]+'); do
	mkdir -p "$T$(dirname "$l")"
	cp -L "$l" "$T$l"
done
mkdir -p "$T/lut"
cp "$O"/luts/*.lut "$T/lut/"
# E-ink library and hardware demo (Rust, static), and the panel's waveform
# file from the stock system image (not redistributable)
(cd "$R/userspace" && CARGO_TARGET_DIR="$HOME/crema-target" "$HOME/.cargo/bin/cargo" build -q --release --target aarch64-unknown-linux-musl)
cp "$HOME/crema-target/aarch64-unknown-linux-musl/release/hwdemo" "$O/"
cp "$O/hwdemo" "$T/bin/"
cp "$R/work/fs/system/waveform/eink_waveform.wbf" "$T/lib/firmware/"
chmod 755 "$T/init"
(cd "$T" && find . | cpio -o -H newc --quiet | gzip -9) > "$O/initramfs.cpio.gz"

cat arch/arm64/boot/Image.gz arch/arm64/boot/dts/qcom/sdm636-onyx-poke3.dtb > "$O/Image.gz-dtb"
python3 "$R/tools/mkbootimg/mkbootimg.py" --header_version 0 \
	--kernel "$O/Image.gz-dtb" --ramdisk "$O/initramfs.cpio.gz" \
	--base 0x0 --kernel_offset 0x8000 --ramdisk_offset 0x1000000 --tags_offset 0x100 \
	--pagesize 4096 --os_version 10.0.0 --os_patch_level 2019-09 \
	--cmdline "panic=5 no_console_suspend reboot=warm" \
	-o "$O/boot-mainline.img"
ls -l "$O/boot-mainline.img"
