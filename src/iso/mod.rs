//! # ISO9660 & El Torito Volume Parsing
//!
//! Submodules for validating CD-ROM optical image structures and extracting embedded
//! EFI System Partition (ESP) boot catalogs.

pub mod eltorito;
#[allow(unused_imports)]
pub use eltorito::{parse_el_torito, ElToritoInfo, PLATFORM_EFI};
