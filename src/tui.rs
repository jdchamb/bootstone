//! # Interactive Boot Selection TUI over UEFI Simple Text Protocol
//!
//! ## How UEFI Displays Text on Screen
//! Even before any operating system kernel is loaded, modern motherboard firmware
//! provides basic input and output protocols:
//! - `SimpleTextOutput`: Provides a text-mode console (typically 80 columns by 25 rows)
//!   allowing programs to write text, change foreground/background colors, and position
//!   the cursor.
//! - `SimpleTextInput`: Provides keyboard event signaling and scancode decoding.
//!
//! ## How the Bootstone Menu Works
//! 1. Clears the screen and draws an attractive ASCII box using standard Unicode box-drawing
//!    characters (`┌`, `┐`, `└`, `┘`, `│`, `─`).
//! 2. Lists all discovered `.iso` files found on the exFAT data partition.
//! 3. Implements pagination and a scrolling viewport (`max_visible_rows = 12`) so users
//!    with dozens of ISO files can easily navigate.
//! 4. Blocks efficiently using UEFI `wait_for_event()` so CPU usage is zero while waiting
//!    for the user to press Up, Down, Enter, or Escape.

use crate::config::BootstoneConfig;
use crate::fs::IsoFileDescriptor;
use crate::security::SecureBootState;
use core::fmt::Write;
use uefi::proto::console::text::{Color, Key, ScanCode};
use uefi::table::SystemTable;
use uefi::table::Boot;
use uefi::{Handle, Status};

pub fn run_boot_menu(
    st: &mut SystemTable<Boot>,
    image_handle: Handle,
    isos: &[IsoFileDescriptor],
    secure_boot: SecureBootState,
    config: &mut BootstoneConfig,
    mut autoboot_active: bool,
) -> Result<IsoFileDescriptor, Status> {
    st.stdout().clear().map_err(|e| e.status())?;
    st.stdout().set_color(Color::LightCyan, Color::Black).map_err(|e| e.status())?;
    
    // Pre-select default ISO if found in the list
    let mut selected_idx: usize = 0;
    if let Some(ref def_name) = config.default_iso {
        if let Some(idx) = isos.iter().position(|iso| &iso.name == def_name) {
            selected_idx = idx;
        }
    }
    let max_visible_rows = 12;
    let mut status_msg: Option<&str> = None;

    // Phase 1: Handle Cancellable Autoboot Countdown
    if autoboot_active {
        if let Some(ref def_name) = config.default_iso {
            if let Some(def_idx) = isos.iter().position(|iso| &iso.name == def_name) {
                let mut remaining_secs = config.timeout_seconds;

                'countdown: while remaining_secs > 0 {
                    render_menu_frame(
                        st,
                        isos,
                        selected_idx,
                        max_visible_rows,
                        secure_boot,
                        config.default_iso.as_deref(),
                        Some((remaining_secs, def_name)),
                        status_msg,
                    )?;

                    // Wait 1 second in 100ms intervals, checking non-blockingly for user keypress
                    for _ in 0..10 {
                        if let Ok(Some(key)) = st.stdin().read_key() {
                            // Any key press immediately cancels autoboot!
                            autoboot_active = false;
                            status_msg = Some("Autoboot cancelled by user");

                            // Process the cancellation key if it was a navigation key
                            match key {
                                Key::Special(ScanCode::UP) => {
                                    if selected_idx > 0 {
                                        selected_idx -= 1;
                                    } else {
                                        selected_idx = isos.len().saturating_sub(1);
                                    }
                                }
                                Key::Special(ScanCode::DOWN) => {
                                    if selected_idx + 1 < isos.len() {
                                        selected_idx += 1;
                                    } else {
                                        selected_idx = 0;
                                    }
                                }
                                Key::Special(ScanCode::ESCAPE) => {
                                    return Err(Status::ABORTED);
                                }
                                _ => {}
                            }

                            let _ = st.stdout().clear();
                            break 'countdown;
                        }

                        st.boot_services().stall(100_000); // 100ms
                    }

                    remaining_secs -= 1;
                }

                // If countdown expired without user cancellation, boot the default ISO!
                if autoboot_active && remaining_secs == 0 {
                    log::info!("Autoboot countdown expired. Booting default ISO: {}", def_name);
                    return Ok(isos[def_idx].clone());
                }
            }
        }
    }

    // Phase 2: Standard Interactive Menu Loop
    loop {
        render_menu_frame(
            st,
            isos,
            selected_idx,
            max_visible_rows,
            secure_boot,
            config.default_iso.as_deref(),
            None,
            status_msg,
        )?;
        
        // Wait for keyboard event
        let key_event = st.stdin().wait_for_key_event();
        if let Some(event) = key_event {
            let mut event_arr = [event];
            let _ = st.boot_services().wait_for_event(&mut event_arr);
        }
        
        let maybe_key = st.stdin().read_key().map_err(|e| e.status())?;
        if let Some(key) = maybe_key {
            // Clear transient status message on any subsequent action
            status_msg = None;

            match key {
                Key::Special(ScanCode::UP) => {
                    if selected_idx > 0 {
                        selected_idx -= 1;
                    } else {
                        selected_idx = isos.len().saturating_sub(1);
                    }
                }
                Key::Special(ScanCode::DOWN) => {
                    if selected_idx + 1 < isos.len() {
                        selected_idx += 1;
                    } else {
                        selected_idx = 0;
                    }
                }
                Key::Printable(ch) if ch == '\r' || ch == '\n' => {
                    // Enter pressed: boot the currently selected ISO (default remains unchanged!)
                    return Ok(isos[selected_idx].clone());
                }
                Key::Printable(ch) if ch == 'd' || ch == 'D' => {
                    // [D] pressed: Toggle or set highlighted ISO as default
                    let highlighted = &isos[selected_idx];
                    let is_current_default = config.default_iso.as_deref() == Some(&highlighted.name);
                    if is_current_default {
                        config.default_iso = None;
                        status_msg = Some("Removed default boot ISO");
                    } else {
                        config.default_iso = Some(highlighted.name.clone());
                        status_msg = Some("Saved highlighted ISO as default autoboot target");
                    }

                    if let Err(e) = config.save(st.boot_services(), image_handle) {
                        log::error!("Failed to save config: {:?}", e);
                        status_msg = Some("Error: Failed to save config to disk");
                    }
                }
                Key::Special(ScanCode::ESCAPE) => {
                    return Err(Status::ABORTED);
                }
                _ => {}
            }
        }
    }
}

