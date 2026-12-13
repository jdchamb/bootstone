//! # Virtual Block I/O Protocol Implementation (The Core Bootstone Hook)
//!
//! ## What is This Module?
//! This is the central architectural breakthrough of Bootstone.
//!
//! When you boot an ISO image from a CD-ROM, the operating system's bootloader expects
//! to read sectors from an optical drive using 2048-byte sectors. But on a USB flash drive,
//! the physical hardware uses 512-byte sectors, and the ISO file is simply a contiguous
//! block of data inside an exFAT filesystem on Partition 2.
//!
//! ## How Virtual Block I/O Solves This
//! Instead of copying the ISO into RAM (which would waste gigabytes of memory and fail on
//! low-RAM machines), Bootstone creates a **Virtual CD-ROM Block Device** in UEFI memory:
//!
//! 1. We allocate an in-memory `VirtualBlockIoDevice` struct that implements the standard
//!    UEFI `EFI_BLOCK_IO_PROTOCOL` specification with 2048-byte sector size.
//! 2. When the child bootloader (e.g. GRUB, systemd-boot) requests sector `N` from this
//!    device, our `vblk_read_blocks` hook intercepts the call.
//! 3. It mathematically translates the request:
//!    `Physical USB Sector = ISO_Start_LBA + (N * 4)`
//!    and reads the data directly from the host USB drive.
//!
//! ## Why GPT Partition 3 Mapping is Necessary
//! When the child operating system finishes its early UEFI boot phase, it calls
//! `ExitBootServices()`. At that exact moment, UEFI firmware protocols (including our
//! virtual block device) are permanently destroyed and erased from memory!
//!
//! If the OS kernel's native storage drivers (Linux `udev`, `dracut`, `blkid`) examine
//! the USB drive and only see Partition 1 (FAT32) and Partition 2 (exFAT), they will fail
//! to find the ISO9660 volume and panic with a rootfs mount failure.
//!
//! To prevent this, Bootstone dynamically modifies the in-memory/on-disk GUID Partition
//! Table (GPT) to add **Partition 3** pointing directly to the contiguous sectors of the
//! active ISO file, recalculating standard IEEE 802.3 CRC32 checksums. When Linux boots,
//! its kernel immediately discovers `/dev/sdX3` (or `/dev/nvmeXn1p3`) as a valid ISO9660
//! partition and mounts it seamlessly!

use alloc::boxed::Box;
use core::ffi::c_void;
use uefi::table::boot::BootServices;
use uefi::{guid, Guid, Handle, Status};

pub const VIRTUAL_BLOCK_IO_GUID: Guid = guid!("964e5b21-6459-11d2-8e39-00a0c969723b");
pub const DEVICE_PATH_PROTOCOL_GUID: Guid = guid!("09576e91-6d3f-11d2-8e39-00a0c969723b");

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VirtualDevicePath {
    // Hardware Vendor Device Path Node (Type 0x01, SubType 0x04, Length 20)
    pub vendor_type: u8,
    pub vendor_subtype: u8,
    pub vendor_length: [u8; 2],
    pub vendor_guid: [u8; 16],
    // End of Hardware Device Path Node (Type 0x7F, SubType 0xFF, Length 4)
    pub end_type: u8,
    pub end_subtype: u8,
    pub end_length: [u8; 2],
}

#[repr(C, align(8))]
pub struct VirtualBlockIoDevice {
    pub protocol: RawBlockIoProtocol,
    pub media: BlockIoMediaDescriptor,
    pub device_path: VirtualDevicePath,
    pub host_disk_handle: Handle,
    pub iso_start_lba: u64,
    pub sector_count: u64,
    pub boot_services: *const BootServices,
}

