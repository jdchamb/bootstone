//! # UEFI Secure Boot & Integrity Management
//!
//! Provides hardware-level Secure Boot state inspection and MOK detection
//! according to UEFI 2.8+ specifications and the Shim protocol.

use uefi::prelude::*;
use uefi::proto::console::text::Color;
use uefi::table::runtime::VariableVendor;

/// Represents the active UEFI Secure Boot state of the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureBootState {
    /// Secure Boot is actively enforced by firmware.
    Active,
    /// Secure Boot is disabled in firmware setup.
    Disabled,
    /// Secure Boot status could not be queried (firmware variable not found).
    NotSupported,
}

impl SecureBootState {
    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        matches!(self, SecureBootState::Active)
    }

    pub fn display_label(&self) -> (&'static str, Color) {
        match self {
            SecureBootState::Active => ("[SECURE BOOT: ACTIVE]", Color::LightGreen),
            SecureBootState::Disabled => ("[SECURE BOOT: DISABLED]", Color::Yellow),
            SecureBootState::NotSupported => ("[SECURE BOOT: UNKNOWN]", Color::DarkGray),
        }
    }
}

/// Queries the standard UEFI variable `SecureBoot` (GUID `EFI_GLOBAL_VARIABLE`).
pub fn check_secure_boot_state(st: &SystemTable<Boot>) -> SecureBootState {
    let mut buf = [0u8; 1];
    match st.runtime_services().get_variable(
        uefi::cstr16!("SecureBoot"),
        &VariableVendor::GLOBAL_VARIABLE,
        &mut buf,
    ) {
        Ok((data, _)) if !data.is_empty() => {
            if data[0] == 1 {
                SecureBootState::Active
            } else {
                SecureBootState::Disabled
            }
        }
        _ => SecureBootState::NotSupported,
    }
}
