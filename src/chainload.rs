//! # Child Image Chainloading & Protocol Patching (Multi-Architecture)
//!
//! ## What is Chainloading?
//! Chainloading is the technique where one bootloader hands off control to another
//! bootloader without rebooting the computer.
//!
//! ## How ISOs Boot Under UEFI
//! Unlike legacy BIOS ISOs (which booted via MBR code), UEFI-bootable ISOs store their
//! bootloader inside an embedded FAT filesystem image called an **EFI System Partition (ESP)**
//! described in the El Torito boot catalog.
//!
//! Inside this embedded filesystem, the firmware looks for standard architecture paths:
//! - **x86_64 PCs:** `\EFI\BOOT\BOOTX64.EFI`
//! - **AArch64 (ARM64) Macs & Servers:** `\EFI\BOOT\BOOTAA64.EFI`
//!
//! ## What This Module Does:
//! 1. Reads the embedded FAT ESP image from the ISO via our Virtual Block I/O layer.
//! 2. Parses the FAT12/FAT16/FAT32 directory tree to locate the `.EFI` executable.
//! 3. Verifies that the file starts with the standard Microsoft PE32+ header (`"MZ"`).
//! 4. Uses UEFI `BootServices.load_image()` to load the executable into memory.
//! 5. **Crucial Patch:** Injects our Virtual Block Device handle into the child's
//!    `LoadedImageProtocol.device_handle`. This convinces the child bootloader that it was
//!    physically booted from a CD-ROM drive containing the ISO.
//! 6. Calls `BootServices.start_image()` to transfer execution to the OS installer/live environment!

use crate::fs::IsoFileDescriptor;
use crate::iso::ElToritoInfo;
use uefi::proto::loaded_image::LoadedImage;
use uefi::table::boot::{BootServices, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams};
use uefi::{Handle, Status};

#[cfg(target_arch = "x86_64")]
pub const ARCH_BOOT_FILENAME: &str = "EFI/BOOT/BOOTX64.EFI";

#[cfg(target_arch = "x86_64")]
pub const ARCH_FAT_SHORT_NAME: &[u8; 11] = b"BOOTX64 EFI";

#[cfg(target_arch = "aarch64")]
pub const ARCH_BOOT_FILENAME: &str = "EFI/BOOT/BOOTAA64.EFI";

#[cfg(target_arch = "aarch64")]
pub const ARCH_FAT_SHORT_NAME: &[u8; 11] = b"BOOTAA64EFI";

#[repr(C)]
struct RawLoadedImageProtocol {
    pub revision: u32,
    pub parent_handle: Handle,
    pub system_table: *const core::ffi::c_void,
    pub device_handle: Handle,
    pub file_path: *const core::ffi::c_void,
}

fn build_file_path_device_path(path_utf16: &[u16]) -> alloc::vec::Vec<u8> {
    let path_bytes = path_utf16.len() * 2;
    let node_len = (4 + path_bytes) as u16;
    let mut buf = alloc::vec::Vec::with_capacity(node_len as usize + 4);
    
    // File Path Node: Type 0x04 (Media), SubType 0x04 (FilePath)
    buf.push(0x04);
    buf.push(0x04);
    buf.extend_from_slice(&node_len.to_le_bytes());
    
    // UTF-16 character codes
    for &ch in path_utf16 {
        buf.extend_from_slice(&ch.to_le_bytes());
    }
    
    // End of Entire Device Path Node: Type 0x7F, SubType 0xFF, Length 4
    buf.push(0x7F);
    buf.push(0xFF);
    buf.push(0x04);
    buf.push(0x00);
    
    buf
}

