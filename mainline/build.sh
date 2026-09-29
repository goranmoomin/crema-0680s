#!/bin/sh
# Build the mainline boot image inside the crema-build OrbStack machine.
# usage: orb -m crema-build sh mainline/build.sh [kernel|dtb]
set -e
R=$(cd "$(dirname "$0")/.." && pwd)
K=$HOME/linux
O=$R/work/mainline
mkdir -p "$O"

cp "$R/mainline/sdm636-onyx-poke3.dts" "$K/arch/arm64/boot/dts/qcom/"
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
mkdir -p "$T/bin"
cp /bin/busybox "$T/bin/"
# Extra dynamically linked tools, with their libraries
for b in gpioset gpioget gpioinfo i2ctransfer i2cdump evtest; do
	p=$(command -v $b)
	cp "$p" "$T/bin/"
	for l in $(ldd "$p" | grep -oE '/[^ ]+'); do
		mkdir -p "$T$(dirname $l)"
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
cp "$R/mainline/initramfs/init" "$T/init"
chmod 755 "$T/init"
(cd "$T" && find . | cpio -o -H newc --quiet | gzip -9) > "$O/initramfs.cpio.gz"
rm -rf "$T"

cat arch/arm64/boot/Image.gz arch/arm64/boot/dts/qcom/sdm636-onyx-poke3.dtb > "$O/Image.gz-dtb"
python3 "$R/tools/mkbootimg/mkbootimg.py" --header_version 0 \
	--kernel "$O/Image.gz-dtb" --ramdisk "$O/initramfs.cpio.gz" \
	--base 0x0 --kernel_offset 0x8000 --ramdisk_offset 0x1000000 --tags_offset 0x100 \
	--pagesize 4096 --os_version 10.0.0 --os_patch_level 2019-09 \
	--cmdline "panic=5 no_console_suspend reboot=warm" \
	-o "$O/boot-mainline.img"
ls -l "$O/boot-mainline.img"
