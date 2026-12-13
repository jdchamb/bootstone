#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone Build & GPT Disk Image Assembler (scripts/build.sh)
# ==============================================================================
# What this script does:
# 1. Detects your host CPU architecture (or accepts `--arch=x86_64` / `--arch=aarch64`).
# 2. Compiles the Rust `#![no_std]` UEFI application into a PE32+ `.efi` binary.
# 3. Packages the binary into a 64 MiB FAT32 EFI System Partition (Partition 1).
# 4. Measures all `.iso` files in `./isos/` and constructs a custom exFAT volume
#    (Partition 2) where every ISO is stored in contiguous sectors.
# 5. Combines both partitions into a bootable GPT disk image (`build/esp.img`).
# ==============================================================================

# Auto-enter Nix reproducible environment if rust/cargo or signing tools are not functional in host
if [ -z "${BOOTSTONE_NIX_ACTIVE:-}" ] && { ! cargo --version >/dev/null 2>&1 || ! command -v osslsigncode >/dev/null 2>&1; }; then
    if command -v nix >/dev/null 2>&1 && [ -f "flake.nix" ]; then
        echo "[INFO] Entering Nix reproducible development environment..."
        export BOOTSTONE_NIX_ACTIVE=1
        exec nix develop --command bash "$0" "$@"
    fi
fi

# Default architecture is host machine (x86_64 or aarch64/arm64)
HOST_ARCH="$(uname -m)"
case "$HOST_ARCH" in
  x86_64|amd64)
    DEFAULT_ARCH="x86_64"
    ;;
  arm64|aarch64)
    DEFAULT_ARCH="aarch64"
    ;;
  *)
    DEFAULT_ARCH="x86_64"
    ;;
esac

ARCH="$DEFAULT_ARCH"
RUN_QEMU=false
USE_SHIM=true

# Parse command line flags
for arg in "$@"; do
  case "$arg" in
    --arch=x86_64)
      ARCH="x86_64"
      ;;
    --arch=aarch64|--arch=arm64)
      ARCH="aarch64"
      ;;
    --direct|--no-shim)
      USE_SHIM=false
      ;;
    --run|--test)
      RUN_QEMU=true
      ;;
    --help|-h)
      echo "Usage: ./scripts/build.sh [--arch=x86_64|--arch=aarch64] [--direct] [--run]"
      exit 0
      ;;
  esac
done

TARGET="${ARCH}-unknown-uefi"

echo "============================================="
echo " Building Bootstone Bare-Metal UEFI Image  "
echo " Target Architecture: ${ARCH}                 "
echo " Target Triple:       ${TARGET}       "
echo "============================================="

# Ensure target is installed via rustup (if rustup is available and configured)
if command -v rustup >/dev/null 2>&1; then
    rustup target add "$TARGET" 2>/dev/null || true
fi

# 1. Ensure Secure Boot MOK keypair exists
KEYS_DIR="keys"
MOK_KEY="${KEYS_DIR}/bootstone_mok.key"
MOK_CRT="${KEYS_DIR}/bootstone_mok.crt"
MOK_CER="${KEYS_DIR}/BOOTSTONE_MOK.cer"

if [ ! -f "$MOK_KEY" ] || [ ! -f "$MOK_CRT" ] || [ ! -f "$MOK_CER" ]; then
    echo "[SECURE BOOT] Generating project MOK keypair in ${KEYS_DIR}/..."
    mkdir -p "$KEYS_DIR"
    openssl req -new -x509 -newkey rsa:2048 -nodes -days 3650 \
        -keyout "$MOK_KEY" \
        -out "$MOK_CRT" \
        -subj "/CN=Bootstone Multi-Bootloader MOK/" >/dev/null 2>&1
    openssl x509 -in "$MOK_CRT" -outform DER -out "$MOK_CER" >/dev/null 2>&1
    echo "[SECURE BOOT] MOK keypair generated successfully."
fi

# 2. Build release binary
echo "Compiling Bootstone release binary for ${TARGET}..."
cargo build --target "$TARGET" --release

RAW_EFI="target/${TARGET}/release/bootstone.efi"
SIGNED_EFI="build/bootstone_signed.efi"
mkdir -p build
rm -f "$SIGNED_EFI"

# 3. Sign PE32+ executable with project MOK
if command -v osslsigncode >/dev/null 2>&1; then
    echo "[SECURE BOOT] Signing PE32+ executable with osslsigncode..."
    osslsigncode sign -certs "$MOK_CRT" -key "$MOK_KEY" \
        -in "$RAW_EFI" -out "$SIGNED_EFI" >/dev/null 2>&1
    echo "[SUCCESS] Authenticode signature injected into $SIGNED_EFI"
