# ==============================================================================
# Nix Flake: Reproducible Development & Build Environment (flake.nix)
# ==============================================================================
# Why Nix Flakes?
# Building bare-metal firmware typically requires manually installing cross-compilers,
# UEFI target libraries, disk partitioning tools, and QEMU motherboard firmware.
# This Flake locks exact versions (via flake.lock) so `nix develop` gives every
# developer on macOS or Linux the exact same reproducible toolchain.
{
      description = "Bootstone Bare-Metal UEFI Multi-Bootloader";

      inputs = {
        # Official NixOS package repository
        nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
        # Community Rust overlay providing pre-built cross-compilation targets
        rust-overlay.url = "github:oxalica/rust-overlay";
      };

      outputs = { self, nixpkgs, rust-overlay }:
        let
          supportedSystems = [
            "aarch64-darwin" # Apple Silicon macOS
            "x86_64-darwin"  # Intel macOS
            "aarch64-linux"  # ARM64 Linux
            "x86_64-linux"   # x86_64 Linux
          ];
          forAllSystems = nixpkgs.lib.genAttrs supportedSystems;
        in {
          devShells = forAllSystems (system:
            let
              pkgs = import nixpkgs {
                inherit system;
                overlays = [ (import rust-overlay) ];
              };

              # Configure stable Rust compiler with both UEFI bare-metal targets enabled
              rustToolchain = pkgs.rust-bin.stable.latest.default.override {
                targets = [
                  "x86_64-unknown-uefi"
                  "aarch64-unknown-uefi"
                ];
              };

              # Linux-only raw disk/loop utilities (macOS uses built-in `diskutil` & `hdiutil`)
              linuxDiskTools = nixpkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
                util-linux # losetup, blkid, sfdisk
                parted
                ntfs3g
                exfatprogs
              ]);
            in {
              default = pkgs.mkShell {
                buildInputs = with pkgs; [
                  rustToolchain # cargo, rustc, llvm-tools
                  rust-analyzer # IDE language server
                  qemu          # Hardware emulator + bundled EDK2 OVMF/AAVMF UEFI firmware
                  dosfstools    # mkfs.vfat for formatting FAT32 EFI System Partitions
                  mtools        # mmd, mcopy for copying files into FAT images without root
                  xorriso       # ISO9660 creation and inspection utilities
                  cpio          # Initramfs archive utility
                  gptfdisk      # sgdisk for non-interactive GPT partition table creation
                  openssl       # Cryptographic key generation for UEFI Secure Boot MOK
                  osslsigncode  # PE/COFF Authenticode binary signing for Secure Boot
                ] ++ linuxDiskTools;

                shellHook = ''
                  echo "=== Bootstone Dev Environment (${system}) ==="
                  rustc --version
                '';
              };
            }
          );
        };
    }
