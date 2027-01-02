// SPDX-License-Identifier: GPL-2.0-only
//! What machine this is: its memory, its CPUs, its devices and the command
//! line. Linux counterpart: `setup_arch`, which each architecture has for
//! itself (`init/main.c:1009`).
//!
//! Each architecture makes its own [`Platform`], in `arch/<arch>/platform.rs`,
//! from what its bootloader passes. All of them have:
//! - `probe(&BootInfo)`, the only way to get one;
//! - `describe` and `describe_cpu`, the architecture's own boot lines;
//! - `check`, which says why this kernel cannot run here;
//! - `command_line` and `possible_cpus`;
//! - inside `foundation`, `memblock` and `boot_data`.
//!
//! The functions that find a device take it, too: `console::init`,
//! `irq::probe`, `rtc::probe`, `power::init`, `time::init`.

pub use crate::arch::platform::{Platform, PlatformError, Unsupported};