/// Extracts the PE32+ EFI executable (`\EFI\BOOT\BOOTAA64.EFI` or `BOOTX64.EFI`)
/// from an El Torito embedded FAT12/FAT16/FAT32 ESP image.
fn extract_pe_from_fat_esp(img: &[u8]) -> Option<&[u8]> {
    // If the image itself is already a raw PE32+ executable ("MZ")
    if img.len() >= 2 && &img[0..2] == b"MZ" {
        return Some(img);
    }
    if img.len() < 512 {
        return None;
    }

    let bps = u16::from_le_bytes([img[11], img[12]]) as usize;
    let spc = img[13] as usize;
    let res_sec = u16::from_le_bytes([img[14], img[15]]) as usize;
    let num_fats = img[16] as usize;
    let root_entries = u16::from_le_bytes([img[17], img[18]]) as usize;
    let spf = u16::from_le_bytes([img[22], img[23]]) as usize;

    if bps == 0 || spc == 0 {
        return None;
    }

    let root_dir_offset = (res_sec + num_fats * spf) * bps;
    let data_offset = root_dir_offset + (root_entries * 32);
    let cluster_size = spc * bps;

    let find_entry_in_dir = |dir_slice: &[u8], target_name: &[u8; 11]| -> Option<(usize, usize)> {
        for chunk in dir_slice.chunks_exact(32) {
            if chunk[0] == 0x00 {
                break;
            }
            if chunk[0] == 0xE5 || chunk[11] == 0x0F {
                continue;
            }
            // Case-insensitive 8.3 match
            let mut matched = true;
            for k in 0..11 {
                if chunk[k].to_ascii_uppercase() != target_name[k] {
                    matched = false;
                    break;
                }
            }
            if matched {
                let clus_lo = u16::from_le_bytes([chunk[26], chunk[27]]) as usize;
                let size = u32::from_le_bytes([chunk[28], chunk[29], chunk[30], chunk[31]]) as usize;
                return Some((clus_lo, size));
            }
        }
        None
    };

    let root_dir_end = data_offset.min(img.len());
    if root_dir_offset >= root_dir_end {
        return None;
    }

    // 1. Find "EFI" directory in root directory
    let (efi_cluster, _) = find_entry_in_dir(&img[root_dir_offset..root_dir_end], b"EFI        ")?;
    let efi_offset = data_offset + (efi_cluster.checked_sub(2)?) * cluster_size;
    let efi_end = (efi_offset + cluster_size * 4).min(img.len());

    // 2. Find "BOOT" directory in "EFI" directory
    let (boot_cluster, _) = find_entry_in_dir(&img[efi_offset..efi_end], b"BOOT       ")?;
    let boot_offset = data_offset + (boot_cluster.checked_sub(2)?) * cluster_size;
    let boot_end = (boot_offset + cluster_size * 4).min(img.len());

    // 3. Find BOOTAA64.EFI / BOOTX64.EFI in "BOOT" directory
    let (file_cluster, file_size) = find_entry_in_dir(&img[boot_offset..boot_end], ARCH_FAT_SHORT_NAME)?;
    let file_offset = data_offset + (file_cluster.checked_sub(2)?) * cluster_size;

    if file_offset + file_size <= img.len() && file_size >= 2 && &img[file_offset..file_offset + 2] == b"MZ" {
        return Some(&img[file_offset..file_offset + file_size]);
    }

    None
}

