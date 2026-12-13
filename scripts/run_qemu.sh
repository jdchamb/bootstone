#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Bootstone QEMU UEFI Hardware Simulator (scripts/run_qemu.sh)
# ==============================================================================
# What this script does:
# Launches a full virtual machine emulating either an x86_64 PC or an AArch64
# (ARM64) board with open-source TianoCore EDK II UEFI firmware (OVMF / AAVMF):
#   - Automatically locates the UEFI firmware ROM installed by Nix, Homebrew, or Linux.
#   - Enables native hardware virtualization (`-accel hvf` on macOS, `-enable-kvm` on Linux).
#   - Attaches `build/esp.img` as a virtual block drive and routes serial logs to your terminal.
#   - Disables network access (`-net none`) for isolated, deterministic boot testing.
# ==============================================================================

ARCH="x86_64"
for arg in "$@"; do
  case "$arg" in
    --arch=x86_64) ARCH="x86_64" ;;
    --arch=aarch64|--arch=arm64) ARCH="aarch64" ;;
  esac
done

echo "Starting QEMU UEFI simulation for $ARCH..."

if [ "$ARCH" = "x86_64" ]; then
    OVMF_CODE="${OVMF_CODE:-/run/current-system/sw/share/qemu/edk2-x86_64-code.fd}"
    if [ ! -f "$OVMF_CODE" ]; then
        OVMF_CODE="/usr/share/OVMF/OVMF_CODE.fd"
    fi
    if [ ! -f "$OVMF_CODE" ]; then
        OVMF_CODE="/usr/share/edk2-ovmf/x64/OVMF_CODE.fd"
    fi
    if [ ! -f "$OVMF_CODE" ]; then
        # Nix store QEMU share path
        QEMU_BIN="$(command -v qemu-system-x86_64 2>/dev/null || true)"
        if [ -n "$QEMU_BIN" ]; then
            NIX_OVMF="$(dirname "$QEMU_BIN")/../share/qemu/edk2-x86_64-code.fd"
            if [ -f "$NIX_OVMF" ]; then
                OVMF_CODE="$NIX_OVMF"
            fi
        fi
    fi
    if [ ! -f "$OVMF_CODE" ]; then
        # Homebrew on macOS
        OVMF_CODE="/opt/homebrew/share/qemu/edk2-x86_64-code.fd"
    fi

    # Acceleration flags: hvf on macOS, kvm on Linux
    ACCEL_FLAG=""
    if [ "$(uname -s)" = "Darwin" ]; then
        ACCEL_FLAG="-accel hvf"
    elif [ -e /dev/kvm ]; then
        ACCEL_FLAG="-enable-kvm"
    fi

    ESP_DRIVE="format=raw,file=fat:rw:build"
    if [ -f "build/esp.img" ]; then
        ESP_DRIVE="file=build/esp.img,format=raw"
    fi

    qemu-system-x86_64 \
        $ACCEL_FLAG \
        -m 4096 \
        -bios "$OVMF_CODE" \
        -drive "$ESP_DRIVE" \
        -net none \
        -serial stdio

elif [ "$ARCH" = "aarch64" ]; then
    AAVMF_CODE="${AAVMF_CODE:-/run/current-system/sw/share/qemu/edk2-aarch64-code.fd}"
    if [ ! -f "$AAVMF_CODE" ]; then
        AAVMF_CODE="/usr/share/AAVMF/AAVMF_CODE.fd"
    fi
    if [ ! -f "$AAVMF_CODE" ]; then
        AAVMF_CODE="/usr/share/edk2/aarch64/QEMU_EFI.fd"
    fi
    if [ ! -f "$AAVMF_CODE" ]; then
        # Nix store QEMU share path
        QEMU_BIN="$(command -v qemu-system-aarch64 2>/dev/null || true)"
        if [ -n "$QEMU_BIN" ]; then
            NIX_EDK2="$(dirname "$QEMU_BIN")/../share/qemu/edk2-aarch64-code.fd"
            if [ -f "$NIX_EDK2" ]; then
                AAVMF_CODE="$NIX_EDK2"
            fi
        fi
    fi
    if [ ! -f "$AAVMF_CODE" ]; then
        # Homebrew on Apple Silicon macOS
        AAVMF_CODE="/opt/homebrew/share/qemu/edk2-aarch64-code.fd"
    fi

    ACCEL_FLAG=""
    if [ "$(uname -s)" = "Darwin" ] && [ "$(uname -m)" = "arm64" ]; then
        ACCEL_FLAG="-accel hvf -cpu host"
    else
        ACCEL_FLAG="-cpu cortex-a57"
    fi

    if [ -f "build/esp.img" ]; then
        ESP_DRIVE="-drive id=esp,file=build/esp.img,format=raw,if=none -device virtio-blk-pci,drive=esp"
    else
        ESP_DRIVE="-drive format=raw,file=fat:rw:build"
    fi

    qemu-system-aarch64 \
        $ACCEL_FLAG \
        -M virt \
        -m 4096 \
        -bios "$AAVMF_CODE" \
        -device ramfb \
        -device qemu-xhci \
        -device usb-kbd \
        $ESP_DRIVE \
        -net none \
        -serial stdio
fi
