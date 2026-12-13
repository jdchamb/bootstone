//! # Embedded Pure no_std exFAT File System Parser
//!
//! ## Why exFAT?
//! Traditional bootable thumb drives use FAT32 for their file systems. However, FAT32 has
//! a catastrophic limitation: it cannot store any file larger than 4 GiB (2^32 - 1 bytes).
//! Most modern Linux distributions (such as Ubuntu, Fedora, Debian) and Windows installation
//! ISOs range between 4.5 GiB and 8 GiB.
//!
//! exFAT (Extended File Allocation Table) solves this:
//! - File size limit is 16 Exabytes (essentially unlimited).
//! - Supported natively out-of-the-box on macOS, Linux (kernel 5.7+), and Windows.
//! - Users can plug their Bootstone USB drive into any computer and simply drag-and-drop
//!   ISOs without formatting or special software.
//!
//! ## How exFAT Directory Entries Work:
//! Unlike FAT32, exFAT groups metadata into continuous **Entry Sets**:
//! - `0x85` (File Directory Entry): The primary entry indicating a file exists, its attributes,
//!   and how many secondary entries follow it.
//! - `0xC0` (Stream Extension Entry): Contains the file's starting cluster index and its
//!   exact 64-bit size in bytes (`ValidDataLength`).
//! - `0xC1` (File Name Entry): Stores up to 15 UTF-16LE characters of the filename. Multiple
//!   name entries can be chained for long filenames.
//!
//! ## Safe Directory Traversal:
//! Bootstone scans the directory tree using an **iterative queue with cycle detection**
//! rather than recursive function calls. On bare-metal firmware, execution stacks are often
//! small (as small as 128 KiB); iterative traversal prevents stack overflow crashes.

use alloc::string::String;
use alloc::vec::Vec;
use uefi::table::boot::BootServices;
use uefi::Status;

pub const EXFAT_ENTRY_EOD: u8 = 0x00;
pub const EXFAT_ENTRY_FILE: u8 = 0x85;
pub const EXFAT_ENTRY_STREAM: u8 = 0xC0;
pub const EXFAT_ENTRY_FILENAME: u8 = 0xC1;

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct ExfatBootSector {
    pub jmp_boot: [u8; 3],
    pub fs_name: [u8; 8],        // "EXFAT   "
    pub must_be_zero: [u8; 53],
    pub partition_offset: u64,
    pub volume_length: u64,
    pub fat_offset: u32,
    pub fat_length: u32,
    pub cluster_heap_offset: u32,
    pub cluster_count: u32,
    pub root_dir_cluster: u32,
    pub volume_serial_number: u32,
    pub fs_revision: u16,
    pub volume_flags: u16,
    pub bytes_per_sector_shift: u8,
    pub sectors_per_cluster_shift: u8,
    pub number_of_fats: u8,
    pub drive_select: u8,
    pub percent_in_use: u8,
}

#[derive(Debug, Clone)]
pub struct IsoFileDescriptor {
    pub name: String,
    pub size_bytes: u64,
    pub start_lba: u64,
    pub sector_count: u64,
}

