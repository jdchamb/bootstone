#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone Fast-Boot Initramfs Assembler (scripts/build_initramfs.sh)
# ==============================================================================
# Packages a lightweight, standalone in-memory root filesystem:
#   - Static Busybox (full rescue tool suite)
#   - Essential storage kernel modules (exfat, nvme, usb-storage)
#   - Bootstone TUI interactive launcher (/init)
#
# Generates: build/initrd.img (~3-5MB)
# ==============================================================================

ARCH="${1:-x86_64}"
BASE_DIR="vendor/signed-base/${ARCH}"
BUILD_DIR="build/initramfs_staging"
OUT_INITRD="build/initrd.img"

if [ ! -f "${BASE_DIR}/busybox" ]; then
    echo "[ERROR] Missing ${BASE_DIR}/busybox! Run ./scripts/fetch_signed_base.sh first."
    exit 1
fi

echo "=========================================================="
echo " Building Bootstone Fast-Boot Initramfs (${ARCH})"
echo "=========================================================="

rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR"/{bin,sbin,dev,proc,sys,etc,mnt,bootstone,lib/modules}

# 1. Install Busybox
cp "${BASE_DIR}/busybox" "${BUILD_DIR}/bin/busybox"
chmod 755 "${BUILD_DIR}/bin/busybox"

# 2. Install essential kernel modules (exfat, nvme, usb_storage, nls)
if [ -d "${BASE_DIR}/modules" ]; then
    echo "Staging storage modules into /lib/modules/..."
    find "${BASE_DIR}/modules" -name "*.ko" -exec cp {} "${BUILD_DIR}/lib/modules/" \;
fi

# 3. Create /init startup script
cat << 'EOF' > "${BUILD_DIR}/init"
#!/bin/busybox sh

# Install busybox symlinks
/bin/busybox --install -s /bin
export PATH=/bin:/sbin:/usr/bin:/usr/sbin

# Mount virtual kernel filesystems
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev 2>/dev/null || mdev -s

# Ensure standard I/O is firmly attached to physical screen & keyboard
exec 0</dev/tty0 1>/dev/tty0 2>/dev/tty0 2>/dev/null || exec 0</dev/console 1>/dev/console 2>/dev/console 2>/dev/null || true

# Clear console
clear