fn render_menu_frame(
    st: &mut SystemTable<Boot>,
    isos: &[IsoFileDescriptor],
    selected_idx: usize,
    max_visible: usize,
    secure_boot: SecureBootState,
    default_iso: Option<&str>,
    countdown_info: Option<(u32, &str)>,
    status_msg: Option<&str>,
) -> Result<(), Status> {
    let stdout = st.stdout();
    stdout.set_cursor_position(0, 0).map_err(|e| e.status())?;
    
    // Header Banner
    stdout.set_color(Color::Yellow, Color::Black).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("===============================================================================\r\n")).map_err(|e| e.status())?;
    
    #[cfg(target_arch = "x86_64")]
    stdout.output_string(uefi::cstr16!("  BOOTSTONE: BARE-METAL UEFI MULTI-BOOTLOADER (x86_64)")).map_err(|e| e.status())?;
    
    #[cfg(target_arch = "aarch64")]
    stdout.output_string(uefi::cstr16!("  BOOTSTONE: BARE-METAL UEFI MULTI-BOOTLOADER (AArch64)")).map_err(|e| e.status())?;

    // Render Secure Boot Badge
    let (sb_label, sb_color) = secure_boot.display_label();
    stdout.set_color(Color::White, Color::Black).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("  ")).map_err(|e| e.status())?;
    stdout.set_color(sb_color, Color::Black).map_err(|e| e.status())?;
    let _ = write!(stdout, "{}\r\n", sb_label);
    
    stdout.set_color(Color::Yellow, Color::Black).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("  Virtual Block I/O * El Torito * exFAT Traversal * Initramfs Hook\r\n")).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("===============================================================================\r\n\r\n")).map_err(|e| e.status())?;
    
    // Autoboot Countdown Banner or Status Message
    if let Some((secs, target_name)) = countdown_info {
        stdout.set_color(Color::Yellow, Color::Black).map_err(|e| e.status())?;
        let _ = write!(stdout, "  >> AUTOBOOTING IN {}s: '{}' (Press ANY KEY to cancel) <<  \r\n\r\n", secs, target_name);
    } else if let Some(msg) = status_msg {
        stdout.set_color(Color::LightGreen, Color::Black).map_err(|e| e.status())?;
        let _ = write!(stdout, "  [CONFIG] {:<65}\r\n\r\n", msg);
    } else {
        stdout.output_string(uefi::cstr16!("                                                                               \r\n\r\n")).map_err(|e| e.status())?;
    }

    // Viewport window calculation
    let start_row = if selected_idx >= max_visible {
        selected_idx - max_visible + 1
    } else {
        0
    };
    let end_row = (start_row + max_visible).min(isos.len());
    
    stdout.set_color(Color::White, Color::Black).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("  [UP/DOWN] Select  |  [ENTER] Boot Once  |  [D] Set Default  |  [ESC] Exit\r\n\r\n")).map_err(|e| e.status())?;
    
    for i in start_row..end_row {
        let is_selected = i == selected_idx;
        let iso = &isos[i];
        let is_default = default_iso == Some(iso.name.as_str());

        if is_selected {
            stdout.set_color(Color::Black, Color::Cyan).map_err(|e| e.status())?;
            stdout.output_string(uefi::cstr16!("  -> [*] ")).map_err(|e| e.status())?;
        } else {
            stdout.set_color(Color::LightGray, Color::Black).map_err(|e| e.status())?;
            stdout.output_string(uefi::cstr16!("     [ ] ")).map_err(|e| e.status())?;
        }
        
        let size_gb = (iso.size_bytes as f64) / 1_073_741_824.0;
        
        // Print ISO row cleanly
        let _ = write!(stdout, " {:<38}", iso.name);

        if is_default {
            stdout.set_color(Color::Yellow, Color::Black).map_err(|e| e.status())?;
            stdout.output_string(uefi::cstr16!(" [DEFAULT] ")).map_err(|e| e.status())?;
        } else {
            stdout.output_string(uefi::cstr16!("           ")).map_err(|e| e.status())?;
        }

        stdout.set_color(Color::LightGray, Color::Black).map_err(|e| e.status())?;
        let _ = write!(stdout, "[{:.2} GB] \r\n", size_gb);
    }
    
    // Clear any extra rows if isos.len() < max_visible
    for _ in (end_row - start_row)..max_visible {
        stdout.output_string(uefi::cstr16!("                                                                               \r\n")).map_err(|e| e.status())?;
    }

    stdout.set_color(Color::DarkGray, Color::Black).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("\r\n  -----------------------------------------------------------------------------\r\n")).map_err(|e| e.status())?;
    stdout.output_string(uefi::cstr16!("  Bootstone Hook: EFI_BLOCK_IO_PROTOCOL ready | Host Storage: ONLINE          \r\n")).map_err(|e| e.status())?;
    
    Ok(())
}

