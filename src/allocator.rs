//! # Bare-Metal UEFI Memory Allocator
//!
//! ## What is a Global Allocator?
//! In standard Rust programs, memory allocation (like creating a `Vec` or `String`)
//! relies on an operating system like Linux, macOS, or Windows to provide memory via
//! standard C runtime functions (`malloc`/`free`).
//!
//! Because Bootstone runs directly on the motherboard firmware (bare metal) with
//! `#![no_std]`, there is no operating system yet!
//!
//! ## How UEFI Manages Memory
//! UEFI firmware exposes its own memory management services via its `BootServices` table:
//! - **Pool Allocation (`AllocatePool` / `FreePool`):** For small arbitrary heap allocations.
//! - **Page Allocation (`AllocatePages` / `FreePages`):** For page-aligned allocations (4 KiB pages).
//!
//! ## How Bootstone Uses This
//! The `uefi` crate provides a built-in global allocator implementation (enabled via
//! the `"global_allocator"` feature in `Cargo.toml`). When `uefi::helpers::init()` is called
//! at startup in `src/main.rs`, it registers this allocator so standard Rust collection
//! types (`alloc::vec::Vec`, `alloc::string::String`, `alloc::boxed::Box`) work seamlessly.
//!
//! > **Note for novices:** All heap memory allocated through this mechanism exists in UEFI
//! > `LoaderData` or `BootServicesData` memory. When a child operating system boots and calls
//! > `ExitBootServices()`, the firmware reclaims this memory for the OS kernel.
