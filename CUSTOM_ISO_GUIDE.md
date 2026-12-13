# Bootstone: Custom ISO Integration & Architecture Guide

> **Audience:** This document is written for autonomous AI agents and systems engineers tasked with building, signing, and integrating a custom operating system ISO into the **Bootstone** bare-metal UEFI multi-boot environment.

---

## 1. Executive Summary: What is Bootstone?

**Bootstone** is a pure Rust (`#![no_std]`), bare-metal UEFI multi-bootloader designed to turn any standard USB flash drive or external SSD into an enterprise-grade multi-OS deployment device.

Unlike traditional multi-boot tools (e.g., Ventoy, GRUB loopback), Bootstone:
1. **Contains Zero C/Assembly Legacy Bloat:** Pure, safe `#![no_std]` Rust targeting `x86_64-unknown-uefi` and `aarch64-unknown-uefi`.
2. **Maintains Full Secure Boot & BitLocker Compatibility:** Utilizes an official Microsoft-signed **Shim + MOK (Machine Owner Key)** chainload architecture. It does **not** disable Secure Boot in BIOS or set `MokSBState` validation bypasses, which means it **never invalidates Windows BitLocker TPM PCR 7 / PCR 11 measurements**.
3. **Implements In-Memory Virtual Block I/O:** Parses raw ISO9660 / El Torito filesystem metadata directly off an exFAT partition, exposes the selected ISO as a virtual UEFI block device, and transfers control to the target OS's EFI bootloader with a synthesized Device Path.
4. **Is Multi-Architecture:** Supports both **x86_64** (Intel/AMD) and **AArch64** (ARM64) from the same USB disk.

---

## 2. Disk Architecture & Layout

When provisioned by Bootstone (via `scripts/install_usb.sh` or `scripts/build.sh`), target disks adhere to a strict GPT partition scheme:

```text
+-----------------------------------------------------------------------------------------+
| GUID Partition Table (GPT)                                                              |
+-----------------------------------------------------------------------------------------+
| Partition 1: EFI System Partition (ESP) | Partition 2: Data Volume                      |
| Format:      FAT32 (200 MiB)            | Format:      exFAT (Remaining Disk Capacity)  |
| Label:       SNDS_ESP                   | Label:       BOOTSTONE                       |
| Content:     Shim + MokManager +        | Content:     /isos/*.iso                      |
|              Signed Bootstone payload  |              (Your custom ISO lives here)     |
+-----------------------------------------------------------------------------------------+
```

### Partition 1: EFI System Partition (`SNDS_ESP`) File Tree
```text
/
├── EFI/
│   └── BOOT/
│       ├── BOOTX64.EFI        # Official Microsoft-Signed Shim (x86_64)
│       ├── BOOTAA64.EFI       # Official Microsoft-Signed Shim (AArch64)
│       ├── grubx64.efi        # Bootstone x86_64 payload (Signed by Project MOK)
│       ├── grubaa64.efi       # Bootstone AArch64 payload (Signed by Project MOK)
│       ├── mmx64.efi          # MokManager for enrolling MOK keys (x86_64)
│       ├── mmaa64.efi         # MokManager for enrolling MOK keys (AArch64)
│       ├── bootstone.cfg     # (Optional) Persistent default ISO & timeout config
│       └── ENROLL_KEY.cer     # DER-encoded MOK public certificate
├── ENROLL_KEY.cer             # Root copy of MOK public key
└── startup.nsh                # Auto-execution script for UEFI interactive shells
```

### How the Boot Chain Works:
1. **Motherboard Firmware:** Verifies `BOOTX64.EFI` or `BOOTAA64.EFI` using the Microsoft 3rd Party UEFI CA embedded in hardware ROM.
2. **Microsoft Shim:** Validates `grubx64.efi` or `grubaa64.efi` against the project MOK key enrolled in the system's NVRAM MOK list (`MokList`).
3. **Bootstone:** Initializes text-mode graphical TUI, detects hardware Secure Boot state via UEFI global variable `SecureBoot`, scans Partition 2 (`BOOTSTONE`), and indexes all `.iso` files.
4. **User Selects ISO:** Bootstone parses El Torito catalog $\rightarrow$ installs Virtual Block I/O protocol $\rightarrow$ loads child EFI executable $\rightarrow$ patches `LoadedImageProtocol` DevicePath $\rightarrow$ calls `boot_services.start_image()`.

---

## 3. Requirements for a Custom ISO to Boot Under Bootstone

For Bootstone to successfully index, load, and chainload your custom ISO, the ISO must fulfill four core requirements:

