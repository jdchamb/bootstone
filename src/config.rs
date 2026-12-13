//! # Bootstone Configuration Subsystem
//!
//! Handles persistent configuration stored on the EFI System Partition (Partition 1: FAT32).
//! Saved at `\EFI\BOOT\bootstone.cfg` so the configuration roams with the physical USB drive.

use alloc::string::{String, ToString};
use alloc::format;
use uefi::prelude::*;
use uefi::fs::{FileSystem, Path};
use uefi::table::boot::BootServices;

const CONFIG_PATH: &uefi::CStr16 = uefi::cstr16!(r"\EFI\BOOT\bootstone.cfg");
const DEFAULT_TIMEOUT_SECS: u32 = 5;

#[derive(Clone, Debug)]
pub struct BootstoneConfig {
    pub default_iso: Option<String>,
    pub timeout_seconds: u32,
}

impl Default for BootstoneConfig {
    fn default() -> Self {
        Self {
            default_iso: None,
            timeout_seconds: DEFAULT_TIMEOUT_SECS,
        }
    }
}

impl BootstoneConfig {
    /// Loads configuration from the EFI System Partition.
    pub fn load(bt: &BootServices, image_handle: Handle) -> Self {
        let mut config = Self::default();

        let sfs_proto = match bt.get_image_file_system(image_handle) {
            Ok(proto) => proto,
            Err(e) => {
                log::warn!("Could not get image filesystem to load config: {:?}", e);
                return config;
            }
        };

        let mut fs = FileSystem::new(sfs_proto);
        let path = Path::new(CONFIG_PATH);

        let content = match fs.read_to_string(path) {
            Ok(text) => text,
            Err(_) => {
                // Config file doesn't exist yet, return defaults
                return config;
            }
        };

        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            if let Some((key, val)) = line.split_once('=') {
                let key = key.trim();
                let val = val.trim();
                match key {
                    "default_iso" => {
                        if !val.is_empty() {
                            config.default_iso = Some(val.to_string());
                        } else {
                            config.default_iso = None;
                        }
                    }
                    "timeout" => {
                        if let Ok(t) = val.parse::<u32>() {
                            config.timeout_seconds = t;
                        }
                    }
                    _ => {}
                }
            }
        }

        log::info!("Loaded config: default_iso={:?}, timeout={}s", config.default_iso, config.timeout_seconds);
        config
    }

    /// Saves configuration to the EFI System Partition.
    pub fn save(&self, bt: &BootServices, image_handle: Handle) -> Result<(), Status> {
        let sfs_proto = bt.get_image_file_system(image_handle).map_err(|e| e.status())?;
        let mut fs = FileSystem::new(sfs_proto);
        let path = Path::new(CONFIG_PATH);

        let mut content = String::from("# Bootstone Bootloader Configuration\n");
        if let Some(ref iso) = self.default_iso {
            content.push_str(&format!("default_iso={}\n", iso));
        } else {
            content.push_str("default_iso=\n");
        }
        content.push_str(&format!("timeout={}\n", self.timeout_seconds));

        fs.write(path, content.as_bytes()).map_err(|e| {
            log::error!("Failed to write config file: {:?}", e);
            Status::DEVICE_ERROR
        })?;

        log::info!("Successfully saved configuration to {:?}", CONFIG_PATH);
        Ok(())
    }
}
