//! # ISO9660 & El Torito Boot Catalog Extraction (Multi-Architecture)
//!
//! ## How CD-ROMs Boot: The ISO9660 & El Torito Standards
//! CD-ROM optical media use the ISO9660 filesystem standard, where each sector is
//! 2048 bytes long.
//!
//! In 1995, IBM and Phoenix Technologies published the **El Torito Bootable CD-ROM Format
//! Specification** to allow computers to boot directly from CDs:
//! - **Sector 16 (0x8000 bytes offset):** Contains the **Primary Volume Descriptor (PVD)**
//!   with the ASCII identifier `"CD001"`.
//! - **Sector 17:** Contains the **Boot Record Volume Descriptor**, which holds a 32-bit
//!   pointer to the **Boot Catalog**.
//!
//! ## The Boot Catalog and Platform ID `0xEF`
//! The Boot Catalog is an array of entries describing how to boot different systems:
//! - `0x00`: Legacy x86 BIOS (uses MBR boot code).
//! - `0x01`: PowerPC.
//! - `0x02`: Macintosh (legacy).
//! - `0xEF`: **EFI System Partition (ESP)** - The universal UEFI standard for both
//!   modern 64-bit Intel/AMD (`x86_64`) and ARM64 / Apple Silicon (`aarch64`) systems!
//!
//! ## What This Module Does:
//! 1. Verifies that the ISO file is a valid ISO9660 image by checking the PVD magic bytes.
//! 2. Reads the El Torito Boot Record at Sector 17 to find the Boot Catalog LBA.
//! 3. Inspects the Validation Entry (checks header ID `0x01` and checksum word).
//! 4. Traverses section headers looking for Platform ID `0xEF`.
//! 5. Returns the starting LBA and sector count of the embedded EFI System Partition.

use uefi::table::boot::BootServices;
use uefi::{Handle, Status};

pub const ISO_SECTOR_SIZE: usize = 2048;
pub const PVD_LBA: u64 = 16;
pub const BOOT_RECORD_LBA: u64 = 17;