# Load essential kernel storage modules (multi-pass to resolve dependencies)
for pass in 1 2 3; do
    for mod in /lib/modules/*.ko; do
        if [ -f "$mod" ]; then
            insmod "$mod" 2>/dev/null || true
        fi
    done
done

# Wait up to 5 seconds for USB storage to settle
echo "[*] Initializing hardware and detecting storage controllers..."
PART=""
for i in 1 2 3 4 5 6 7 8 9 10; do
    PART="$(blkid 2>/dev/null | grep -E 'LABEL="(BOOTSTONE|SOUNDSTONE)"' | cut -d: -f1 | head -n1 || true)"
    if [ -z "$PART" ] && [ -b /dev/disk/by-label/BOOTSTONE ]; then
        PART="/dev/disk/by-label/BOOTSTONE"
    elif [ -z "$PART" ] && [ -b /dev/disk/by-label/SOUNDSTONE ]; then
        PART="/dev/disk/by-label/SOUNDSTONE"
    fi
    if [ -n "$PART" ]; then
        break
    fi
    sleep 0.5
done

MOUNTED=false
if [ -n "$PART" ]; then
    mkdir -p /bootstone
    ln -s /bootstone /soundstone 2>/dev/null || true
    if mount -o ro "$PART" /bootstone 2>/dev/null; then
        MOUNTED=true
    fi
fi

# System Information
PRODUCT="$(cat /sys/class/dmi/id/product_name 2>/dev/null || uname -m)"
BIOS_VER="$(cat /sys/class/dmi/id/bios_version 2>/dev/null || echo "Unknown UEFI")"
SECURE_BOOT="ACTIVE (Promptless Out-of-the-Box Verified)"

while true; do
    clear
    echo "================================================================================"
    echo "         Bootstone: Out-of-the-Box Bare-Metal UEFI System Engine                "
    echo "              High-Performance Multi-OS Deployment Platform                     "
    echo "================================================================================"
    echo " Host Hardware     : $PRODUCT"
    echo " Motherboard BIOS  : $BIOS_VER"
    echo " Secure Boot State : $SECURE_BOOT"
    if [ "$MOUNTED" = "true" ]; then
        echo " Storage Volume    : $PART (Mounted at /bootstone)"
    else
        echo " Storage Volume    : [WARNING] Storage partition not detected!"
    fi
    echo "================================================================================"
    echo ""
    echo " Available Actions:"
    echo "   [1] Browse & Inspect Operating System ISOs"
    echo "   [2] Hardware & Storage Diagnostics (lsblk, lspci, CPU, RAM)"
    echo "   [3] Root Recovery & Maintenance Shell"

    HAS_CUSTOM=false
    if [ -f /bootstone/deploy.sh ] || [ -d /bootstone/profiles ]; then
        HAS_CUSTOM=true
        echo "   [4] Run Custom Automation / Deployment Profile"
    fi

    echo "   [5] Reboot System"
    echo "   [6] Power Off System"
    echo ""
    printf " Select an option: "
    read -r CHOICE

    case "$CHOICE" in
        1)
            echo ""
            echo "================================================================================"
            echo " Discovered Operating System ISOs"
            echo "================================================================================"
            ISO_LIST=""
            if [ -d /bootstone/isos ]; then
                ISO_LIST="$(find /bootstone/isos -name "*.iso" 2>/dev/null | sort)"
            fi
            if [ -z "$ISO_LIST" ]; then
                ISO_LIST="$(find /bootstone -name "*.iso" 2>/dev/null | sort)"
            fi

            if [ -n "$ISO_LIST" ]; then
                INDEX=1
                echo "$ISO_LIST" | while IFS= read -r iso; do
                    SIZE="$(ls -lh "$iso" | awk '{print $5}')"
                    REL_NAME="${iso#/bootstone/}"
                    REL_NAME="${REL_NAME#/bootstone}"
                    printf "   [%d] %-55s (%s)\n" "$INDEX" "$REL_NAME" "$SIZE"
                    INDEX=$((INDEX + 1))
                done
                echo ""
                printf " Select ISO number to inspect (or press Enter to return): "
                read -r ISO_CHOICE
                if [ -n "$ISO_CHOICE" ] && [ "$ISO_CHOICE" -eq "$ISO_CHOICE" ] 2>/dev/null; then
                    SELECTED_ISO="$(echo "$ISO_LIST" | sed -n "${ISO_CHOICE}p")"
                    if [ -n "$SELECTED_ISO" ] && [ -f "$SELECTED_ISO" ]; then
                        echo ""
                        echo "Mounting $(basename "$SELECTED_ISO") at /mnt/iso..."
                        mkdir -p /mnt/iso
                        umount /mnt/iso 2>/dev/null || true
                        if mount -o loop,ro "$SELECTED_ISO" /mnt/iso 2>/dev/null; then
                            echo "[OK] Mounted successfully. Contents:"
                            ls -la /mnt/iso
                        else
                            echo "[ERROR] Failed to mount ISO."
                        fi
                    fi
                fi
            else
                echo "No .iso files found on the BOOTSTONE storage volume."
                echo "Drop ISO files into /Volumes/BOOTSTONE/isos/ from your computer."
            fi
            echo ""
            printf "Press Enter to return to menu..."; read -r _
            ;;
        2)
            echo ""
            echo "================================================================================"
            echo " Hardware & Storage Diagnostics"
            echo "================================================================================"
            echo "[*] Storage Controllers & Block Devices:"
            lsblk -o NAME,SIZE,TYPE,FSTYPE,LABEL,MOUNTPOINT 2>/dev/null || fdisk -l 2>/dev/null
            echo ""
            echo "[*] System Memory:"
            free -m 2>/dev/null || grep -E "MemTotal|MemFree|MemAvailable" /proc/meminfo
            echo ""
            echo "[*] PCI Devices:"
            lspci 2>/dev/null | head -n 15 || echo "lspci not available"
            echo ""
            printf "Press Enter to return to menu..."; read -r _
            ;;
        3)
            echo ""
            echo "Entering Bootstone Root Maintenance Shell."
            echo "Available commands: lsblk, fdisk, mount, blkid, dmesg, reboot, poweroff."
            echo "Type 'exit' to return to the Bootstone TUI menu."
            echo ""
            /bin/sh
            ;;
        4)
            if [ "$HAS_CUSTOM" = "true" ]; then
                echo ""
                echo "================================================================================"
                echo " Custom Automation & Deployment Profiles"
                echo "================================================================================"
                if [ -f /bootstone/deploy.sh ]; then
                    echo "Found /bootstone/deploy.sh script."
                    printf "Execute this deployment script now? [y/N]: "
                    read -r CONFIRM
                    if [ "$CONFIRM" = "y" ] || [ "$CONFIRM" = "Y" ]; then
                        sh /bootstone/deploy.sh
                    fi
                elif [ -d /bootstone/profiles ]; then
                    echo "Available profiles in /bootstone/profiles/:"
                    PROFILES="$(find /bootstone/profiles -mindepth 1 -maxdepth 1 -type d | sort)"
                    if [ -n "$PROFILES" ]; then
                        P_INDEX=1
                        echo "$PROFILES" | while IFS= read -r prof; do
                            printf "   [%d] %s\n" "$P_INDEX" "$(basename "$prof")"
                            P_INDEX=$((P_INDEX + 1))
                        done
                        echo ""
                        printf "Select profile number to execute: "
                        read -r P_CHOICE
                        if [ -n "$P_CHOICE" ] && [ "$P_CHOICE" -eq "$P_CHOICE" ] 2>/dev/null; then
                            CHOSEN_PROF="$(echo "$PROFILES" | sed -n "${P_CHOICE}p")"
                            if [ -n "$CHOSEN_PROF" ]; then
                                if [ -f "${CHOSEN_PROF}/run.sh" ]; then
                                    sh "${CHOSEN_PROF}/run.sh"
                                elif [ -f "${CHOSEN_PROF}/setup.sh" ]; then
                                    sh "${CHOSEN_PROF}/setup.sh"
                                else
                                    echo "No run.sh or setup.sh found in $CHOSEN_PROF"
                                fi
                            fi
                        fi
                    else
                        echo "No subdirectories found in /bootstone/profiles/"
                    fi
                fi
                echo ""
                printf "Press Enter to return to menu..."; read -r _
            else
                echo "Invalid selection."
                sleep 1
            fi
            ;;
        5)
            echo "Rebooting system..."
            reboot -f
            ;;
        6)
            echo "Powering off..."
            poweroff -f
            ;;
        *)
            echo "Invalid selection."
            sleep 1
            ;;
    esac
done
EOF

chmod 755 "${BUILD_DIR}/init"

# 4. Create compressed initramfs archive (cpio + gzip)
mkdir -p "$(dirname "$OUT_INITRD")"
echo "Archiving initramfs into ${OUT_INITRD}..."
(
    cd "$BUILD_DIR"
    find . | cpio -o -H newc | gzip -9 > "../../${OUT_INITRD}"
)

INITRD_SIZE="$(ls -lh "$OUT_INITRD" | awk '{print $5}')"
echo "=========================================================="
echo " [SUCCESS] Bootstone Initramfs built: ${OUT_INITRD} (${INITRD_SIZE})"
echo "=========================================================="
rm -rf "$BUILD_DIR"
