//! # Operating System Runtime Handoff
//!
//! Submodules providing runtime hooks and boot parameter injection for Linux and
//! Windows PE payloads to ensure root filesystem discovery after UEFI ExitBootServices.

pub mod linux;
pub mod winpe;

#[allow(unused_imports)]
pub use linux::{prepare_linux_handoff, LinuxHandoffPayload};
#[allow(unused_imports)]
pub use winpe::install_winpe_runtime_driver;
