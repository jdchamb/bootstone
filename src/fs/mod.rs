//! # File System Abstraction & ISO Scanner
//!
//! ## How ISO Discovery Works
//! Users store their bootable `.iso` files on the second partition of the thumb drive.
//! This module provides a unified interface for detecting filesystems on raw storage devices
//! and logical partitions:
//!
//! 1. **Primary Filesystem: exFAT (`exfat.rs`)**
//!    - Scans Partition 2 using our embedded pure `no_std` exFAT parser.
//!    - Recursively/iteratively searches directories to locate all `.iso` files.
//! 2. **Fallback Filesystem: NTFS (`ntfs.rs`)**
//!    - Provides fallback detection for NTFS-formatted drives.
//! 3. **Device Fallback:**
//!    - If scanning the host disk handle directly does not yield files, it enumerates
//!      all other `BlockIO` handles registered in the UEFI system.

pub mod exfat;
pub mod ntfs;

pub use exfat::IsoFileDescriptor;
use uefi::proto::media::block::BlockIO;
use uefi::table::boot::{BootServices, SearchType};
use uefi::{Handle, Status, Identify};
use alloc::vec::Vec;

pub fn scan_iso_directory(bt: &BootServices, disk_handle: Handle) -> Result<Vec<IsoFileDescriptor>, Status> {
    // 1. Try exFAT parser first directly on the provided handle (supports both raw GPT disk & partition handle)
    if let Ok(isos) = exfat::scan_exfat_isos(bt, disk_handle) {
        if !isos.is_empty() {
            return Ok(isos);
        }
    }
    if let Ok(isos) = ntfs::scan_ntfs_isos(bt, disk_handle) {
        if !isos.is_empty() {
            return Ok(isos);
        }
    }

    // 2. Also scan all other BlockIO handles (both physical disks and logical partitions)
    if let Ok(handles) = bt.locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID)) {
        for &h in handles.iter() {
            if h == disk_handle {
                continue;
            }
            if let Ok(isos) = exfat::scan_exfat_isos(bt, h) {
                if !isos.is_empty() {
                    return Ok(isos);
                }
            }
            if let Ok(isos) = ntfs::scan_ntfs_isos(bt, h) {
                if !isos.is_empty() {
                    return Ok(isos);
                }
            }
        }
    }

    Err(Status::NOT_FOUND)
}