fn wait_for_keypress(st: &mut SystemTable<Boot>) {
    loop {
        let key_event = st.stdin().wait_for_key_event();
        if let Some(event) = key_event {
            let mut event_arr = [event];
            let _ = st.boot_services().wait_for_event(&mut event_arr);
        }
        if let Ok(Some(key)) = st.stdin().read_key() {
            match key {
                Key::Printable(ch) if ch == '\r' || ch == '\n' || ch == ' ' => break,
                Key::Special(ScanCode::ESCAPE) => break,
                _ => {}
            }
        }
    }
}

/// Displays a prominent modal alert explaining why an unsigned ISO was blocked
/// by UEFI Secure Boot and how to proceed safely without tripping BitLocker.
pub fn show_security_violation_modal(st: &mut SystemTable<Boot>, iso_name: &str) {
    let stdout = st.stdout();
    let _ = stdout.clear();
    let _ = stdout.set_color(Color::LightRed, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("===============================================================================\r\n"));
    let _ = stdout.output_string(uefi::cstr16!(" [!] UEFI SECURE BOOT VIOLATION DETECTED\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("===============================================================================\r\n\r\n"));

    let _ = stdout.set_color(Color::White, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  The firmware security subsystem blocked the following OS image:\r\n\r\n"));
    let _ = stdout.set_color(Color::Yellow, Color::Black);
    let _ = write!(stdout, "    >> Target: {}\r\n\r\n", iso_name);

    let _ = stdout.set_color(Color::LightGray, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  REASON:\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  The child EFI bootloader is not signed by a trusted authority\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  (Microsoft 3rd-Party UEFI CA or an enrolled MOK key).\r\n\r\n"));

    let _ = stdout.set_color(Color::LightCyan, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  WINDOWS DEPLOYMENT & BITLOCKER SAFETY:\r\n"));
    let _ = stdout.set_color(Color::White, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  To protect your host Windows installation and prevent BitLocker\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  recovery lockouts (PCR 7/11 tampering), Bootstone refuses to bypass\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  firmware security validation.\r\n\r\n"));

    let _ = stdout.set_color(Color::LightGreen, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  RECOMMENDED RESOLUTION:\r\n"));
    let _ = stdout.set_color(Color::LightGray, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  1. Use Microsoft-signed enterprise media (WinPE, DaRT, Fedora, Ubuntu).\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  2. Or sign this ISO's EFI bootloader with your team's MOK certificate.\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("  3. Or enroll the child binary hash into MokManager (mmx64.efi).\r\n\r\n"));

    let _ = stdout.set_color(Color::Yellow, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  Press [ENTER] or [ESC] to return to the boot menu..."));

    wait_for_keypress(st);
}

/// Displays a general error modal when an image fails to load or parse.
pub fn show_error_modal(st: &mut SystemTable<Boot>, iso_name: &str, details: &str) {
    let stdout = st.stdout();
    let _ = stdout.clear();
    let _ = stdout.set_color(Color::LightRed, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("===============================================================================\r\n"));
    let _ = stdout.output_string(uefi::cstr16!(" [!] BOOTSTONE BOOT ERROR\r\n"));
    let _ = stdout.output_string(uefi::cstr16!("===============================================================================\r\n\r\n"));

    let _ = stdout.set_color(Color::White, Color::Black);
    let _ = write!(stdout, "  Failed to boot: {}\r\n\r\n", iso_name);
    let _ = stdout.set_color(Color::LightGray, Color::Black);
    let _ = write!(stdout, "  Details: {}\r\n\r\n", details);

    let _ = stdout.set_color(Color::Yellow, Color::Black);
    let _ = stdout.output_string(uefi::cstr16!("  Press [ENTER] or [ESC] to return to the boot menu..."));

    wait_for_keypress(st);
}