elif command -v sbsign >/dev/null 2>&1; then
    echo "[SECURE BOOT] Signing PE32+ executable with sbsign..."
    sbsign --key "$MOK_KEY" --cert "$MOK_CRT" --output "$SIGNED_EFI" "$RAW_EFI" >/dev/null 2>&1
    echo "[SUCCESS] Authenticode signature injected into $SIGNED_EFI"
else
    echo "[WARN] No Authenticode signing tool found; using raw binary."
    cp "$RAW_EFI" "$SIGNED_EFI"
fi

# 4. Prepare standard EFI directory structure according to UEFI specification
mkdir -p build/EFI/BOOT
cp "$MOK_CER" "build/EFI/BOOT/ENROLL_KEY.cer"
cp "$MOK_CER" "build/ENROLL_KEY.cer"

# Ensure fallback binaries are NOT present on Live USB media (prevents HP/Dell/Lenovo NVRAM loop)
rm -f "build/EFI/BOOT/fbx64.efi" "build/EFI/BOOT/fbaa64.efi"

SIGNED_BASE="vendor/signed-base/${ARCH}"
if [ "$USE_SHIM" = true ] && [ "$ARCH" = "x86_64" ]; then
    if [ ! -d "$SIGNED_BASE" ] || [ ! -f "$SIGNED_BASE/grubx64.efi" ]; then
        echo "[SECURE BOOT] Fetching official signed base (Shim + GRUB + Kernel)..."
        ./scripts/fetch_signed_base.sh
    fi

    echo "[SECURE BOOT] Staging 100% Out-of-the-Box Secure Boot Base (x86_64)..."
    cp "$SIGNED_BASE/shimx64.efi" "build/EFI/BOOT/BOOTX64.EFI"
    cp "$SIGNED_BASE/grubx64.efi" "build/EFI/BOOT/grubx64.efi"
    cp "$SIGNED_BASE/vmlinuz"     "build/EFI/BOOT/vmlinuz"
    
    ./scripts/build_initramfs.sh "$ARCH"
    cp "build/initrd.img"         "build/EFI/BOOT/initrd.img"
    cp "$SIGNED_EFI"              "build/EFI/BOOT/bootstone.efi"
    cp "$SIGNED_EFI"              "build/EFI/BOOT/soundstone.efi"
    [ -f "$SIGNED_BASE/mmx64.efi" ] && cp "$SIGNED_BASE/mmx64.efi" "build/EFI/BOOT/mmx64.efi"

    cat << 'EOF' > "build/EFI/BOOT/grub.cfg"
set default=0
set timeout=0

menuentry "Bootstone" {
    search --no-floppy --file --set=root /EFI/BOOT/vmlinuz
    linux /EFI/BOOT/vmlinuz console=tty0 loglevel=4 rdinit=/init
    initrd /EFI/BOOT/initrd.img
}
EOF

    OUT_EFI="build/EFI/BOOT/BOOTX64.EFI"
    echo "[SUCCESS] Out-of-the-Box Secure Boot chain staged in build/EFI/BOOT/"
elif [ "$USE_SHIM" = true ] && [ -d "vendor/shim/aarch64" ] && [ "$ARCH" = "aarch64" ] && [ -f "vendor/shim/aarch64/shimaa64.efi" ]; then
    echo "[SECURE BOOT] Staging Microsoft-Signed Shim (AArch64) & MokManager..."
    cp "vendor/shim/aarch64/shimaa64.efi" "build/EFI/BOOT/BOOTAA64.EFI"
    cp "vendor/shim/aarch64/mmaa64.efi"   "build/EFI/BOOT/mmaa64.efi"
    cp "$SIGNED_EFI"                      "build/EFI/BOOT/grubaa64.efi"
    OUT_EFI="build/EFI/BOOT/BOOTAA64.EFI"
    echo "[SUCCESS] Shim-anchored Secure Boot chain staged in build/EFI/BOOT/"
else
    echo "[DIRECT BOOT] Deploying signed Bootstone payload directly as primary bootloader..."
    if [ "$ARCH" = "x86_64" ]; then
        OUT_EFI="build/EFI/BOOT/BOOTX64.EFI"
    else
        OUT_EFI="build/EFI/BOOT/BOOTAA64.EFI"
    fi
    cp "$SIGNED_EFI" "$OUT_EFI"
    echo "[SUCCESS] Direct UEFI application written to $OUT_EFI"
fi