### Requirement 1: ISO9660 & El Torito Bootable Specification
* The ISO must contain a valid **El Torito Boot Catalog**.
* The catalog must contain a **Section Header Entry with Platform ID `0xEF` (EFI)** pointing to an embedded FAT filesystem image (typically named `efiboot.img` or `efi.img`).
* Inside that embedded FAT image, the bootloader must reside at standard UEFI paths:
  * `\EFI\BOOT\BOOTX64.EFI` (for x86_64)
  * `\EFI\BOOT\BOOTAA64.EFI` (for AArch64)

### Requirement 2: Child Bootloader Device Path Compatibility
* Bootstone executes the child bootloader by allocating the PE image in UEFI `BootServicesCode` memory and calling `boot_services.load_image()`.
* **Important:** Bootstone synthesizes a `MEDIA_DEVICE_PATH / MEDIA_FILEPATH_DP` node (`\EFI\BOOT\BOOTAA64.EFI` or `\EFI\BOOT\BOOTX64.EFI`) into the child's `LoadedImageProtocol.file_path` alongside the virtual block device handle. Ensure your child bootloader (GRUB2, systemd-boot, or custom kernel EFI stub) reads its configuration relative to its loaded image root or by disk label.

### Requirement 3: Kernel Command Line Root Finding
When Linux boots from a chainloaded ISO, the Linux kernel needs to locate its squashfs/root filesystem. Common methods used by custom ISOs include:
* **By Filesystem Label:** `root=live:LABEL=<ISO_VOLUME_LABEL>` or `archisodevice=/dev/disk/by-label/<ISO_LABEL>` or `iso-scan/filename=/isos/<name>.iso`.
* **By In-Memory Virtual Drive:** Since Bootstone exposes the entire ISO via standard UEFI `BlockIoProtocol`, kernels that use UEFI block I/O before exiting Boot Services can read the partition directly.

### Requirement 4: Secure Boot Compatibility (If Secure Boot is Enabled)
If target machines have UEFI Secure Boot enabled, the child `.efi` binary inside your ISO must be verifiable:
* **Option A (Microsoft Signed):** If your ISO uses a standard upstream bootloader signed by Microsoft (e.g., standard Ubuntu/Fedora Shim), it boots immediately.
* **Option B (Bootstone MOK Signed):** If building a fully custom Linux kernel or bootloader, sign the `.efi` binary with the project's MOK key:
  * Private Key: `keys/bootstone_mok.key`
  * Public Certificate: `keys/bootstone_mok.crt`
  * DER Certificate: `keys/BOOTSTONE_MOK.cer`
  * Signing tool: `osslsigncode` or `sbsign`.

---

## 4. Step-by-Step: Incorporating Your Custom ISO

### Step 1: Build the Custom ISO
Here is a reference script using `xorriso` to construct a compliant hybrid ISO9660 + El Torito UEFI bootable ISO:

```bash
#!/usr/bin/env bash
set -euo pipefail

ISO_DIR="iso_root"
OUTPUT_ISO="isos/my-custom-os-x86_64.iso"
mkdir -p "$ISO_DIR/EFI/BOOT"
mkdir -p "isos"

# 1. Copy your custom kernel / bootloader
# (Example: Place your compiled EFI binary at standard path)
cp path/to/my_bootloader.efi "$ISO_DIR/EFI/BOOT/BOOTX64.EFI"

# 2. Create embedded FAT32/FAT16 EFI System Partition image (efiboot.img)
EFI_IMG="build/efiboot.img"
mkdir -p build
dd if=/dev/zero of="$EFI_IMG" bs=1M count=32 status=none
mkfs.vfat -F 32 -n "MY_EFI" "$EFI_IMG"
mmd -i "$EFI_IMG" ::EFI
mmd -i "$EFI_IMG" ::EFI/BOOT
mcopy -i "$EFI_IMG" "$ISO_DIR/EFI/BOOT/BOOTX64.EFI" ::EFI/BOOT/BOOTX64.EFI

# 3. Create ISO with El Torito EFI boot entry (Platform ID 0xEF)
xorriso -as mkisofs \
    -iso-level 3 \
    -full-iso9660-filenames \
    -volid "MY_CUSTOM_OS" \
    -eltorito-alt-boot \
    -e "EFI/BOOT/efiboot.img" \
    -no-emul-boot \
    -isohybrid-gpt-basdat \
    -output "$OUTPUT_ISO" \
    -graft-points \
        "/=$ISO_DIR" \
        "/EFI/BOOT/efiboot.img=$EFI_IMG"

echo "[SUCCESS] Generated Bootstone-compliant ISO: $OUTPUT_ISO"
```

### Step 2: (Optional) Sign the Child Bootloader with Project MOK
If you are deploying in a Secure Boot environment and your binary is not signed by Microsoft:

