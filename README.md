# Bootstone: Bare-Metal UEFI Multi-Bootloader

A production-grade, memory-safe multi-architecture bootloader written in 100% pure Rust (`#![no_std]`, `#![no_main]`).

Bootstone lets you put multiple `.iso` files onto an exFAT drive, presents an interactive UEFI boot menu at startup, and directly chainloads any selected operating system without needing to reflash your thumb drive for each OS.

---

## Dual-Mode Secure Boot Architecture

Bootstone supports two boot execution models:

1. **Bare-Metal Pure Rust UEFI (`bootstone.efi`):**
   - 100% `#![no_std]` Rust UEFI binary running directly against motherboard firmware.
   - Ideal for systems where MOK enrollment is enabled, Apple Silicon (AArch64), or systems running open Secure Boot (`sbctl`/Lanzaboote).
2. **Out-of-the-Box Promptless Enterprise Mode (Path B):**
   - Designed specifically to defeat aggressive corporate NVRAM locks (such as **HP Sure Start**, Dell Secured-Core, Lenovo ThinkShield).
   - Boot chain: Microsoft-signed Shim (`BOOTX64.EFI`) $\rightarrow$ Debian-signed GRUB2 (`grubx64.efi`) $\rightarrow$ Debian-signed kernel (`vmlinuz`) $\rightarrow$ Bootstone in-memory engine (`initrd.img`).
   - Requires **0 BIOS prompts, 0 NVRAM writes, 0 MOK keys**.
   - Embeds complete modular USB 3.0/2.0 (`xhci-pci`, `usbcore`, `uas`), SCSI/disk (`sd_mod`), NVMe, and exFAT drivers with recursive nested ISO directory traversal.

---

## Target Architectures

- **AArch64 (ARM64 / Apple Silicon / Raspberry Pi / ARM servers):** `aarch64-unknown-uefi` (Payload: `EFI/BOOT/BOOTAA64.EFI`)
- **x86_64 (64-bit Intel / AMD PCs):** `x86_64-unknown-uefi` (Payload: `EFI/BOOT/BOOTX64.EFI`)
- **Firmware Interface:** UEFI 2.8+ via `uefi` crate (v0.31)

---

## Novice / Quick Start Guide

### Prerequisites

All build tools (Rust compiler, UEFI targets, QEMU emulator, EDK2 UEFI firmware, and disk tools) are fully automated and managed via **Nix Flakes**. You do not need to install `cargo`, `rustup`, or `qemu` globally.