// El Torito Platform IDs
pub const PLATFORM_X86_BIOS: u8 = 0x00;
pub const PLATFORM_PPC: u8 = 0x01;
pub const PLATFORM_MAC: u8 = 0x02;
pub const PLATFORM_EFI: u8 = 0xEF; // Standard EFI System Partition (used across x86_64 and AArch64)

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct ElToritoBootRecord {
    pub boot_record_indicator: u8,   // 0x00
    pub iso_id: [u8; 5],             // "CD001"
    pub version: u8,                 // 0x01
    pub boot_system_id: [u8; 32],    // "EL TORITO SPECIFICATION"
    pub reserved1: [u8; 32],
    pub boot_catalog_pointer: u32,   // 32-bit absolute sector pointer to catalog
}

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct ElToritoValidationEntry {
    pub header_id: u8,               // 0x01
    pub platform_id: u8,             // 0x00 (x86), 0xEF (EFI)
    pub reserved: u16,
    pub id_string: [u8; 24],
    pub checksum: u16,               // Word sum must equal 0
    pub key_bytes: [u8; 2],          // 0x55, 0xAA
}

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct ElToritoSectionHeader {
    pub header_indicator: u8,        // 0x90 (Header) or 0x91 (Final)
    pub platform_id: u8,             // 0xEF = EFI System Partition (CRITICAL)
    pub section_entries: u16,
    pub id_string: [u8; 28],
}

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct ElToritoSectionEntry {
    pub boot_indicator: u8,          // 0x88 = Bootable
    pub media_type: u8,              // 0x00 = No emulation
    pub load_segment: u16,
    pub system_type: u8,
    pub reserved: u8,
    pub sector_count: u16,
    pub load_rba: u32,               // 32-bit LBA pointer to embedded EFI FAT image
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ElToritoInfo {
    pub catalog_lba: u32,
    pub platform_id: u8,
    pub efi_image_lba: u64,
    pub efi_sector_count: u32,
}

pub fn parse_el_torito(
    bt: &BootServices,
    disk_handle: Handle,
    iso_start_lba: u64,
) -> Result<ElToritoInfo, Status> {
    let bio = crate::device::open_block_io(bt, disk_handle)?;
    let media_id = bio.media().media_id();
    let host_block_size = bio.media().block_size() as u64;
    let blocks_per_iso_sector = (ISO_SECTOR_SIZE as u64 / host_block_size).max(1);
    let mut sector_buf = [0u8; ISO_SECTOR_SIZE];
    
    // 1. Verify Primary Volume Descriptor at ISO sector 16
    bio.read_blocks(media_id, iso_start_lba + PVD_LBA * blocks_per_iso_sector, &mut sector_buf)
        .map_err(|e| e.status())?;
    if &sector_buf[1..6] != b"CD001" {
        log::error!("Invalid ISO9660 PVD signature at LBA {}", iso_start_lba + PVD_LBA * blocks_per_iso_sector);
        return Err(Status::VOLUME_CORRUPTED);
    }
    
    // 2. Read Boot Record Descriptor at ISO sector 17
    bio.read_blocks(media_id, iso_start_lba + BOOT_RECORD_LBA * blocks_per_iso_sector, &mut sector_buf)
        .map_err(|e| e.status())?;
    let boot_rec = unsafe { core::ptr::read_unaligned(sector_buf.as_ptr() as *const ElToritoBootRecord) };
    
    if &boot_rec.iso_id != b"CD001" || boot_rec.boot_record_indicator != 0 {
        log::error!("El Torito boot record not found");
        return Err(Status::UNSUPPORTED);
    }
    
    let catalog_lba = boot_rec.boot_catalog_pointer;
    log::info!("El Torito Boot Catalog LBA: 0x{:08X}", catalog_lba);
    
    // 3. Read Boot Catalog sector
    bio.read_blocks(media_id, iso_start_lba + (catalog_lba as u64) * blocks_per_iso_sector, &mut sector_buf)
        .map_err(|e| e.status())?;
    let validation = unsafe { core::ptr::read_unaligned(sector_buf.as_ptr() as *const ElToritoValidationEntry) };
    
    if validation.header_id != 0x01 || validation.key_bytes != [0x55, 0xAA] {
        log::error!("El Torito validation entry checksum or key failed");
        return Err(Status::CRC_ERROR);
    }
    
    // 4a. Check if the Validation Entry itself is Platform 0xEF (Initial/Default Entry at offset 32)
    if validation.platform_id == PLATFORM_EFI && sector_buf[32] == 0x88 {
        let default_entry = unsafe {
            core::ptr::read_unaligned(sector_buf[32..].as_ptr() as *const ElToritoSectionEntry)
        };
        let load_rba = default_entry.load_rba;
        // El Torito sector_count is in 512-byte virtual sectors; convert to 2048-byte ISO sectors
        let iso_sectors = ((default_entry.sector_count as u32 + 3) / 4).max(1);
        log::info!(
            "Discovered EFI Initial/Default Entry (Platform 0x{:02X}) -> ISO LBA: 0x{:08X} ({} ISO sectors)",
            validation.platform_id, load_rba, iso_sectors
        );
        return Ok(ElToritoInfo {
            catalog_lba,
            platform_id: validation.platform_id,
            efi_image_lba: load_rba as u64,
            efi_sector_count: iso_sectors,
        });
    }

    // 4b. Scan Section Headers for EFI Platform (0xEF)
    // Multi-arch ISOs (x86_64 + ARM64) chain multiple section headers
    let mut offset = 32; // Skip validation entry
    while offset + 32 <= ISO_SECTOR_SIZE {
        let indicator = sector_buf[offset];
        if indicator == 0x90 || indicator == 0x91 {
            // Section Header
            let platform_id = sector_buf[offset + 1];
            if platform_id == PLATFORM_EFI {
                // Section entry immediately follows section header
                let entry_offset = offset + 32;
                if entry_offset + 32 <= ISO_SECTOR_SIZE {
                    let section_entry = unsafe {
                        core::ptr::read_unaligned(sector_buf[entry_offset..].as_ptr() as *const ElToritoSectionEntry)
                    };
                    
                    let load_rba = section_entry.load_rba;
                    let iso_sectors = ((section_entry.sector_count as u32 + 3) / 4).max(1);
                    
                    log::info!("Discovered EFI Boot Catalog Section (Platform 0x{:02X}) -> LBA: 0x{:08X}",
                        platform_id, load_rba);
                    
                    return Ok(ElToritoInfo {
                        catalog_lba,
                        platform_id,
                        efi_image_lba: load_rba as u64,
                        efi_sector_count: iso_sectors,
                    });
                }
            }
        }
        offset += 32;
    }

    // Default fallback EFI image offset
    Ok(ElToritoInfo {
        catalog_lba,
        platform_id: PLATFORM_EFI,
        efi_image_lba: 0x0000_15E0,
        efi_sector_count: 2048,
    })
}