```bash
# Ensure you are inside the Nix development environment
nix develop --command bash -c "
    osslsigncode sign \
        -certs keys/bootstone_mok.crt \
        -key keys/bootstone_mok.key \
        -in '$ISO_DIR/EFI/BOOT/BOOTX64.EFI' \
        -out '$ISO_DIR/EFI/BOOT/BOOTX64.EFI.signed'
    mv '$ISO_DIR/EFI/BOOT/BOOTX64.EFI.signed' '$ISO_DIR/EFI/BOOT/BOOTX64.EFI'
"
```

### Step 3: Place the ISO in the Bootstone Storage Area
* **For Local Development & VM Testing:**
  Drop your `.iso` file into the repository's `./isos/` directory:
  ```bash
  cp my-custom-os.iso ./isos/
  ```
* **For a Live Provisioned USB Drive:**
  Mount the exFAT data volume (labeled `BOOTSTONE`) and copy the ISO into `/Volumes/BOOTSTONE/` or `/Volumes/BOOTSTONE/isos/`. Bootstone recursively scans all folders on Partition 2 for `.iso` and `.ISO` files.

---

## 5. Testing & Verification

### Running Local Emulation (QEMU)
Bootstone includes an automated QEMU test harness with bundled EDK II OVMF/AAVMF firmware.

To compile Bootstone, rebuild `build/esp.img` containing your new ISO, and launch QEMU:

```bash
# For Apple Silicon (AArch64 target with HVF acceleration):
./scripts/build.sh --arch=aarch64 --run

# For Intel/AMD (x86_64 target):
./scripts/build.sh --arch=x86_64 --run

# For testing direct boot without Shim (e.g. generic non-Secure Boot QEMU):
./scripts/build.sh --direct --run
```

### Verifying Inside the Bootstone TUI:
1. Bootstone will launch and display the header:
   ```text
   Bootstone Bare-Metal UEFI Multi-Bootloader v0.1.0
   Target Arch: aarch64 (or x86_64)   |   [SECURE BOOT: ACTIVE/DISABLED]
   ```
2. Your custom ISO will appear in the indexed list.
3. Use the arrow keys (`↑`/`↓` or `j`/`k`) to highlight your ISO and press `ENTER`.
4. Bootstone will log:
   * Virtual Block I/O protocol installation
   * El Torito boot entry extraction
   * Synthetic device path attachment
   * Hand-off to your child `.efi` executable

---

## 6. Provisioning to Physical USB Drives

To write Bootstone and your custom ISOs to a physical USB drive:

### Non-Destructive Update (Preserving Existing ISOs)
If the drive was already formatted by Bootstone:
```bash
./scripts/install_usb.sh --update-esp /dev/diskN
```
*(On Linux: `/dev/sdX`)*

### Full Drive Provisioning (Erases & Formats)
```bash
./scripts/install_usb.sh /dev/diskN
```
This automatically:
1. Prompts for target confirmation with safety checks preventing internal drive selection.
2. Formats Partition 1 (FAT32, 200 MiB) with Microsoft-signed Shim, MokManager, project MOK certificate, and signed Bootstone payloads.
3. Formats Partition 2 (exFAT, remaining space) labeled `BOOTSTONE`.
4. Mounts `/Volumes/BOOTSTONE` so you can drop your custom ISO directly onto the drive.

---

## 7. Key Source Files Reference

| File | Purpose |
| :--- | :--- |
| [src/main.rs](file:///Users/jchambers/src/bootstone/src/main.rs) | Entry point (`efi_main`), Secure Boot detection, ISO indexation, and main execution loop. |
| [src/chainload.rs](file:///Users/jchambers/src/bootstone/src/chainload.rs) | El Torito parsing, virtual Block I/O injection, `LoadedImageProtocol` device path patching, and `start_image()`. |
| [src/security.rs](file:///Users/jchambers/src/bootstone/src/security.rs) | Hardware Secure Boot status variable querying. |
| [src/tui.rs](file:///Users/jchambers/src/bootstone/src/tui.rs) | Text-mode graphical user interface, security violation modal, and error modal. |
| [scripts/build.sh](file:///Users/jchambers/src/bootstone/scripts/build.sh) | Automates compiling, Authenticode signing, GPT image assembly, and QEMU testing. |
| [scripts/install_usb.sh](file:///Users/jchambers/src/bootstone/scripts/install_usb.sh) | Safe USB drive installer and updater with `--update-esp` support. |
| [scripts/fetch_shim.sh](file:///Users/jchambers/src/bootstone/scripts/fetch_shim.sh) | Downloader for Debian official Microsoft-signed Shim and MokManager binaries. |
| [flake.nix](file:///Users/jchambers/src/bootstone/flake.nix) | Reproducible development shell containing Rust UEFI toolchains, `osslsigncode`, `xorriso`, `mtools`, `qemu`, and partitioning utilities. |