Ensure [Nix](https://nixos.org/download/) is installed with Flakes enabled.

---

### Step 1: Enter the Development Shell

Open a terminal in the Bootstone directory and run:

```bash
nix develop
```

Nix will automatically configure the exact cross-compilers, UEFI libraries, and QEMU tools.

---

### Step 2: Add Your ISO Files

Create an `isos` directory (if it doesn't already exist) and place any bootable `.iso` files you want inside it:

```bash
mkdir -p isos
```

*Example: Download minimal Alpine Linux:*
```bash
# For Apple Silicon / ARM64:
curl -L -o isos/alpine-standard-3.20.3-aarch64.iso \
  https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/aarch64/alpine-standard-3.20.3-aarch64.iso

# For x86_64 PCs:
curl -L -o isos/alpine-standard-3.20.3-x86_64.iso \
  https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-standard-3.20.3-x86_64.iso
```

---

### Step 3: Build the Bootloader & Disk Image

Run the build script:

```bash
# Automatically detects your host architecture:
./scripts/build.sh

# Or explicitly choose your target architecture:
./scripts/build.sh --arch=aarch64
./scripts/build.sh --arch=x86_64
```

**What this does automatically:**
1. Compiles the bare-metal Rust code into `target/.../bootstone.efi`.
2. Packages the UEFI payload into `build/EFI/BOOT/BOOTAA64.EFI` (or `BOOTX64.EFI`).
3. Dynamically calculates the size needed for all ISOs in `isos/`.
4. Assembles a standard GPT disk image at `build/esp.img` containing:
   - **Partition 1 (ESP):** 64MB FAT32 partition holding the bootloader.
   - **Partition 2 (Data):** exFAT partition holding your ISO files and directory entries.

---

### Step 4: Test in QEMU Simulator

Before flashing a real drive, test your bootloader in the virtual machine:

```bash
# For AArch64 (ARM64):
./scripts/run_qemu.sh --arch=aarch64

# For x86_64:
./scripts/run_qemu.sh --arch=x86_64
```

A QEMU window will launch, boot the virtual EDK2 motherboard firmware, display the Bootstone TUI menu, and allow you to select and boot your ISO!

---

### Step 5: Installing to a Real External USB Drive

#### Recommended: Interactive Full-Capacity USB Installer

Use `./scripts/install_usb.sh` to automatically partition a physical USB drive with a 200MB FAT32 EFI System Partition (containing both `BOOTAA64.EFI` and `BOOTX64.EFI`) and format the entire remaining drive capacity as a clean **exFAT (`BOOTSTONE`)** volume ready for your `.iso` files:

> [!TIP]
> **Unlimited Directory Nesting:** Bootstone uses an iterative heap-queue scanner (`scan_dir_tree`) with cycle detection rather than call-stack recursion. You can drop `.iso` files directly into the root of `BOOTSTONE` or create any folder hierarchy you want (e.g., `linux/debian/testing/netinst.iso`)—Bootstone will automatically discover all of them!

```bash
# Preview detected external drives safely without making changes:
./scripts/install_usb.sh --dry-run

# Run interactive installer (prompts for drive selection and confirmation):
./scripts/install_usb.sh
```

> [!WARNING]
> Be extremely careful to select the correct external disk (e.g., `/dev/disk4` on macOS or `/dev/sdb` on Linux). The script blocks internal system drives automatically and requires typing `YES` to confirm.

#### Alternative: Raw Disk Image Flashing (`dd`)

If you prefer to flash the pre-built `build/esp.img` directly:

#### On macOS:

1. Insert your USB thumb drive.
2. Find its disk identifier:
   ```bash
   diskutil list
   ```
   *(Look for your external drive, e.g., `/dev/disk4`)*.
3. Unmount the drive:
   ```bash
   diskutil unmountDisk /dev/diskN   # Replace N with your disk number
   ```
4. Flash the image (using `rdiskN` for faster transfer):
   ```bash
   sudo dd if=build/esp.img of=/dev/rdiskN bs=4M status=progress conv=fsync
   ```
5. Eject the drive:
   ```bash
   diskutil eject /dev/diskN
   ```

#### On Linux / NixOS:

1. Insert your USB drive and find its device name:
   ```bash
   lsblk
   ```
   *(e.g., `/dev/sdb`)*.
2. Unmount any active partitions:
   ```bash
   sudo umount /dev/sdX* || true
   ```
3. Flash the image:
   ```bash
   sudo dd if=build/esp.img of=/dev/sdX bs=4M status=progress conv=fsync
   ```
4. Flush write caches:
   ```bash
   sudo sync
   ```

Plug the USB drive into your target machine, select it in the UEFI boot menu (F12, Esc, or Del on PCs; hold power button on Apple Silicon Macs), and enjoy bare-metal multi-booting!

---

## High-Level Architecture (The 7 Phases)

1. **Phase 1: Bare-Metal Core & Memory Foundation:** Initializes UEFI global memory pool, panic hooks, and device discovery using non-exclusive `OpenProtocol` calls to preserve existing firmware partition drivers.
2. **Phase 2: Dual-Partition Storage & exFAT Traversal:** Scans the GPT Partition Entry Array and parses standard Microsoft exFAT `0x85` (File), `0xC0` (Stream Extension), and `0xC1` (UTF-16LE File Name) directory entries to discover all `.iso` images and their starting cluster LBAs.
3. **Phase 3: Interactive Boot Selection TUI:** Flicker-free, keyboard-driven UI with arrow-key navigation, viewport scrolling, and UEFI Simple Text Output box-drawing glyphs.
4. **Phase 4: ISO9660 & El Torito Volume Parsing:** Validates ISO9660 Primary Volume Descriptors (PVD) at ISO sector 16 and resolves multi-architecture EFI System Partition boot catalogs (Platform ID `0xEF`).
5. **Phase 5: Virtual Block I/O Layer:** Instantiates an in-memory `EFI_BLOCK_IO_PROTOCOL` and `EFI_DEVICE_PATH_PROTOCOL` on a virtual handle, mathematically redirecting CD-ROM 2048-byte sector read requests to the physical host drive's 512-byte blocks.
6. **Phase 6: Child Image Chainloading:** Extracts the `MZ` PE32+ executable (`BOOTX64.EFI` / `BOOTAA64.EFI`) from the embedded El Torito ESP image, loads it via `BootServices.load_image`, patches its `LoadedImageProtocol.device_handle` to point to the Virtual Block I/O device, and transfers execution via `start_image`.
7. **Phase 7: OS-Level Handoff & Partition Mapping:** Dynamically writes a non-overlapping GPT Partition 3 spanning the selected ISO's contiguous LBA range with updated IEEE 802.3 CRC32 checksums, ensuring Linux and native OS kernel drivers (`/dev/vda3`, `/dev/sda3`, `blkid`) immediately mount the live ISO filesystem after UEFI ExitBootServices.

---

## Why Everything Is The Way It Is (Design Rationale)

For developers and curious novices wondering why Bootstone is architected the way it is:

### 1. Why 100% Pure Rust (`#![no_std]`, `#![no_main]`)?
Traditional bootloaders (like legacy GRUB, Syslinux, and Ventoy's original core) are written in C and assembly. However, bootloaders operate in a high-privilege environment (Ring 0 / physical firmware mode) where memory corruption has catastrophic consequences.
- **Eliminating Memory Safety Vulnerabilities:** Parsing untrusted disk structures (like corrupted GPT tables, malformed exFAT clusters, or manipulated ISO9660 descriptors) in C frequently leads to buffer overflows, integer wrap-arounds, and use-after-free bugs. Rust guarantees memory safety at compile time.
- **Zero Runtime Overhead:** By specifying `#![no_std]` and `#![no_main]`, Bootstone has no C standard library, no operating system runtime, and no garbage collector. The resulting compiled binary is a pure, self-contained PE32+ UEFI executable.

### 2. Why Direct UEFI Protocols Instead of an Intermediate OS Kernel?
Bootstone interfaces directly with the standard UEFI 2.8+ firmware specification.
- **Cross-Architecture Portability:** The UEFI standard provides identical table structures, memory services, and protocol interfaces across both 64-bit Intel/AMD (`x86_64`) and ARM64 / Apple Silicon (`aarch64`).
- **Instant Boot:** Because there is no Linux kernel or secondary OS to unpack, Bootstone boots in milliseconds directly from firmware.

### 3. Why exFAT for the Data Partition?
- **Breaking the 4 GiB Barrier:** Standard FAT32 partitions cannot store any file larger than 4 GiB (2^32 - 1 bytes). Modern installation ISOs (Ubuntu Desktop, Windows 11, Fedora Workstation) frequently range between 4.5 GiB and 8 GiB.
- **Cross-Platform Compatibility:** Unlike NTFS (which requires proprietary drivers or third-party tools to write on macOS) or ext4 (which cannot be read natively on Windows or macOS), exFAT is supported natively out-of-the-box by macOS, Linux, and Windows. Users can drag-and-drop ISOs on any desktop operating system without special tools.

### 4. Why Virtual Block I/O Protocol Redirection?
When booting an ISO, traditional tools often attempt to extract all files to a partition or allocate huge memory buffers in RAM.
- **Zero RAM Waste:** Bootstone does not unpack or load the multi-gigabyte ISO into memory. Instead, it creates an in-memory `EFI_BLOCK_IO_PROTOCOL` virtual device.
- **On-the-Fly Sector Math:** When a child bootloader requests sector `N` from our virtual CD device (2048-byte sectors), Bootstone mathematically maps the request directly to physical 512-byte sectors on the host USB drive:
  $$\text{Physical USB Sector} = \text{ISO Start LBA} + (N \times 4)$$
  Reads occur in real-time with zero memory overhead.

### 5. Why Dynamic GPT Partition 3 Mapping?
When the booted operating system kernel takes over the computer, it calls UEFI `ExitBootServices()`. At that moment, all UEFI in-memory protocols (including our virtual block device) are permanently erased from memory.
- If the operating system kernel's native disk drivers (`udev`, `blkid`, `dracut`) inspect the USB drive and only see Partition 1 (FAT32) and Partition 2 (exFAT), they will fail to find the ISO filesystem and abort with an emergency shell.
- By dynamically writing a temporary **Partition 3** into the GPT header spanning the active ISO's sector range, native OS kernel drivers discover `/dev/sdX3` as a physical ISO9660 volume and mount it effortlessly.

---

## How It Is Built (Under the Hood)

The entire build and packaging pipeline is designed to be fully reproducible, transparent, and auditable:

```mermaid
flowchart TD
    A["Rust Source Code (src/*.rs)"] -->|"cargo build --target {arch}-unknown-uefi"| B["bootstone.efi (PE32+ Binary)"]
    B -->|"scripts/build.sh"| C["EFI System Partition (FAT32, 64MB)"]
    D["User ISO Files (./isos/*.iso)"] -->|"scripts/build.sh"| E["Data Partition (exFAT)"]
    C & E -->|"GPT Table Assembly (sgdisk)"| F["build/esp.img (Dual-Partition Disk Image)"]
    F -->|"scripts/run_qemu.sh"| G["QEMU Virtual Machine Test"]
    F -->|"scripts/install_usb.sh"| H["Physical USB Thumb Drive"]
```

1. **Compilation:** Cargo cross-compiles the Rust code targeting `x86_64-unknown-uefi` or `aarch64-unknown-uefi` with size optimizations (`opt-level = "z"`), Link-Time Optimization (`lto = true`), and release overflow checks.
2. **ESP Layout:** The compiled binary is placed into standard UEFI paths:
   - `build/EFI/BOOT/BOOTX64.EFI` (for x86_64)
   - `build/EFI/BOOT/BOOTAA64.EFI` (for AArch64)
3. **Partition Image Assembly:** `scripts/build.sh` creates a 64MB FAT32 ESP volume containing the bootloader and startup scripts using `mtools` and `dosfstools`.
4. **Data Partition & Disk Generation:** The script dynamically measures all `.iso` files in `isos/`, formats an exFAT partition, and creates a dual-partition GPT disk image (`build/esp.img`) ready for simulation or physical flashing.

---

## Upstream Sources, Component Provenance & Dependencies

Bootstone is built entirely on open-source foundations. You can independently review, audit, and inspect the source code of every library, toolchain, and reference used by this project:

| Component | Description | Upstream Repository / Source Code | License |
| :--- | :--- | :--- | :--- |
| **uefi-rs** | Safe Rust abstractions for UEFI 2.8+ firmware protocols and tables | [github.com/rust-osdev/uefi-rs](https://github.com/rust-osdev/uefi-rs) | MPL-2.0 / MIT |
| **zerocopy** | Safe, zero-cost byte-level deserialization and structure casting | [github.com/google/zerocopy](https://github.com/google/zerocopy) | BSD-2-Clause / Apache-2.0 / MIT |
| **bitflags** | Type-safe bitmask and flag definitions | [github.com/bitflags/bitflags](https://github.com/bitflags/bitflags) | MIT / Apache-2.0 |
| **log** | Lightweight logging facade for no_std environments | [github.com/rust-lang/log](https://github.com/rust-lang/log) | MIT / Apache-2.0 |
| **EDK II / OVMF & AAVMF** | Reference UEFI firmware used for QEMU x86_64 and AArch64 testing | [github.com/tianocore/edk2](https://github.com/tianocore/edk2) | BSD-2-Clause-Patent |
| **Nixpkgs** | Reproducible package set and compiler toolchains | [github.com/NixOS/nixpkgs](https://github.com/NixOS/nixpkgs) | MIT |
| **Oxalica Rust Overlay** | Pure Nix expressions for official Rust target toolchains | [github.com/oxalica/rust-overlay](https://github.com/oxalica/rust-overlay) | MIT |
| **Ventoy (Reference)** | Conceptual architecture for multi-ISO chainloading (rewritten in pure Rust) | [github.com/ventoy/Ventoy](https://github.com/ventoy/Ventoy) | GPL-3.0-or-later |

---

## Integrity, Security & Independent Verification

You should never have to take any bootloader's security or integrity on faith. Bootstone provides concrete ways to verify and audit every layer:

### 1. Cryptographically Locked Dependencies
Every upstream dependency is cryptographically pinned with SHA256 hashes:
- Rust crates: Pinned in [Cargo.lock](Cargo.lock)
- System toolchains and compiler inputs: Pinned in [flake.lock](flake.lock)

### 2. Verifying Build Reproducibility
You can verify that building Bootstone produces a bit-for-bit verifiable binary:
```bash
# 1. Enter the hermetic Nix development environment
nix develop

# 2. Build the release binary
cargo build --target x86_64-unknown-uefi --release

# 3. Calculate the SHA256 checksum
sha256sum target/x86_64-unknown-uefi/release/bootstone.efi
```

### 3. Inspecting the UEFI Executable
You can confirm that the output binary is a valid, uncorrupted Microsoft PE32+ executable using standard inspection tools:
```bash
# Inspect file format
file target/x86_64-unknown-uefi/release/bootstone.efi
# Output: PE32+ executable (EFI application) x86-64, for MS Windows, 6 sections

# Verify the classic 'MZ' (0x4D 0x5A) PE magic header
head -c 2 target/x86_64-unknown-uefi/release/bootstone.efi | xxd -p
# Output: 4d5a
```

### 4. Security Boundaries & Guarantees
- **No Network Execution:** Bootstone contains no network stack, socket connections, or remote downloading capabilities. It runs strictly offline against local storage.
- **Read-Only Virtual Devices:** The Virtual Block I/O device sets `read_only = true` and `vblk_write_blocks` returns `Status::WRITE_PROTECTED`, preventing any running payload from corrupting the underlying ISO file.
- **Strict Bounds Checking:** All directory parsing, cluster traversal, and sector math use checked or saturating arithmetic to prevent integer overflow exploits.

### 5. UEFI Secure Boot & Windows Enterprise Compatibility
Bootstone integrates standard Microsoft-signed **Shim** and **MokManager** (`mmx64.efi` / `mmaa64.efi`) paired with Authenticode PE binary signing:
- **Motherboard BIOS Stays Untouched:** Secure Boot remains 100% active in firmware. No BIOS settings need to be toggled or disabled.
- **BitLocker Safe:** Bootstone preserves PCR 7 / PCR 11 integrity. Booting Microsoft-signed maintenance ISOs (WinPE, DaRT, Fedora, Ubuntu) will not trip Windows into BitLocker recovery mode.
- **One-Time MOK Enrollment (First Boot Only):**
  1. Boot Bootstone on the target PC with Secure Boot enabled.
  2. MokManager opens automatically: Select **"Enroll key from disk"** (or **"Enroll MOK"**).
  3. Browse to the EFI partition and select `ENROLL_KEY.cer`.
  4. Select **"Continue"** -> **"Yes"** to confirm, then reboot.
  5. The PC permanently remembers the key in NVRAM. All future boots launch directly with zero prompts!
- **Auto-Protection against Unsigned Payloads:** If an unsigned ISO is selected, Bootstone intercepts `EFI_SECURITY_VIOLATION`, displays a clear diagnostic alert in the TUI, and returns safely to the boot menu without halting the machine or compromising Windows integrity.

---

## Development & Provenance

This codebase was developed with the assistance of Google DeepMind AI Studio (Gemini models) for architectural scaffolding, pure no_std protocol bindings, and UEFI structural definitions. All code has been reviewed, adapted, and maintained by Joshua Daniel Chambers for execution on bare-metal x86_64 and AArch64 targets.

## License

Licensed under the GNU General Public License v3.0 (`GPL-3.0-only`). See [LICENSE](LICENSE) for details.