pub fn execute_child_image(
    bt: &BootServices,
    parent_image: Handle,
    vblk_handle: Handle,
    iso: &IsoFileDescriptor,
    el_torito: &ElToritoInfo,
) -> Result<(), Status> {
    log::info!("Chainloading: Reading embedded EFI System Partition (target: {})...", ARCH_BOOT_FILENAME);
    
    // Phase 7: Prepare Linux / OS handoff hook (CPIO overlay & cmdline)
    let handoff = crate::handoff::prepare_linux_handoff("quiet splash", &iso.name, "BOOTSTONE-STORAGE-4B89-E12F");
    log::info!("[Phase 7] Ready handoff for {}: {} (CPIO: {} bytes)",
        handoff.arch_name, handoff.patched_cmdline, handoff.cpio_archive.len());
    
    // 1. Read embedded child EFI System Partition image from virtual Block I/O into memory
    let vblk = crate::device::open_block_io(bt, vblk_handle)?;
    let buffer_size = (el_torito.efi_sector_count as usize) * 2048;
    
    // Allocate page-aligned buffer for El Torito ESP image (4KiB page size)
    let pages = (buffer_size + 4095) / 4096;
    let payload_ptr = bt
        .allocate_pages(
            uefi::table::boot::AllocateType::AnyPages,
            uefi::table::boot::MemoryType::LOADER_DATA,
            pages,
        )
        .map_err(|e| e.status())?;
    
    let slice = unsafe { core::slice::from_raw_parts_mut(payload_ptr as *mut u8, buffer_size) };
    vblk.read_blocks(vblk.media().media_id(), el_torito.efi_image_lba, slice)
        .map_err(|e| e.status())?;
    drop(vblk);
    
    // Connect UEFI partition & filesystem drivers to our virtual CD-ROM handle
    let _ = bt.connect_controller(vblk_handle, None, None, true);

    // Extract PE32+ executable from the El Torito FAT image
    let pe_slice = match extract_pe_from_fat_esp(slice) {
        Some(pe) => {
            log::info!("Extracted PE32+ binary {} ({} bytes) from El Torito FAT image.", ARCH_BOOT_FILENAME, pe.len());
            pe
        }
        None => {
            log::error!("Failed to locate valid PE32+ {} inside El Torito image!", ARCH_BOOT_FILENAME);
            return Err(Status::LOAD_ERROR);
        }
    };
    
    // 2. Load child image via BootServices
    let source = LoadImageSource::FromBuffer {
        buffer: pe_slice,
        file_path: None,
    };
    
    let child_handle = match bt.load_image(parent_image, source) {
        Ok(handle) => {
            log::info!("Child image loaded with Handle: {:?}", handle);
            handle
        }
        Err(e) if e.status() == Status::SECURITY_VIOLATION => {
            log::error!(
                "Secure Boot security policy rejected child image {} (EFI_SECURITY_VIOLATION)",
                ARCH_BOOT_FILENAME
            );
            return Err(Status::SECURITY_VIOLATION);
        }
        Err(e) => {
            log::error!("Failed to load child image via BootServices: {:?}", e);
            return Err(e.status());
        }
    };
    
    // 3. Patch LoadedImageProtocol on child handle
    // Tricking child OS bootloader into believing it was physically booted from our virtual CD-ROM
    {
        let mut loaded_image = unsafe {
            bt.open_protocol::<LoadedImage>(
                OpenProtocolParams {
                    handle: child_handle,
                    agent: bt.image_handle(),
                    controller: None,
                },
                OpenProtocolAttributes::GetProtocol,
            )
            .map_err(|e| e.status())?
        };
        log::info!("Original DeviceHandle: {:?} -> Patching to Virtual Block Handle: {:?}", 
            loaded_image.device(), vblk_handle);
        
        #[cfg(target_arch = "x86_64")]
        let dp_bytes = build_file_path_device_path(
            uefi::cstr16!("\\EFI\\BOOT\\BOOTX64.EFI").to_u16_slice_with_nul(),
        );
        #[cfg(target_arch = "aarch64")]
        let dp_bytes = build_file_path_device_path(
            uefi::cstr16!("\\EFI\\BOOT\\BOOTAA64.EFI").to_u16_slice_with_nul(),
        );

        let dp_box = dp_bytes.into_boxed_slice();
        let dp_ptr = alloc::boxed::Box::into_raw(dp_box) as *const core::ffi::c_void;

        unsafe {
            let raw = &mut *loaded_image as *mut LoadedImage as *mut RawLoadedImageProtocol;
            (*raw).device_handle = vblk_handle;
            (*raw).file_path = dp_ptr;
        }
    }
    
    // 4. Execution handoff
    log::info!("Transferring execution to child bootloader via start_image()...");
    if let Err(e) = bt.start_image(child_handle) {
        if e.status() == Status::SECURITY_VIOLATION {
            log::error!("Secure Boot violation occurred during start_image() execution!");
        } else {
            log::error!("Child bootloader start_image() failed: {:?}", e);
        }
        let _ = bt.unload_image(child_handle);
        return Err(e.status());
    }
    
    Ok(())
}
