#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone Pre-Signed Base & Kernel Downloader (scripts/fetch_signed_base.sh)
# ==============================================================================
# Downloads official, Microsoft-signed Shim, Debian-signed GRUB2, and Debian-signed
# Linux kernel directly from the Debian Bookworm package repository.
#
# Trust Chain (100% Promptless Out-of-the-Box Secure Boot):
#   1. Motherboard Firmware ROM -> trusts Microsoft Corporation UEFI CA
#   2. Microsoft Corporation UEFI CA -> verifies Debian shimx64.efi
#   3. Debian shimx64.efi -> verifies Debian grubx64.efi (0 prompts, no MOK)
#   4. Debian grubx64.efi -> verifies Debian signed vmlinuz (0 prompts)
#   5. Linux Kernel -> launches Bootstone in-memory engine with complete hardware drivers
# ==============================================================================

BASE_DIR="vendor/signed-base"
TMP_DIR="build/signed_base_download_tmp"

mkdir -p "${BASE_DIR}/x86_64/modules"
mkdir -p "$TMP_DIR"

echo "=========================================================="
echo " Fetching Official Microsoft- & Debian-Signed Base (x86_64)"
echo "=========================================================="

DEB_POOL="http://ftp.debian.org/debian/pool/main"

GRUB_DEB="grub-efi-amd64-signed_1+2.06+13+deb12u2_amd64.deb"
GRUB_URL="${DEB_POOL}/g/grub-efi-amd64-signed/${GRUB_DEB}"

KERNEL_DEB="linux-image-6.1.0-50-amd64_6.1.176-1_amd64.deb"
KERNEL_URL="${DEB_POOL}/l/linux-signed-amd64/${KERNEL_DEB}"

BUSYBOX_DEB="busybox-static_1.35.0-4+deb12u1+b1_amd64.deb"
BUSYBOX_URL="${DEB_POOL}/b/busybox/${BUSYBOX_DEB}"

HELPERS_DEB="shim-helpers-amd64-signed_1+16.1+2_amd64.deb"
HELPERS_URL="${DEB_POOL}/s/shim-helpers-amd64-signed/${HELPERS_DEB}"

cd "$TMP_DIR"

# 1. Reuse existing Microsoft-signed Shim if present, or fetch if missing
if [ -f "../../vendor/signed-base/x86_64/shimx64.efi" ]; then
    echo "[1/5] Using existing Microsoft-signed Shim..."
else
    echo "[1/5] Fetching shimx64.efi..."
    curl -sSLO "${DEB_POOL}/s/shim-signed/shim-signed_1.51+16.1-2_amd64.deb"
    ar x "shim-signed_1.51+16.1-2_amd64.deb"
    tar -xf data.tar.* ./usr/lib/shim/shimx64.efi.signed
    cp ./usr/lib/shim/shimx64.efi.signed "../../${BASE_DIR}/x86_64/shimx64.efi"
    rm -f data.tar.* control.tar.* debian-binary *.deb
fi

# 2. MokManager
if [ ! -f "../../vendor/signed-base/x86_64/mmx64.efi" ]; then
    echo "[2/5] Fetching MokManager..."
    curl -sSLO "$HELPERS_URL"
    ar x "$HELPERS_DEB"
    tar -xf data.tar.* ./usr/lib/shim/mmx64.efi.signed
    cp ./usr/lib/shim/mmx64.efi.signed "../../${BASE_DIR}/x86_64/mmx64.efi"
    rm -f data.tar.* control.tar.* debian-binary *.deb
fi

# 3. Signed GRUB2
if [ ! -f "../../vendor/signed-base/x86_64/grubx64.efi" ]; then
    echo "[3/5] Fetching Debian-signed GRUB2..."
    curl -sSLO "$GRUB_URL"
    ar x "$GRUB_DEB"
    tar -xf data.tar.* ./usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed
    cp ./usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed "../../${BASE_DIR}/x86_64/grubx64.efi"
    rm -f data.tar.* control.tar.* debian-binary *.deb
fi

# 4. Signed Linux kernel & complete modules
if [ ! -f "../../vendor/signed-base/x86_64/vmlinuz" ] || [ $(find "../../${BASE_DIR}/x86_64/modules" -name "*.ko" 2>/dev/null | wc -l) -lt 50 ]; then
    echo "[4/5] Fetching Debian-signed Linux kernel & hardware modules..."
    curl -sSLO "$KERNEL_URL"
    ar x "$KERNEL_DEB"
    tar --wildcards -xf data.tar.* './boot/vmlinuz-*'
    cp ./boot/vmlinuz-* "../../${BASE_DIR}/x86_64/vmlinuz"
    tar --wildcards -xf data.tar.* \
        './lib/modules/*/kernel/drivers/usb/*' \
        './lib/modules/*/kernel/drivers/scsi/*' \
        './lib/modules/*/kernel/drivers/block/loop.ko' \
        './lib/modules/*/kernel/drivers/nvme/*' \
        './lib/modules/*/kernel/fs/exfat/*' \
        './lib/modules/*/kernel/fs/isofs/*' \
        './lib/modules/*/kernel/fs/nls/*' 2>/dev/null || true
    MODULE_VER="$(ls -d ./lib/modules/* 2>/dev/null | head -n 1 | xargs basename || echo "")"
    if [ -n "$MODULE_VER" ]; then
        find "./lib/modules/${MODULE_VER}/kernel" -name "*.ko" -exec cp {} "../../${BASE_DIR}/x86_64/modules/" \;
    fi
    rm -rf data.tar.* control.tar.* debian-binary boot lib usr *.deb
fi

# 5. BusyBox static
if [ ! -f "../../vendor/signed-base/x86_64/busybox" ]; then
    echo "[5/5] Fetching BusyBox static binary..."
    curl -sSLO "$BUSYBOX_URL"
    ar x "$BUSYBOX_DEB"
    tar -xf data.tar.* ./bin/busybox
    cp ./bin/busybox "../../${BASE_DIR}/x86_64/busybox"
    chmod +x "../../${BASE_DIR}/x86_64/busybox"
    rm -rf data.tar.* control.tar.* debian-binary bin *.deb
fi

cd ../..
rm -rf "$TMP_DIR"

echo "=========================================================="
echo " [SUCCESS] Staged signed base components in ${BASE_DIR}/x86_64/"
echo "=========================================================="