#[repr(C)]
pub struct RawBlockIoProtocol {
    pub revision: u64,
    pub media: *const BlockIoMediaDescriptor,
    pub reset: extern "efiapi" fn(*mut RawBlockIoProtocol, bool) -> Status,
    pub read_blocks: extern "efiapi" fn(*mut RawBlockIoProtocol, u32, u64, usize, *mut c_void) -> Status,
    pub write_blocks: extern "efiapi" fn(*mut RawBlockIoProtocol, u32, u64, usize, *const c_void) -> Status,
    pub flush_blocks: extern "efiapi" fn(*mut RawBlockIoProtocol) -> Status,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BlockIoMediaDescriptor {
    pub media_id: u32,
    pub removable_media: bool,
    pub media_present: bool,
    pub logical_partition: bool,
    pub read_only: bool,
    pub write_caching: bool,
    pub block_size: u32,
    pub io_align: u32,
    pub last_block: u64,
}

/// Standard IEEE 802.3 CRC32 calculation for GPT Header & Partition Array verification
fn calc_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Dynamically maps the selected ISO's contiguous LBA range into GPT Partition 3
/// on the host disk so that once Linux/OS kernels exit UEFI Boot Services, native
/// OS block drivers (`/dev/vda3`, `/dev/sda3`) and `blkid` immediately see the ISO9660 volume.
fn map_iso_gpt_partition(
    bt: &BootServices,
    host_disk: Handle,
    iso_start_lba: u64,
    iso_sector_count: u64,
) {
    let mut bio = match crate::device::open_block_io(bt, host_disk) {
        Ok(b) => b,
        Err(_) => return,
    };
    let media_id = bio.media().media_id();
    let host_block_size = bio.media().block_size() as u64;
    if host_block_size != 512 {
        return;
    }

    let mut pri_hdr = [0u8; 512];
    if bio.read_blocks(media_id, 1, &mut pri_hdr).is_err() || &pri_hdr[0..8] != b"EFI PART" {
        return;
    }

    let mut entries = alloc::vec![0u8; 16384];
    if bio.read_blocks(media_id, 2, &mut entries).is_err() {
        return;
    }

    let iso_512_sectors = iso_sector_count * 4;
    let iso_end_lba = iso_start_lba + iso_512_sectors - 1;

    // 1. Adjust Partition 2 ending_lba to iso_start_lba - 1 so GPT partitions never overlap
    let part2_end = iso_start_lba.saturating_sub(1);
    entries[168..176].copy_from_slice(&part2_end.to_le_bytes());

    // 2. Populate Partition 3 (offset 256..384) pointing directly to the contiguous ISO9660 image
    let p3 = &mut entries[256..384];
    p3.fill(0);
    // Microsoft Basic Data GUID: EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
    p3[0..16].copy_from_slice(&[
        0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44,
        0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
    ]);
    p3[16..32].copy_from_slice(b"BOOTSTONE_ISO_03");
    p3[32..40].copy_from_slice(&iso_start_lba.to_le_bytes());
    p3[40..48].copy_from_slice(&iso_end_lba.to_le_bytes());

    let entries_crc = calc_crc32(&entries);

    // 3. Update Primary GPT Header & Partition Array
    pri_hdr[88..92].copy_from_slice(&entries_crc.to_le_bytes());
    pri_hdr[16..20].copy_from_slice(&0u32.to_le_bytes());
    let pri_crc = calc_crc32(&pri_hdr[0..92]);
    pri_hdr[16..20].copy_from_slice(&pri_crc.to_le_bytes());

    let _ = bio.write_blocks(media_id, 2, &entries);
    let _ = bio.write_blocks(media_id, 1, &pri_hdr);

    // 4. Update Backup GPT Header & Partition Array at end of disk
    let backup_lba = u64::from_le_bytes([
        pri_hdr[32], pri_hdr[33], pri_hdr[34], pri_hdr[35],
        pri_hdr[36], pri_hdr[37], pri_hdr[38], pri_hdr[39],
    ]);
    if backup_lba > 34 {
        let mut bak_hdr = [0u8; 512];
        if bio.read_blocks(media_id, backup_lba, &mut bak_hdr).is_ok() && &bak_hdr[0..8] == b"EFI PART" {
            let bak_entries_lba = backup_lba - 32;
            bak_hdr[88..92].copy_from_slice(&entries_crc.to_le_bytes());
            bak_hdr[16..20].copy_from_slice(&0u32.to_le_bytes());
            let bak_crc = calc_crc32(&bak_hdr[0..92]);
            bak_hdr[16..20].copy_from_slice(&bak_crc.to_le_bytes());
            let _ = bio.write_blocks(media_id, bak_entries_lba, &entries);
            let _ = bio.write_blocks(media_id, backup_lba, &bak_hdr);
        }
    }
    let _ = bio.flush_blocks();
    log::info!(
        "Mapped active ISO into GPT Partition 3 (LBA 0x{:08X}..0x{:08X}) for OS handoff",
        iso_start_lba,
        iso_end_lba
    );
}

/// Creates and installs a virtual block device handle representing the selected ISO
pub fn create_virtual_block_device(
    bt: &BootServices,
    host_disk: Handle,
    iso_start_lba: u64,
    sector_count: u64,
) -> Result<Handle, Status> {
    // Map the selected ISO into GPT Partition 3 so the booted OS kernel finds the ISO media natively
    map_iso_gpt_partition(bt, host_disk, iso_start_lba, sector_count);

    let mut dev = Box::new(VirtualBlockIoDevice {
        protocol: RawBlockIoProtocol {
            revision: 0x0001_0000,
            media: core::ptr::null(), // Assigned below
            reset: vblk_reset,
            read_blocks: vblk_read_blocks,
            write_blocks: vblk_write_blocks,
            flush_blocks: vblk_flush_blocks,
        },
        media: BlockIoMediaDescriptor {
            media_id: 0x534E_4453, // 'SNDS'
            removable_media: true,
            media_present: true,
            logical_partition: false,
            read_only: true,
            write_caching: false,
            block_size: 2048,      // Standard CD-ROM sector size
            io_align: 4,           // 4-byte / page aligned
            last_block: sector_count.saturating_sub(1),
        },
        device_path: VirtualDevicePath {
            vendor_type: 0x01,     // HARDWARE_DEVICE_PATH
            vendor_subtype: 0x04,  // HW_VENDOR_DP
            vendor_length: [20, 0],
            vendor_guid: *b"BOOTSTONE_VBLK!!",
            end_type: 0x7F,        // END_DEVICE_PATH_TYPE
            end_subtype: 0xFF,     // END_ENTIRE_DEVICE_PATH_SUBTYPE
            end_length: [4, 0],
        },
        host_disk_handle: host_disk,
        iso_start_lba,
        sector_count,
        boot_services: bt as *const BootServices,
    });

    dev.protocol.media = &dev.media;
    let dev_ptr = Box::into_raw(dev);
    let dp_ptr = unsafe { &(*dev_ptr).device_path as *const VirtualDevicePath as *const c_void };
    
    // Install the Virtual Block I/O protocol interface onto a new handle
    let virtual_handle = unsafe {
        bt.install_protocol_interface(
            None,
            &VIRTUAL_BLOCK_IO_GUID,
            dev_ptr as *const c_void,
        )
        .map_err(|e| e.status())?
    };

    // Install EFI_DEVICE_PATH_PROTOCOL onto the same handle so UEFI & GRUB efidisk recognize it
    unsafe {
        bt.install_protocol_interface(
            Some(virtual_handle),
            &DEVICE_PATH_PROTOCOL_GUID,
            dp_ptr,
        )
        .map_err(|e| e.status())?;
    }

    log::info!("Registered Virtual CD-ROM Block I/O on Handle: {:?}", virtual_handle);
    Ok(virtual_handle)
}

extern "efiapi" fn vblk_reset(_this: *mut RawBlockIoProtocol, _extended: bool) -> Status {
    Status::SUCCESS
}

/// ReadBlocks Redirection: The Heart of Bootstone!
/// Maps virtual ISO LBA (2048-byte sectors) to physical host USB sectors (512-byte blocks).
extern "efiapi" fn vblk_read_blocks(
    this: *mut RawBlockIoProtocol,
    _media_id: u32,
    virtual_lba: u64,
    buffer_size: usize,
    buffer: *mut c_void,
) -> Status {
    let dev = unsafe { &*(this as *const VirtualBlockIoDevice) };
    
    // Sector boundary validation
    let sectors_to_read = buffer_size as u64 / dev.media.block_size as u64;
    if virtual_lba + sectors_to_read > dev.sector_count {
        return Status::INVALID_PARAMETER;
    }
    
    let bt = unsafe { &*dev.boot_services };
    let host_bio = match crate::device::open_block_io(bt, dev.host_disk_handle) {
        Ok(bio) => bio,
        Err(s) => return s,
    };
    
    let host_block_size = host_bio.media().block_size() as u64;
    let blocks_per_iso_sector = (dev.media.block_size as u64 / host_block_size).max(1);

    // Mathematical redirection:
    // Physical_LBA = Host_Iso_Start_LBA + (Virtual_LBA * Blocks_Per_ISO_Sector)
    let physical_lba = dev.iso_start_lba + (virtual_lba * blocks_per_iso_sector);
    
    let target_slice = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, buffer_size) };
    host_bio
        .read_blocks(host_bio.media().media_id(), physical_lba, target_slice)
        .map_err(|e| e.status())
        .map(|_| Status::SUCCESS)
        .unwrap_or_else(|s| s)
}

extern "efiapi" fn vblk_write_blocks(
    _this: *mut RawBlockIoProtocol,
    _media_id: u32,
    _lba: u64,
    _buffer_size: usize,
    _buffer: *const c_void,
) -> Status {
    Status::WRITE_PROTECTED
}

extern "efiapi" fn vblk_flush_blocks(_this: *mut RawBlockIoProtocol) -> Status {
    Status::SUCCESS
}
