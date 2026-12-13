//! Bare-Metal Multi-Architecture Multi-Bootloader (Bootstone)
//! Targets: x86_64-unknown-uefi & aarch64-unknown-uefi
//!
//! # Architecture & Execution Pipeline Overview
//!
//! When a computer powers on, the UEFI motherboard firmware discovers Bootstone on the
//! EFI System Partition (ESP) and calls `efi_main`. Bootstone executes a strict 7-phase
//! pipeline designed to be completely memory-safe, crash-resilient, and hardware-agnostic:
//!
//! 1. **Phase 1: Core Foundation & Memory Allocation (`allocator.rs` & `uefi::helpers`)**
//!    - Initializes the UEFI global allocator and serial/console logger.
//!    - Enables Rust dynamic memory (`Vec`, `String`, `Box`) without an operating system.
//!
//! 2. **Phase 2: Storage Discovery & File System Traversal (`device.rs`, `fs/mod.rs`, `fs/exfat.rs`)**
//!    - Identifies which physical USB storage drive Bootstone was loaded from.
//!    - Traverses the exFAT data partition where user `.iso` files are stored.
//!    - Extracts starting sector LBAs (Logical Block Addresses) and file sizes.
//!
//! 3. **Phase 3: Interactive Boot Selection TUI (`tui.rs`)**
//!    - Clears the UEFI display and renders a flicker-free boot menu using text box glyphs.
//!    - Listens for arrow keys and Enter via UEFI `SimpleTextInputProtocol`.
//!
//! 4. **Phase 4: ISO9660 & El Torito Volume Parsing (`iso/eltorito.rs`)**
//!    - Reads the selected ISO's Primary Volume Descriptor and El Torito boot catalog.
//!    - Locates the architecture-specific EFI System Partition (ESP) image (Platform ID `0xEF`).
//!
//! 5. **Phase 5: Virtual Block I/O Layer (`vblk.rs`)**
//!    - Creates an in-memory virtual CD-ROM device implementing UEFI `BlockIO`.
//!    - Mathematically redirects 2048-byte CD sector reads to physical 512-byte USB LBAs.
//!    - Maps the selected ISO into GPT Partition 3 for native OS kernel drivers.
//!
//! 6. **Phase 6: Child Image Chainloading (`chainload.rs`)**
//!    - Extracts `BOOTX64.EFI` or `BOOTAA64.EFI` from the ISO's embedded ESP.
//!    - Loads it via UEFI `BootServices.load_image()`.
//!    - Patches `LoadedImageProtocol.device_handle` to point to our virtual CD-ROM device.
//!
//! 7. **Phase 7: OS-Level Handoff (`handoff/linux.rs` & `handoff/winpe.rs`)**
//!    - Prepares initramfs overlay hooks and transfers execution via `start_image()`.


#![no_std]
#![no_main]

extern crate alloc;

use uefi::prelude::*;

mod allocator;
mod device;
mod fs;
mod tui;
mod iso;
mod vblk;
mod chainload;
mod handoff;
mod security;
mod config;

#[cfg(target_arch = "x86_64")]
pub const CURRENT_ARCH: &str = "x86_64";

#[cfg(target_arch = "aarch64")]
pub const CURRENT_ARCH: &str = "aarch64";

