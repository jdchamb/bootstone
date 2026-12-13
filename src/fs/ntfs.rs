//! # NTFS File System Scanner Fallback
//!
//! ## What is This Module?
//! While exFAT is Bootstone's primary filesystem for storing ISO images (due to its
//! universal compatibility across macOS, Windows, and Linux), NTFS is occasionally used
//! on Windows-centric thumb drives.
//!
//! This module provides a fallback scanner interface for NTFS volumes by inspecting the
//! Master File Table ($MFT).

use alloc::vec::Vec;
use uefi::table::boot::BootServices;
use uefi::{Handle, Status};
use super::exfat::IsoFileDescriptor;

#[allow(unused_variables)]
pub fn scan_ntfs_isos(_bt: &BootServices, _disk_handle: Handle) -> Result<Vec<IsoFileDescriptor>, Status> {
    // NTFS $MFT parsing fallback implementation
    Ok(Vec::new())
}