/// Scans the exFAT root directory for `.iso` image files using real exFAT directory entry sets.
pub fn scan_exfat_isos(bt: &BootServices, disk_handle: uefi::Handle) -> Result<Vec<IsoFileDescriptor>, Status> {
    let block_io = crate::device::open_block_io(bt, disk_handle)?;
    let media_id = block_io.media().media_id();
    
    // 1. Read Boot Sector at LBA 0 (if handle is a partition)
    let mut boot_buf = [0u8; 512];
    block_io
        .read_blocks(media_id, 0, &mut boot_buf)
        .map_err(|e| e.status())?;
    
    let mut boot_sector = unsafe { core::ptr::read_unaligned(boot_buf.as_ptr() as *const ExfatBootSector) };
    // If LBA 0 of this handle is already an exFAT boot sector, the handle IS the partition,
    // so all offsets are relative to LBA 0 (the on-disk `partition_offset` field is advisory
    // and is often zero or the absolute disk offset, which would double-count here).
    let mut part_base_lba: u64 = 0;
    
    // 2. If LBA 0 is not exFAT, check if this is a GPT disk and inspect Partition 2
    if &boot_sector.fs_name != b"EXFAT   " {
        let mut gpt_hdr = [0u8; 512];
        if block_io.read_blocks(media_id, 1, &mut gpt_hdr).is_ok() && &gpt_hdr[0..8] == b"EFI PART" {
            let mut gpt_entries = [0u8; 512];
            if block_io.read_blocks(media_id, 2, &mut gpt_entries).is_ok() {
                // GPT Partition Entry 2 starts at byte 128; starting_lba is at offset 128 + 32 = 160
                let part2_start_lba = u64::from_le_bytes([
                    gpt_entries[160], gpt_entries[161], gpt_entries[162], gpt_entries[163],
                    gpt_entries[164], gpt_entries[165], gpt_entries[166], gpt_entries[167],
                ]);
                if part2_start_lba > 0 && block_io.read_blocks(media_id, part2_start_lba, &mut boot_buf).is_ok() {
                    boot_sector = unsafe { core::ptr::read_unaligned(boot_buf.as_ptr() as *const ExfatBootSector) };
                    part_base_lba = part2_start_lba;
                }
            }
        }
    }

    if &boot_sector.fs_name != b"EXFAT   " {
        return Err(Status::UNSUPPORTED);
    }
    
    let sectors_per_cluster = 1u64 << boot_sector.sectors_per_cluster_shift;
    let bytes_per_sector = 1usize << boot_sector.bytes_per_sector_shift;
    let fat_lba = part_base_lba + (boot_sector.fat_offset as u64);
    let cluster_heap_lba = part_base_lba + (boot_sector.cluster_heap_offset as u64);
    let root_cluster = boot_sector.root_dir_cluster.max(2);

    let mut isos = Vec::new();

    // Iteratively traverse the entire directory tree (unlimited depth, zero stack recursion)
    scan_dir_tree(
        &block_io,
        media_id,
        fat_lba,
        cluster_heap_lba,
        sectors_per_cluster,
        bytes_per_sector,
        root_cluster,
        &mut isos,
    )?;

    Ok(isos)
}

fn is_ignored_entry(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('.')
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || name.eq_ignore_ascii_case("FOUND.000")
}

/// Upper bound on a single directory's size (guards against corrupt FAT chains).
const MAX_DIR_BYTES: usize = 4 * 1024 * 1024;

/// Reads an entire exFAT directory (following the FAT cluster chain, or contiguous
/// clusters when `NoFatChain` is set) into `buf`.
fn read_directory(
    block_io: &uefi::proto::media::block::BlockIO,
    media_id: u32,
    fat_lba: u64,
    cluster_heap_lba: u64,
    sectors_per_cluster: u64,
    bytes_per_sector: usize,
    first_cluster: u32,
    contiguous: bool,
    data_len: u64,
    buf: &mut Vec<u8>,
) -> bool {
    buf.clear();
    let cluster_bytes = (sectors_per_cluster as usize) * bytes_per_sector;
    let mut cluster_buf = alloc::vec![0u8; cluster_bytes];
    let mut fat_buf = alloc::vec![0u8; bytes_per_sector];
    let mut cluster = first_cluster;

    while cluster >= 2 && buf.len() < MAX_DIR_BYTES {
        let lba = cluster_heap_lba + ((cluster - 2) as u64) * sectors_per_cluster;
        if block_io.read_blocks(media_id, lba, &mut cluster_buf).is_err() {
            break;
        }
        buf.extend_from_slice(&cluster_buf);

        if contiguous {
            if (buf.len() as u64) >= data_len {
                break;
            }
            cluster += 1;
        } else {
            let off = (cluster as usize) * 4;
            let sector = fat_lba + (off / bytes_per_sector) as u64;
            if block_io.read_blocks(media_id, sector, &mut fat_buf).is_err() {
                break;
            }
            let o = off % bytes_per_sector;
            let next = u32::from_le_bytes([fat_buf[o], fat_buf[o + 1], fat_buf[o + 2], fat_buf[o + 3]]);
            if next < 2 || next >= 0xFFFF_FFF7 {
                break;
            }
            cluster = next;
        }
    }
    !buf.is_empty()
}