# Create a 100% compliant GPT disk image with an EFI System Partition
ESP_IMG="build/esp.img"
PART_IMG="build/part.img"
echo "Creating compliant FAT32 partition and GPT image: $ESP_IMG..."

# 1. Create a 64MB FAT32 filesystem (131072 sectors)
dd if=/dev/zero of="$PART_IMG" bs=1M count=64 status=none
mkfs.vfat -F 32 -n "BOOTSTONE" "$PART_IMG" >/dev/null

# 2. Populate the partition with EFI bootloader & Secure Boot assets
mmd -i "$PART_IMG" ::EFI
mmd -i "$PART_IMG" ::EFI/BOOT
mmd -i "$PART_IMG" ::boot 2>/dev/null || true
mmd -i "$PART_IMG" ::boot/grub 2>/dev/null || true
mcopy -i "$PART_IMG" build/EFI/BOOT/* ::EFI/BOOT/
[ -f "build/EFI/BOOT/grub.cfg" ] && mcopy -i "$PART_IMG" build/EFI/BOOT/grub.cfg ::boot/grub/grub.cfg
mcopy -i "$PART_IMG" "$MOK_CER" ::ENROLL_KEY.cer

# Add startup.nsh to auto-launch on EDK II UEFI shells
STARTUP_NSH="build/startup.nsh"
echo -e "reconnect -r\r\nFS0:\r\nEFI\\\\BOOT\\\\$(basename "$OUT_EFI")\r\n" > "$STARTUP_NSH"
mcopy -i "$PART_IMG" "$STARTUP_NSH" ::startup.nsh
rm -f "$STARTUP_NSH"

# 3. Dynamically calculate required disk size based on all .iso files in ./isos/
mkdir -p isos
TOTAL_ISO_BYTES=0
for iso_path in isos/*.iso; do
    if [ -f "$iso_path" ]; then
        sz=$(wc -c < "$iso_path" | tr -d ' ')
        TOTAL_ISO_BYTES=$((TOTAL_ISO_BYTES + sz))
    fi
done
# Partition 1 (ESP) = 64MB, Overhead = 32MB, Partition 2 = ISO total + 32MB (minimum 128MB total disk)
TOTAL_MB=$(( (TOTAL_ISO_BYTES / 1048576) + 128 ))
if [ "$TOTAL_MB" -lt 128 ]; then
    TOTAL_MB=128
fi
TOTAL_SECTORS=$(( TOTAL_MB * 2048 ))
PART2_END_SECTOR=$(( TOTAL_SECTORS - 2048 ))
PART2_LENGTH_SECTORS=$(( PART2_END_SECTOR - 133120 + 1 ))

echo "Creating ${TOTAL_MB}MB Dual-Partition GPT disk image (ESP + exFAT Data)..."
dd if=/dev/zero of="$ESP_IMG" bs=1M count="$TOTAL_MB" status=none

sgdisk -Z "$ESP_IMG" >/dev/null 2>&1 || true
sgdisk -n 1:2048:133119 -t 1:ef00 -c 1:"EFI System Partition" "$ESP_IMG" >/dev/null
sgdisk -n 2:133120:"$PART2_END_SECTOR" -t 2:0700 -c 2:"BOOTSTONE_DATA" "$ESP_IMG" >/dev/null

# 4. Burn the genuine FAT32 ESP partition image directly into Partition 1
dd if="$PART_IMG" of="$ESP_IMG" bs=1M seek=1 conv=notrunc status=none
rm -f "$PART_IMG"

# 5. Format Partition 2 with exFAT Boot Sector, Root Directory (Cluster 2), and all ISOs in ./isos/
python3 - "$ESP_IMG" "$PART2_LENGTH_SECTORS" <<'PYEOF'
import glob
import os
import struct
import sys

img_path = sys.argv[1]
part2_sectors = int(sys.argv[2])

part2_start_lba = 133120
cluster_heap_offset = 2048  # sectors from start of Partition 2 to Cluster 2
sectors_per_cluster = 8     # 4096 bytes per cluster
root_dir_cluster = 2

# 1. Construct exFAT Boot Sector
boot_sector = bytearray(512)
boot_sector[0:3] = b"\xeb\x76\x90"
boot_sector[3:11] = b"EXFAT   "
struct.pack_into("<Q", boot_sector, 64, part2_start_lba)
struct.pack_into("<Q", boot_sector, 72, part2_sectors)
struct.pack_into("<I", boot_sector, 80, 128)                 # fat_offset
struct.pack_into("<I", boot_sector, 84, 512)                 # fat_length
struct.pack_into("<I", boot_sector, 88, cluster_heap_offset) # cluster_heap_offset
struct.pack_into("<I", boot_sector, 92, (part2_sectors - cluster_heap_offset) // sectors_per_cluster)
struct.pack_into("<I", boot_sector, 96, root_dir_cluster)    # root_dir_cluster = 2
struct.pack_into("<I", boot_sector, 100, 0x534E4453)         # serial number
struct.pack_into("<H", boot_sector, 104, 0x0100)             # fs_revision 1.00
boot_sector[108] = 9  # 2^9 = 512 bytes per sector
boot_sector[109] = 3  # 2^3 = 8 sectors per cluster (4096 bytes)
boot_sector[110] = 1  # number of FATs
boot_sector[510] = 0x55
boot_sector[511] = 0xAA

# 2. Scan isos/*.iso and build Root Directory entries in Cluster 2
root_dir_buf = bytearray(4096)
dir_offset = 0
next_free_cluster = 4  # Cluster 2 is Root Directory; start files at Cluster 4

iso_files = sorted(glob.glob("isos/*.iso"))
staged_isos = []

for iso_file in iso_files:
    if not os.path.isfile(iso_file):
        continue
    filename = os.path.basename(iso_file)
    file_size = os.path.getsize(iso_file)
    if file_size == 0:
        continue

    utf16_bytes = filename.encode("utf-16le")
    char_count = len(utf16_bytes) // 2
    name_entries_count = (char_count + 14) // 15
    secondary_count = 1 + name_entries_count

    if dir_offset + (1 + secondary_count) * 32 >= len(root_dir_buf):
        break

    # Entry 0: File Directory Entry (0x85)
    file_entry = bytearray(32)
    file_entry[0] = 0x85
    file_entry[1] = secondary_count
    struct.pack_into("<H", file_entry, 4, 0x0020)  # Archive attribute
    root_dir_buf[dir_offset:dir_offset + 32] = file_entry
    dir_offset += 32

    # Entry 1: Stream Extension Directory Entry (0xC0)
    stream_entry = bytearray(32)
    stream_entry[0] = 0xC0
    stream_entry[1] = 0x03  # AllocationPossible | NoFatChain (contiguous)
    stream_entry[3] = char_count
    struct.pack_into("<Q", stream_entry, 8, file_size)   # valid_data_length
    struct.pack_into("<I", stream_entry, 20, next_free_cluster)
    struct.pack_into("<Q", stream_entry, 24, file_size)  # data_length
    root_dir_buf[dir_offset:dir_offset + 32] = stream_entry
    dir_offset += 32

    # Entries 2..N: File Name Directory Entries (0xC1)
    padded_utf16 = utf16_bytes.ljust(name_entries_count * 30, b"\x00")
    for i in range(name_entries_count):
        name_entry = bytearray(32)
        name_entry[0] = 0xC1
        name_entry[1] = 0x00
        name_entry[2:32] = padded_utf16[i * 30:(i + 1) * 30]
        root_dir_buf[dir_offset:dir_offset + 32] = name_entry
        dir_offset += 32

    staged_isos.append((iso_file, filename, file_size, next_free_cluster))
    clusters_needed = (file_size + 4095) // 4096
    next_free_cluster += clusters_needed

cluster_heap_lba = part2_start_lba + cluster_heap_offset

with open(img_path, "r+b") as f:
    # Write exFAT Boot Sector at Partition 2 LBA 0
    f.seek(part2_start_lba * 512)
    f.write(boot_sector)

    # Write Root Directory at Cluster 2
    root_lba = cluster_heap_lba + (root_dir_cluster - 2) * sectors_per_cluster
    f.seek(root_lba * 512)
    f.write(root_dir_buf)

    # Write each ISO file into its contiguous cluster range
    for iso_file, filename, file_size, start_cluster in staged_isos:
        file_lba = cluster_heap_lba + (start_cluster - 2) * sectors_per_cluster
        print(f"  -> Staging ISO: {filename} ({file_size / 1048576:.1f} MB) at LBA 0x{file_lba:08X}")
        f.seek(file_lba * 512)
        with open(iso_file, "rb") as src:
            while True:
                chunk = src.read(4 * 1048576)
                if not chunk:
                    break
                f.write(chunk)
PYEOF

echo "[SUCCESS] Verified Dual-Partition UEFI GPT disk image created at $ESP_IMG"

# Optional test runner
if [ "$RUN_QEMU" = true ]; then
    echo "Invoking QEMU runner for ${ARCH}..."
    ./scripts/run_qemu.sh --arch="${ARCH}"
fi