/// Primary UEFI Application Entry Point
#[entry]
fn efi_main(image_handle: Handle, mut system_table: SystemTable<Boot>) -> Status {
    // Phase 1: Initialize global logger, panic hook, and boot services heap allocator
    if let Err(e) = uefi::helpers::init() {
        return e.status();
    }
    
    // Inspect platform Secure Boot status
    let secure_boot_state = security::check_secure_boot_state(&system_table);
    let (sb_label, _) = secure_boot_state.display_label();

    log::info!("========================================================");
    log::info!(" Bootstone: Bare-Metal UEFI Bootloader [{}]", CURRENT_ARCH);
    log::info!(" Target ABI: {}-unknown-uefi", CURRENT_ARCH);
    log::info!(" Security State: {}", sb_label);
    log::info!("========================================================");
    
    // Step 1: Discover host storage device and identify exFAT Data Partition
    log::info!("[Phase 1 & 2] Scanning storage devices for ISO partition...");
    let host_disk = match device::find_host_disk(system_table.boot_services(), image_handle) {
        Ok(disk) => disk,
        Err(e) => {
            log::error!("Failed to locate host USB disk: {:?}", e);
            return Status::NOT_FOUND;
        }
    };
    log::info!("Host Disk UUID: {}", host_disk.uuid);
    
    // Step 2: Traverse exFAT partition to discover ISOs
    log::info!("[Phase 2] Traversing exFAT directory tree for .iso images...");
    let iso_list = match fs::scan_iso_directory(system_table.boot_services(), host_disk.handle) {
        Ok(list) if !list.is_empty() => list,
        Ok(_) => {
            log::warn!("No ISO files found in /ISOS/ directory on exFAT partition!");
            return Status::NOT_FOUND;
        }
        Err(e) => {
            log::error!("exFAT directory traversal failed: {:?}", e);
            return Status::DEVICE_ERROR;
        }
    };
    
    log::info!("Discovered {} ISO file(s). Launching TUI...", iso_list.len());
    
    // Step 3-7: Interactive Boot Loop (allows user to select another ISO if child boot fails)
    let mut config = config::BootstoneConfig::load(system_table.boot_services(), image_handle);
    let mut autoboot_active = true;

    loop {
        let selected_iso = match tui::run_boot_menu(
            &mut system_table,
            image_handle,
            &iso_list,
            secure_boot_state,
            &mut config,
            autoboot_active,
        ) {
            Ok(iso) => iso,
            Err(Status::ABORTED) => {
                log::info!("User canceled boot menu. Returning to UEFI firmware.");
                return Status::SUCCESS;
            }
            Err(e) => {
                log::error!("TUI runtime error: {:?}", e);
                return e;
            }
        };

        // Disable autoboot for subsequent iterations so a failed boot does not loop
        autoboot_active = false;
        
        log::info!("Selected ISO: {} (LBA: 0x{:08X})", selected_iso.name, selected_iso.start_lba);
        
        // Step 4: ISO9660 & El Torito Parsing with Architecture Resolution
        log::info!("[Phase 4] Parsing ISO9660 Volume Descriptor & El Torito Catalog for {}...", CURRENT_ARCH);
        let el_torito = match iso::parse_el_torito(system_table.boot_services(), host_disk.handle, selected_iso.start_lba) {
            Ok(info) => info,
            Err(e) => {
                log::error!("Failed to parse El Torito catalog: {:?}", e);
                tui::show_error_modal(
                    &mut system_table,
                    &selected_iso.name,
                    "Failed to parse El Torito boot catalog. ISO may not be UEFI bootable.",
                );
                continue;
            }
        };
        log::info!("Found EFI Boot Image at LBA offset +0x{:08X} ({} sectors)", 
            el_torito.efi_image_lba, el_torito.efi_sector_count);
        
        // Step 5: Instantiate and Register Virtual Block I/O Layer
        log::info!("[Phase 5] Instantiating Virtual Block I/O Protocol...");
        let vblk_handle = match vblk::create_virtual_block_device(
            system_table.boot_services(), 
            host_disk.handle, 
            selected_iso.start_lba, 
            selected_iso.sector_count
        ) {
            Ok(h) => h,
            Err(e) => {
                log::error!("Virtual Block I/O registration failed: {:?}", e);
                tui::show_error_modal(
                    &mut system_table,
                    &selected_iso.name,
                    "Failed to instantiate Virtual Block I/O protocol.",
                );
                continue;
            }
        };
        log::info!("Virtual Block I/O attached to EFI Handle: {:?}", vblk_handle);
        
        // Step 6 & 7: Chainload child image with multi-architecture handoff hooks
        log::info!("[Phase 6 & 7] Chainloading {} payload & injecting handoff hooks...", CURRENT_ARCH);
        match chainload::execute_child_image(
            system_table.boot_services(),
            image_handle,
            vblk_handle,
            &selected_iso,
            &el_torito
        ) {
            Ok(_) => {
                log::info!("Child execution returned successfully.");
                return Status::SUCCESS;
            }
            Err(Status::SECURITY_VIOLATION) => {
                log::error!("Chainloading halted by UEFI Secure Boot violation");
                tui::show_security_violation_modal(&mut system_table, &selected_iso.name);
                continue;
            }
            Err(e) => {
                log::error!("Chainload failure: {:?}", e);
                tui::show_error_modal(
                    &mut system_table,
                    &selected_iso.name,
                    "Child EFI bootloader failed to execute.",
                );
                continue;
            }
        }
    }
}