/// Iteratively traverses all directories on the exFAT volume using a heap work-queue
/// and a single reusable buffer so arbitrarily deep folder hierarchies never risk
/// overflowing the fixed UEFI firmware stack.
fn scan_dir_tree(
    block_io: &uefi::proto::media::block::BlockIO,
    media_id: u32,
    fat_lba: u64,
    cluster_heap_lba: u64,
    sectors_per_cluster: u64,
    bytes_per_sector: usize,
    root_cluster: u32,
    isos: &mut Vec<IsoFileDescriptor>,
) -> Result<(), Status> {
    // (cluster, path prefix, NoFatChain, data length)
    let mut queue: Vec<(u32, String, bool, u64)> = Vec::new();
    let mut visited_clusters: Vec<u32> = Vec::new();
    let mut dir_buf: Vec<u8> = Vec::new();

    queue.push((root_cluster, String::new(), false, 0));

    while !queue.is_empty() {
        let (dir_cluster, prefix, dir_contig, dir_len) = queue.remove(0);
        if dir_cluster < 2 || visited_clusters.contains(&dir_cluster) {
            continue;
        }
        visited_clusters.push(dir_cluster);

        if !read_directory(
            block_io,
            media_id,
            fat_lba,
            cluster_heap_lba,
            sectors_per_cluster,
            bytes_per_sector,
            dir_cluster,
            dir_contig,
            dir_len,
            &mut dir_buf,
        ) {
            continue;
        }

        let total_entries = dir_buf.len() / 32;
        let mut idx = 0;

        while idx < total_entries {
            let entry = &dir_buf[idx * 32..(idx + 1) * 32];
            let entry_type = entry[0];

            if entry_type == EXFAT_ENTRY_EOD {
                break;
            }

            if entry_type == EXFAT_ENTRY_FILE && idx + 2 < total_entries {
                let secondary_count = entry[1] as usize;
                let file_attr = u16::from_le_bytes([entry[4], entry[5]]);
                let is_dir = (file_attr & 0x0010) != 0;
                let stream_entry = &dir_buf[(idx + 1) * 32..(idx + 2) * 32];

                if stream_entry[0] == EXFAT_ENTRY_STREAM {
                    let name_len = stream_entry[3] as usize;
                    let no_fat_chain = (stream_entry[1] & 0x02) != 0;
                    let first_cluster = u32::from_le_bytes([
                        stream_entry[20],
                        stream_entry[21],
                        stream_entry[22],
                        stream_entry[23],
                    ]);
                    let data_length = u64::from_le_bytes([
                        stream_entry[24],
                        stream_entry[25],
                        stream_entry[26],
                        stream_entry[27],
                        stream_entry[28],
                        stream_entry[29],
                        stream_entry[30],
                        stream_entry[31],
                    ]);

                    let mut name = String::new();
                    let mut chars_remaining = name_len;
                    let mut sub_idx = idx + 2;

                    while chars_remaining > 0 && sub_idx <= idx + secondary_count && sub_idx < total_entries {
                        let name_entry = &dir_buf[sub_idx * 32..(sub_idx + 1) * 32];
                        if name_entry[0] != EXFAT_ENTRY_FILENAME {
                            break;
                        }
                        for c_idx in 0..15 {
                            if chars_remaining == 0 {
                                break;
                            }
                            let offset = 2 + c_idx * 2;
                            let code_unit = u16::from_le_bytes([name_entry[offset], name_entry[offset + 1]]);
                            if code_unit == 0 {
                                chars_remaining = 0;
                                break;
                            }
                            if let Some(ch) = char::from_u32(code_unit as u32) {
                                name.push(ch);
                            }
                            chars_remaining -= 1;
                        }
                        sub_idx += 1;
                    }

                    if !is_ignored_entry(&name) && first_cluster >= 2 {
                        let rel_path = if prefix.is_empty() {
                            name.clone()
                        } else {
                            alloc::format!("{}/{}", prefix, name)
                        };

                        if is_dir {
                            queue.push((first_cluster, rel_path, no_fat_chain, data_length));
                        } else {
                            let is_iso = name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".iso");
                            if is_iso && data_length > 0 {
                                let file_start_lba =
                                    cluster_heap_lba + ((first_cluster - 2) as u64) * sectors_per_cluster;
                                let iso_sector_count = (data_length + 2047) / 2048;

                                log::info!(
                                    "exFAT: Found ISO '{}' ({} bytes, LBA 0x{:08X})",
                                    rel_path,
                                    data_length,
                                    file_start_lba
                                );

                                isos.push(IsoFileDescriptor {
                                    name: rel_path,
                                    size_bytes: data_length,
                                    start_lba: file_start_lba,
                                    sector_count: iso_sector_count,
                                });
                            }
                        }
                    }

                    idx += 1 + secondary_count;
                    continue;
                }
            }

            idx += 1;
        }
    }

    Ok(())
}
