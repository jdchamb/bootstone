#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone Interactive USB Drive Installer
# Safely partitions a physical external USB drive with:
#   - Partition 1 (ESP): FAT32 EFI System Partition (BOOTAA64.EFI + BOOTX64.EFI)
#   - Partition 2 (Data): Full remaining capacity formatted as exFAT (BOOTSTONE_DATA)
# ==============================================================================

# Auto-enter Nix reproducible environment if rust/cargo or signing tools are not functional in host
if [ -z "${BOOTSTONE_NIX_ACTIVE:-}" ] && { ! cargo --version >/dev/null 2>&1 || ! command -v osslsigncode >/dev/null 2>&1; }; then
    if command -v nix >/dev/null 2>&1 && [ -f "flake.nix" ]; then
        echo "[INFO] Entering Nix reproducible development environment..."
        export BOOTSTONE_NIX_ACTIVE=1
        exec nix develop --command bash "$0" "$@"
    fi
fi

DRY_RUN=false
TARGET_DISK=""
UPDATE_ESP_ONLY=false

for arg in "$@"; do
  case "$arg" in
    --dry-run|--list)
      DRY_RUN=true
      ;;
    --update-esp)
      UPDATE_ESP_ONLY=true
      ;;
    /dev/*)
      TARGET_DISK="$arg"
      ;;
    --help|-h)
      echo "Usage: ./scripts/install_usb.sh [--dry-run] [--update-esp] [/dev/diskN | /dev/sdX]"
      exit 0
      ;;
  esac
done

echo "========================================================"
echo " Bootstone Bare-Metal UEFI Multi-Boot USB Installer"
echo "========================================================"

# 1. Ensure Secure Boot MOK keypair and signed universal UEFI payloads are built
KEYS_DIR="keys"
MOK_KEY="${KEYS_DIR}/bootstone_mok.key"
MOK_CRT="${KEYS_DIR}/bootstone_mok.crt"
MOK_CER="${KEYS_DIR}/BOOTSTONE_MOK.cer"

if [ ! -f "$MOK_KEY" ] || [ ! -f "$MOK_CRT" ] || [ ! -f "$MOK_CER" ]; then
    echo "[Step 1a] Generating project MOK keypair in ${KEYS_DIR}/..."
    mkdir -p "$KEYS_DIR"
    openssl req -new -x509 -newkey rsa:2048 -nodes -days 3650 \
        -keyout "$MOK_KEY" \
        -out "$MOK_CRT" \
        -subj "/CN=Bootstone Multi-Bootloader MOK/" >/dev/null 2>&1
    openssl x509 -in "$MOK_CRT" -outform DER -out "$MOK_CER" >/dev/null 2>&1
fi

echo "[Step 1b] Building Bootstone UEFI payloads (aarch64 + x86_64)..."
if cargo --version >/dev/null 2>&1; then
    cargo build --target aarch64-unknown-uefi --release
    cargo build --target x86_64-unknown-uefi --release
elif command -v nix >/dev/null 2>&1; then
    nix develop --command bash -c "cargo build --target aarch64-unknown-uefi --release && cargo build --target x86_64-unknown-uefi --release"
else
    echo "[ERROR] Working cargo toolchain not found."
    echo "Please configure rustup (e.g. 'rustup default stable') or install Nix."
    exit 1
fi

mkdir -p build/EFI/BOOT
cp "$MOK_CER" "build/EFI/BOOT/ENROLL_KEY.cer"
cp "$MOK_CER" "build/ENROLL_KEY.cer"

# Sign binaries using osslsigncode or sbsign
sign_bin() {
    local src="$1"
    local dst="$2"
    rm -f "$dst"
    if command -v osslsigncode >/dev/null 2>&1; then
        osslsigncode sign -certs "$MOK_CRT" -key "$MOK_KEY" -in "$src" -out "$dst" >/dev/null 2>&1
    elif command -v sbsign >/dev/null 2>&1; then
        sbsign --key "$MOK_KEY" --cert "$MOK_CRT" --output "$dst" "$src" >/dev/null 2>&1
    else
        cp "$src" "$dst"
    fi
}

EFI_X64="target/x86_64-unknown-uefi/release/bootstone.efi"
[ ! -f "$EFI_X64" ] && EFI_X64="target/x86_64-unknown-uefi/release/bootstone.efi"
EFI_AA64="target/aarch64-unknown-uefi/release/bootstone.efi"
[ ! -f "$EFI_AA64" ] && EFI_AA64="target/aarch64-unknown-uefi/release/bootstone.efi"

sign_bin "$EFI_X64" "build/bootstone_x86_64_signed.efi"
sign_bin "$EFI_AA64" "build/bootstone_aarch64_signed.efi"

# Ensure fallback binaries are NOT present on Live USB media (prevents HP/Dell/Lenovo NVRAM loop)
rm -f "build/EFI/BOOT/fbx64.efi" "build/EFI/BOOT/fbaa64.efi"

# Stage x86_64 Boot Chain (Hybrid Architecture: 100% Promptless Out-of-the-Box Secure Boot):
#   Firmware (MS CA) -> Microsoft-signed Shim (BOOTX64.EFI) -> Debian-signed GRUB2 (grubx64.efi)
#   -> Debian-signed Kernel (vmlinuz) -> Bootstone In-Memory Initramfs Engine (initrd.img)
#   Bypasses HP Sure Start, Dell Secured-Core, and Lenovo NVRAM lockouts without MOK prompts!
SIGNED_BASE="vendor/signed-base/x86_64"
if [ ! -f "$SIGNED_BASE/shimx64.efi" ] || [ ! -f "$SIGNED_BASE/grubx64.efi" ] || [ ! -f "$SIGNED_BASE/vmlinuz" ]; then
    echo "[Step 1c] Fetching official signed base (Shim + GRUB + Kernel)..."
    ./scripts/fetch_signed_base.sh
fi

if [ -f "$SIGNED_BASE/shimx64.efi" ] && [ -f "$SIGNED_BASE/grubx64.efi" ] && [ -f "$SIGNED_BASE/vmlinuz" ]; then
    echo "[OK] Staging 100% Out-of-the-Box Secure Boot Base for x86_64..."
    # 1. Microsoft-signed Shim as default boot entry
    cp "$SIGNED_BASE/shimx64.efi" "build/EFI/BOOT/BOOTX64.EFI"
    # 2. Debian-signed GRUB2 as secondary loader (trusted promptlessly by Shim)
    cp "$SIGNED_BASE/grubx64.efi" "build/EFI/BOOT/grubx64.efi"
    # 3. Debian-signed Linux kernel
    cp "$SIGNED_BASE/vmlinuz"     "build/EFI/BOOT/vmlinuz"
    # 4. Bootstone Fast-Boot Initramfs (with complete USB, NVMe, and exFAT drivers)
    ./scripts/build_initramfs.sh x86_64
    cp "build/initrd.img"         "build/EFI/BOOT/initrd.img"
    # 5. Bootstone bare-metal UEFI binary (also kept available on ESP)
    cp "build/bootstone_x86_64_signed.efi" "build/EFI/BOOT/bootstone.efi"
    [ -f "$SIGNED_BASE/mmx64.efi" ] && cp "$SIGNED_BASE/mmx64.efi" "build/EFI/BOOT/mmx64.efi"

    # 6. Generate grub.cfg
    cat << 'GRUBEOF' > "build/EFI/BOOT/grub.cfg"
set default=0
set timeout=0

menuentry "Bootstone" {
    search --no-floppy --file --set=root /EFI/BOOT/vmlinuz
    linux /EFI/BOOT/vmlinuz console=tty0 loglevel=4 rdinit=/init
    initrd /EFI/BOOT/initrd.img
}
GRUBEOF
    mkdir -p build/boot/grub
    cp "build/EFI/BOOT/grub.cfg" "build/boot/grub/grub.cfg"
else
    cp "build/bootstone_x86_64_signed.efi" "build/EFI/BOOT/BOOTX64.EFI"
    echo "[OK] Staged direct signed payload for x86_64"
fi

# Stage Shim (AArch64)
if [ -f "vendor/shim/aarch64/shimaa64.efi" ]; then
    cp "vendor/shim/aarch64/shimaa64.efi" "build/EFI/BOOT/BOOTAA64.EFI"
    cp "vendor/shim/aarch64/mmaa64.efi"   "build/EFI/BOOT/mmaa64.efi"
    cp "build/bootstone_aarch64_signed.efi" "build/EFI/BOOT/grubaa64.efi"
    echo "[OK] Staged Microsoft-Signed Shim for AArch64 (grubaa64.efi target)"
else
    cp "build/bootstone_aarch64_signed.efi" "build/EFI/BOOT/BOOTAA64.EFI"
    echo "[OK] Staged direct signed payload for AArch64"
fi
echo ""

OS_NAME="$(uname -s)"

# ------------------------------------------------------------------------------
# macOS Disk Discovery & Provisioning
# ------------------------------------------------------------------------------
if [ "$OS_NAME" = "Darwin" ]; then
    echo "[Step 2] Scanning for external physical USB drives (macOS)..."
    CANDIDATE_DISKS=()
    while IFS= read -r line; do
        if [[ "$line" =~ ^(/dev/disk[0-9]+) ]]; then
            d="${BASH_REMATCH[1]}"
            CANDIDATE_DISKS+=("$d")
        fi
    done < <(diskutil list external physical)

    if [ "${#CANDIDATE_DISKS[@]}" -eq 0 ]; then
        echo "[ERROR] No external physical drives detected! Please plug in a USB drive."
        exit 1
    fi

    echo "Detected External Physical Drives:"
    echo "--------------------------------------------------------"
    idx=1
    for d in "${CANDIDATE_DISKS[@]}"; do
        size_info=$(diskutil info "$d" | awk -F': *' '/Disk Size/ {print $2}')
        media_name=$(diskutil info "$d" | awk -F': *' '/Device \/ Media Name/ {print $2}')
        protocol=$(diskutil info "$d" | awk -F': *' '/Protocol/ {print $2}')
        echo "  [$idx] $d  —  ${media_name:-External Drive} (${size_info}, ${protocol})"
        idx=$((idx + 1))
    done
    echo "--------------------------------------------------------"

    if [ "$DRY_RUN" = true ]; then
        echo "[DRY-RUN] Exiting without modifying any disks."
        exit 0
    fi

    if [ -z "$TARGET_DISK" ]; then
        read -r -p "Select drive number [1-${#CANDIDATE_DISKS[@]}] (or 'q' to quit): " choice
        if [[ "$choice" == "q" || "$choice" == "Q" ]]; then
            echo "Canceled."
            exit 0
        fi
        if ! [[ "$choice" =~ ^[0-9]+$ ]] || [ "$choice" -lt 1 ] || [ "$choice" -gt "${#CANDIDATE_DISKS[@]}" ]; then
            echo "[ERROR] Invalid selection: $choice"
            exit 1
        fi
        TARGET_DISK="${CANDIDATE_DISKS[$((choice - 1))]}"
    fi

    # Strict Safety Verification on TARGET_DISK
    case "$TARGET_DISK" in
        /dev/disk0|/dev/disk1|/dev/disk2|/dev/disk3|/dev/disk0s*|/dev/disk1s*|/dev/disk2s*|/dev/disk3s*)
            echo "[FATAL] Refusing to operate on protected system disk: $TARGET_DISK"
            exit 1
            ;;
    esac

    IS_INTERNAL=$(diskutil info "$TARGET_DISK" | awk -F': *' '/Device Location/ {print $2}')
    IS_VIRTUAL=$(diskutil info "$TARGET_DISK" | awk -F': *' '/Virtual/ {print $2}')
    if [ "$IS_INTERNAL" = "Internal" ] || [ "$IS_VIRTUAL" = "Yes" ]; then
        echo "[FATAL] Safety check failed: $TARGET_DISK is marked Internal ($IS_INTERNAL) or Virtual ($IS_VIRTUAL)."
        exit 1
    fi

    DISK_ID="${TARGET_DISK#/dev/}"
    ESP_PART="/dev/${DISK_ID}s1"
    DATA_PART="/dev/${DISK_ID}s2"

    if [ "$UPDATE_ESP_ONLY" = false ] && diskutil list "$TARGET_DISK" | grep -q "SNDS_ESP"; then
        echo ""
        echo "Detected existing Bootstone installation on $TARGET_DISK."
        echo "  Partition 1: SNDS_ESP (EFI System Partition)"
        echo "  Partition 2: BOOTSTONE (Data & ISOs)"
        echo ""
        read -r -p "Update EFI bootloader ONLY (preserves existing ISOs and data)? [Y/n]: " update_choice
        if [[ "$update_choice" =~ ^[Yy]$ || -z "$update_choice" ]]; then
            UPDATE_ESP_ONLY=true
        fi
    fi

    if [ "$UPDATE_ESP_ONLY" = true ]; then
        echo ""
        echo "[INFO] Updating EFI System Partition on $ESP_PART (preserving all data on $DATA_PART)..."
    else
        echo ""
        echo "Selected Target Drive: $TARGET_DISK"
        diskutil list "$TARGET_DISK"
        echo ""
        echo "WARNING: ALL DATA ON $TARGET_DISK WILL BE PERMANENTLY ERASED!"
        read -r -p "Type 'YES' (in all caps) to partition and install Bootstone on $TARGET_DISK: " confirm
        if [ "$confirm" != "YES" ]; then
            echo "Aborted by user."
            exit 0
        fi

        smart_unmount_macos() {
            local disk="$1"
            if ! diskutil unmountDisk "$disk" 2>/dev/null; then
                echo "[INFO] Standard unmount dissented by background scanner; forcing unmount of $disk..."
                sudo diskutil unmountDisk force "$disk"
            fi
        }

        echo ""
        echo "[Step 3] Partitioning $TARGET_DISK (GPT: 200MB EFI System Partition + Full exFAT Data)..."
        smart_unmount_macos "$TARGET_DISK"
        if ! diskutil partitionDisk "$TARGET_DISK" GPT ExFAT "BOOTSTONE" R; then
            echo "[INFO] Retrying partitionDisk after forced unmount..."
            sudo diskutil unmountDisk force "$TARGET_DISK"
            sudo diskutil partitionDisk "$TARGET_DISK" GPT ExFAT "BOOTSTONE" R
        fi
    fi

    echo ""
    echo "[Step 4] Building 200MB FAT32 EFI System Partition image and writing to $ESP_PART..."
    ESP_TMP_IMG="build/usb_esp_part.img"
    dd if=/dev/zero of="$ESP_TMP_IMG" bs=1M count=200 status=none
    if command -v mkfs.vfat >/dev/null 2>&1; then
        mkfs.vfat -F 32 -n "SNDS_ESP" "$ESP_TMP_IMG" >/dev/null
        mmd -i "$ESP_TMP_IMG" ::EFI
        mmd -i "$ESP_TMP_IMG" ::EFI/BOOT
        mmd -i "$ESP_TMP_IMG" ::boot 2>/dev/null || true
        mmd -i "$ESP_TMP_IMG" ::boot/grub 2>/dev/null || true
        mcopy -i "$ESP_TMP_IMG" build/EFI/BOOT/* ::EFI/BOOT/
        [ -f "build/EFI/BOOT/grub.cfg" ] && mcopy -i "$ESP_TMP_IMG" build/EFI/BOOT/grub.cfg ::boot/grub/grub.cfg
        mcopy -i "$ESP_TMP_IMG" "$MOK_CER" ::ENROLL_KEY.cer
        printf "reconnect -r\r\nFS0:\r\nEFI\\\\BOOT\\\\BOOTAA64.EFI\r\n" > "build/startup.nsh"
        mcopy -i "$ESP_TMP_IMG" "build/startup.nsh" ::startup.nsh
        rm -f "build/startup.nsh"
    else
        /nix/var/nix/profiles/default/bin/nix develop --command bash -c "
            mkfs.vfat -F 32 -n 'SNDS_ESP' '$ESP_TMP_IMG' >/dev/null
            mmd -i '$ESP_TMP_IMG' ::EFI
            mmd -i '$ESP_TMP_IMG' ::EFI/BOOT
            mmd -i '$ESP_TMP_IMG' ::boot 2>/dev/null || true
            mmd -i '$ESP_TMP_IMG' ::boot/grub 2>/dev/null || true
            mcopy -i '$ESP_TMP_IMG' build/EFI/BOOT/* ::EFI/BOOT/
            [ -f 'build/EFI/BOOT/grub.cfg' ] && mcopy -i '$ESP_TMP_IMG' build/EFI/BOOT/grub.cfg ::boot/grub/grub.cfg
            mcopy -i '$ESP_TMP_IMG' '$MOK_CER' ::ENROLL_KEY.cer
            printf 'reconnect -r\r\nFS0:\r\nEFI\\\\\\\\BOOT\\\\\\\\BOOTAA64.EFI\r\n' > 'build/startup.nsh'
            mcopy -i '$ESP_TMP_IMG' 'build/startup.nsh' ::startup.nsh
            rm -f 'build/startup.nsh'
        "
    fi
    diskutil unmount force "$ESP_PART" >/dev/null 2>&1 || sudo diskutil unmount force "$ESP_PART" >/dev/null 2>&1 || true
    sudo dd if="$ESP_TMP_IMG" of="/dev/r${DISK_ID}s1" bs=4M status=none conv=sync
    rm -f "$ESP_TMP_IMG"
    diskutil mount "$DATA_PART" >/dev/null 2>&1 || true
    echo "[OK] Installed BOOTAA64.EFI and BOOTX64.EFI to $ESP_PART"

    echo ""
    echo "========================================================"
    echo " [SUCCESS] Bootstone USB Drive Ready on $TARGET_DISK!"
    echo "========================================================"
    diskutil list "$TARGET_DISK"
    echo ""
    echo "Your exFAT volume is mounted at /Volumes/BOOTSTONE."
    echo "Drop .iso files directly into /Volumes/BOOTSTONE or organize them into any folders you like!"

# ------------------------------------------------------------------------------
# Linux Disk Discovery & Provisioning
# ------------------------------------------------------------------------------
elif [ "$OS_NAME" = "Linux" ]; then
    echo "[Step 2] Scanning for external USB/removable drives (Linux)..."
    lsblk -d -o NAME,SIZE,MODEL,TRAN,RM
    if [ "$DRY_RUN" = true ]; then
        echo "[DRY-RUN] Exiting without modifying any disks."
        exit 0
    fi

    if [ -z "$TARGET_DISK" ]; then
        read -r -p "Enter target device path (e.g. /dev/sdb): " TARGET_DISK
    fi

    if [ ! -b "$TARGET_DISK" ]; then
        echo "[ERROR] Block device not found: $TARGET_DISK"
        exit 1
    fi

    if mount | grep -q "^${TARGET_DISK}.* on / "; then
        echo "[FATAL] Refusing to format root system disk: $TARGET_DISK"
        exit 1
    fi

    echo ""
    lsblk "$TARGET_DISK"
    echo "WARNING: ALL DATA ON $TARGET_DISK WILL BE PERMANENTLY ERASED!"
    read -r -p "Type 'YES' (in all caps) to partition and install Bootstone on $TARGET_DISK: " confirm
    if [ "$confirm" != "YES" ]; then
        echo "Aborted by user."
        exit 0
    fi

    sudo umount "${TARGET_DISK}"* 2>/dev/null || true
    sudo parted -s "$TARGET_DISK" \
        mklabel gpt \
        mkpart "BOOTSTONE_ESP" fat32 1MiB 201MiB \
        set 1 esp on \
        mkpart "BOOTSTONE_DATA" 201MiB 100%

    if [[ "$TARGET_DISK" =~ nvme|mmcblk ]]; then
        ESP_PART="${TARGET_DISK}p1"
        DATA_PART="${TARGET_DISK}p2"
    else
        ESP_PART="${TARGET_DISK}1"
        DATA_PART="${TARGET_DISK}2"
    fi

    sudo mkfs.vfat -F 32 -n "SNDS_ESP" "$ESP_PART"
    sudo mkfs.exfat -L "BOOTSTONE" "$DATA_PART"

    ESP_MNT="$(mktemp -d /tmp/bootstone_esp.XXXXXX)"
    sudo mount "$ESP_PART" "$ESP_MNT"
    sudo mkdir -p "$ESP_MNT/EFI/BOOT"
    sudo cp build/EFI/BOOT/* "$ESP_MNT/EFI/BOOT/"
    sudo cp "$MOK_CER" "$ESP_MNT/ENROLL_KEY.cer"
    sudo umount "$ESP_MNT"
    rmdir "$ESP_MNT"

    sync
    echo "[SUCCESS] Bootstone USB Drive Ready on $TARGET_DISK!"
    echo "Drop .iso files directly onto the BOOTSTONE exFAT partition or organize them into any folders you like!"
fi
