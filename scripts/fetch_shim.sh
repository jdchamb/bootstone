#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone Pre-Signed Shim & MokManager Downloader (scripts/fetch_shim.sh)
# ==============================================================================
# Fetches official, Microsoft-signed shimx64.efi and MokManager (mmx64.efi)
# directly from the Debian package repositories.
#
# These binaries are signed with:
#   Issuer: CN=Microsoft Corporation UEFI CA 2011 / 2023
#   Subject: CN=Microsoft Windows UEFI Driver Publisher
#
# This allows Bootstone to boot on any consumer or enterprise PC with UEFI
# Secure Boot enabled without altering motherboard BIOS settings or tripping BitLocker.
# ==============================================================================

VENDOR_DIR="vendor/shim"
TMP_DIR="build/shim_download_tmp"

mkdir -p "$VENDOR_DIR/x86_64"
mkdir -p "$VENDOR_DIR/aarch64"
mkdir -p "$TMP_DIR"

echo "========================================================"
echo " Fetching Official Microsoft-Signed Shim & MokManager  "
echo "========================================================"

# Debian pool base URLs
DEB_BASE="http://ftp.debian.org/debian/pool/main/s"

# x86_64 Packages
SHIM_X64_DEB="shim-signed_1.51+16.1-2_amd64.deb"
HELPERS_X64_DEB="shim-helpers-amd64-signed_1+16.1+2_amd64.deb"

# AArch64 Packages
SHIM_AA64_DEB="shim-signed_1.51+16.1-2_arm64.deb"
HELPERS_AA64_DEB="shim-helpers-arm64-signed_1+16.1+2_arm64.deb"

cd "$TMP_DIR"

echo "[1/4] Downloading x86_64 signed shim & helpers..."
curl -sSLO "${DEB_BASE}/shim-signed/${SHIM_X64_DEB}"
curl -sSLO "${DEB_BASE}/shim-helpers-amd64-signed/${HELPERS_X64_DEB}"

echo "[2/4] Extracting x86_64 binaries..."
ar x "$SHIM_X64_DEB"
tar -xf data.tar.* ./usr/lib/shim/shimx64.efi.signed
cp ./usr/lib/shim/shimx64.efi.signed "../../${VENDOR_DIR}/x86_64/shimx64.efi"
rm -f data.tar.* control.tar.* debian-binary

ar x "$HELPERS_X64_DEB"
tar -xf data.tar.* ./usr/lib/shim/mmx64.efi.signed ./usr/lib/shim/fbx64.efi.signed
cp ./usr/lib/shim/mmx64.efi.signed "../../${VENDOR_DIR}/x86_64/mmx64.efi"
cp ./usr/lib/shim/fbx64.efi.signed "../../${VENDOR_DIR}/x86_64/fbx64.efi"
rm -f data.tar.* control.tar.* debian-binary

echo "[3/4] Downloading AArch64 signed shim & helpers..."
curl -sSLO "${DEB_BASE}/shim-signed/${SHIM_AA64_DEB}"
curl -sSLO "${DEB_BASE}/shim-helpers-arm64-signed/${HELPERS_AA64_DEB}"

echo "[4/4] Extracting AArch64 binaries..."
ar x "$SHIM_AA64_DEB"
tar -xf data.tar.* ./usr/lib/shim/shimaa64.efi.signed
cp ./usr/lib/shim/shimaa64.efi.signed "../../${VENDOR_DIR}/aarch64/shimaa64.efi"
rm -f data.tar.* control.tar.* debian-binary

ar x "$HELPERS_AA64_DEB"
tar -xf data.tar.* ./usr/lib/shim/mmaa64.efi.signed ./usr/lib/shim/fbaa64.efi.signed
cp ./usr/lib/shim/mmaa64.efi.signed "../../${VENDOR_DIR}/aarch64/mmaa64.efi"
cp ./usr/lib/shim/fbaa64.efi.signed "../../${VENDOR_DIR}/aarch64/fbaa64.efi"
rm -f data.tar.* control.tar.* debian-binary

cd ../..
rm -rf "$TMP_DIR"

echo "========================================================"
echo " Successfully staged Microsoft-signed Shim binaries:    "
echo "  - ${VENDOR_DIR}/x86_64/shimx64.efi"
echo "  - ${VENDOR_DIR}/x86_64/mmx64.efi"
echo "  - ${VENDOR_DIR}/aarch64/shimaa64.efi"
echo "  - ${VENDOR_DIR}/aarch64/mmaa64.efi"
echo "========================================================"
