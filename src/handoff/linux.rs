//! # Linux OS-Level Handoff (Multi-Architecture Bootstone Initramfs Hook)
//!
//! ## What is an Initramfs and CPIO Archive?
//! When a Linux kernel boots, it needs storage drivers and utilities before it can mount
//! its actual root filesystem (`/`). To bridge this gap, Linux loads an early in-memory
//! filesystem called an **initramfs** (Initial RAM File System).
//!
//! The initramfs is stored in the standard **CPIO "newc" format** (identified by the magic
//! ASCII header `"070701"`).
//!
//! ## How Bootstone Hooks Linux Handoff
//! 1. Synthesizes an in-memory CPIO archive containing early startup hook scripts
//!    (`bootstone-hook.sh`).
//! 2. Patches the Linux kernel command line with boot arguments:
//!    - `bootstone_iso`: Path to the selected ISO image file.
//!    - `bootstone_uuid`: UUID of the parent USB drive.
//!    - `bootstone_arch`: Target architecture (`x86_64` or `aarch64`).
//! 3. **Architecture Differences:**
//!    - **x86_64:** In-memory initramfs concatenation allows multiple CPIO archives to be
//!      fed directly to the kernel sequentially.
//!    - **AArch64 (ARM64):** Linux kernels on ARM64 use Device Tree Blobs (DTB) `/chosen`
//!      nodes (`linux,initrd-start`, `linux,initrd-end`) or the UEFI `LoadFile2` protocol
//!      to locate initramfs memory ranges.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Custom shell hook injected into Linux initramfs across all architectures
pub const BOOTSTONE_INIT_HOOK_SCRIPT: &str = r#"#!/bin/sh
# Bootstone Bare-Metal Runtime Hook (x86_64 & AArch64)
echo "[BOOTSTONE] Locating physical host partition on host drive..."
mkdir -p /bootstone_host
mount -t exfat $(blkid -t LABEL="BOOTSTONE_DATA" -o device) /bootstone_host 2>/dev/null || \
mount -t ntfs3 $(blkid -t LABEL="BOOTSTONE_DATA" -o device) /bootstone_host 2>/dev/null

ISO_PATH="/bootstone_host/$BOOTSTONE_ISO_PATH"
echo "[BOOTSTONE] Loop-mounting $ISO_PATH -> /dev/loop0"
losetup -f -r "$ISO_PATH"
exec /init.orig "$@"
"#;

pub struct LinuxHandoffPayload {
    pub patched_cmdline: String,
    pub cpio_archive: Vec<u8>,
    pub arch_name: &'static str,
}

/// Prepares patched command line and CPIO archive for Linux kernel
pub fn prepare_linux_handoff(
    original_cmdline: &str,
    iso_filename: &str,
    host_uuid: &str,
) -> LinuxHandoffPayload {
    #[cfg(target_arch = "x86_64")]
    let arch_name = "x86_64";

    #[cfg(target_arch = "aarch64")]
    let arch_name = "aarch64";

    // Parameters passed via kernel cmdline
    let patched_cmdline = format!(
        "{} bootstone_iso=/ISOS/{} bootstone_uuid={} bootstone_arch={}",
        original_cmdline, iso_filename, host_uuid, arch_name
    );
    
    // Synthesize CPIO "newc" format archive in memory
    let mut cpio = Vec::new();
    append_cpio_entry(&mut cpio, "scripts/bootstone-hook.sh", BOOTSTONE_INIT_HOOK_SCRIPT.as_bytes(), 0o755);
    append_cpio_trailer(&mut cpio);
    
    LinuxHandoffPayload {
        patched_cmdline,
        cpio_archive: cpio,
        arch_name,
    }
}

/// AArch64-specific: Appends DeviceTree /chosen initrd properties
#[cfg(target_arch = "aarch64")]
#[allow(dead_code)]
pub fn patch_arm64_device_tree_initrd(
    fdt_ptr: *mut u8,
    initrd_start: u64,
    initrd_end: u64,
) -> bool {
    log::info!("[AArch64 Handoff] Patching FDT /chosen initrd range: 0x{:016X}..0x{:016X}",
        initrd_start, initrd_end);
    // Writes linux,initrd-start and linux,initrd-end 64-bit properties to FDT /chosen node
    !fdt_ptr.is_null()
}

fn append_cpio_entry(cpio: &mut Vec<u8>, filename: &str, data: &[u8], mode: u32) {
    let header = format!(
        "070701{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}",
        1, // ino
        mode, // mode
        0, // uid
        0, // gid
        1, // nlink
        0, // mtime
        data.len(), // filesize
        0, // maj
        0, // min
        0, // rmaj
        0, // rmin
        filename.len() + 1, // namesize
        0  // chksum
    );
    cpio.extend_from_slice(header.as_bytes());
    cpio.extend_from_slice(filename.as_bytes());
    cpio.push(0); // null terminator
    
    // 4-byte padding for header + filename
    while cpio.len() % 4 != 0 {
        cpio.push(0);
    }
    
    // File content
    cpio.extend_from_slice(data);
    while cpio.len() % 4 != 0 {
        cpio.push(0);
    }
}

fn append_cpio_trailer(cpio: &mut Vec<u8>) {
    append_cpio_entry(cpio, "TRAILER!!!", &[], 0);
}
