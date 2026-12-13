//! # Hardware Device Discovery & Identification
//!
//! ## What is a UEFI Handle and Protocol?
//! In UEFI architecture, hardware devices (disks, partitions, video cards, keyboards)
//! are represented by opaque pointers called **Handles** (`Handle`).
//!
//! Capabilities attached to these handles are called **Protocols** (interfaces identified
//! by a 128-bit GUID). For example:
//! - `LoadedImage`: Contains metadata about a loaded executable (including which device loaded it).
//! - `BlockIO`: Provides low-level block-level read and write access to a drive or partition.
//!
//! ## Why `GetProtocol` Mode is Important
//! When opening a protocol via UEFI Boot Services, you can specify how to open it:
//! - `Exclusive`: Disconnects any active UEFI drivers currently using the device.
//! - `GetProtocol`: Non-exclusive shared mode.
//!
//! Bootstone strictly uses `GetProtocol`. If we used exclusive access, the motherboard's
//! built-in partition table drivers (`PartitionDxe`) and filesystem drivers (`FatDxe`)
//! would be detached from the disk, breaking subsequent operations.
//!
//! ## How Disk Discovery Works
//! 1. We inspect our own `LoadedImage` protocol to find our boot partition handle (the ESP).
//! 2. We query all block devices registered with UEFI (`locate_handle_buffer`).
//! 3. We find the parent physical disk containing that partition by checking that it is
//!    NOT a logical partition (`!is_logical_partition()`) and has a block count `>=` our ESP.

use uefi::prelude::*;
use uefi::proto::device_path::DevicePath;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::block::BlockIO;
use uefi::table::boot::{
    BootServices, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol, SearchType,
};
use uefi::Identify;

#[allow(dead_code)]
/// Holds discovered metadata about the physical host USB storage drive.
pub struct HostDiskInfo {
    /// UEFI Handle to the raw physical drive
    pub handle: Handle,
    /// Storage drive identifier
    pub uuid: &'static str,
    /// Sector size in bytes (typically 512 bytes on USB flash drives)
    pub block_size: u32,
    /// Total number of sectors on the drive
    pub total_blocks: u64,
}

/// Opens BlockIO in shared `GetProtocol` mode so UEFI partition/filesystem drivers
/// (`PartitionDxe`, `FatDxe`) are NOT disconnected from the disk or partition handles.
pub fn open_block_io<'a>(
    bt: &'a BootServices,
    handle: Handle,
) -> Result<ScopedProtocol<'a, BlockIO>, Status> {
    unsafe {
        bt.open_protocol::<BlockIO>(
            OpenProtocolParams {
                handle,
                agent: bt.image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
        .map_err(|e| e.status())
    }
}

/// Returns true if `disk` is the parent device of `partition`, i.e. the disk's device path
/// (minus its End node) is a byte-prefix of the partition's device path.
fn is_parent_disk(bt: &BootServices, disk: Handle, partition_path: &[u8]) -> bool {
    let dp = unsafe {
        bt.open_protocol::<DevicePath>(
            OpenProtocolParams {
                handle: disk,
                agent: bt.image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
    };
    match dp {
        Ok(dp) => {
            let bytes = dp.as_bytes();
            let n = bytes.len().saturating_sub(4);
            n > 0 && partition_path.len() >= n && partition_path[..n] == bytes[..n]
        }
        Err(_) => false,
    }
}

/// Locates the physical USB disk handle from which Bootstone was booted.
pub fn find_host_disk(bt: &BootServices, my_image: Handle) -> Result<HostDiskInfo, Status> {
    // 1. Inspect our own LoadedImage protocol to discover parent DeviceHandle
    let loaded_image = unsafe {
        bt.open_protocol::<LoadedImage>(
            OpenProtocolParams {
                handle: my_image,
                agent: bt.image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
        .map_err(|e| e.status())?
    };
    let esp_handle = loaded_image.device().ok_or(Status::UNSUPPORTED)?;
    
    // 2. Query BlockIO on the loaded partition
    let block_io = open_block_io(bt, esp_handle)?;
    let media = block_io.media();
    
    let block_size = media.block_size();
    let total_blocks = media.last_block() + 1;
    
    // Device path of our ESP, used to identify the physical disk that owns it
    // (so an internal NVMe drive is never mistaken for the USB stick).
    let esp_path: Option<alloc::vec::Vec<u8>> = unsafe {
        bt.open_protocol::<DevicePath>(
            OpenProtocolParams {
                handle: esp_handle,
                agent: bt.image_handle(),
                controller: None,
            },
            OpenProtocolAttributes::GetProtocol,
        )
    }
    .ok()
    .map(|dp| dp.as_bytes().to_vec());

    // 3. Enumerate all block devices to find the raw disk holding this partition
    let handles = bt
        .locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID))
        .map_err(|e| e.status())?;
    
    for &h in handles.iter() {
        if h == esp_handle {
            continue;
        }
        if let Ok(bio) = open_block_io(bt, h) {
            let m = bio.media();
            // Parent physical drive is not a partition and has removable media or larger size
            let owns_esp = match &esp_path {
                Some(path) => is_parent_disk(bt, h, path),
                None => m.last_block() >= total_blocks,
            };
            if !m.is_logical_partition() && owns_esp {
                return Ok(HostDiskInfo {
                    handle: h,
                    uuid: "BOOTSTONE-STORAGE-4B89-E12F",
                    block_size: m.block_size(),
                    total_blocks: m.last_block() + 1,
                });
            }
        }
    }

    // Fallback to partition handle if single-volume
    Ok(HostDiskInfo {
        handle: esp_handle,
        uuid: "BOOTSTONE-ESP-0001",
        block_size,
        total_blocks,
    })
}
