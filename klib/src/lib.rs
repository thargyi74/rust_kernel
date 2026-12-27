// SPDX-License-Identifier: GPL-2.0-only
//! Safe kernel algorithms that also build and test on the host, the
//! counterpart of Linux's `lib/`. Nothing here touches hardware.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod arch;
pub mod bitmap;
pub mod cpumask;
pub mod drivers;
pub mod elf;
pub mod exec;
pub mod fdt;
pub mod firmware;
pub mod fs;
pub mod histogram;
pub mod initramfs;
pub mod mm;
pub mod params;
pub mod prandom;
pub mod process;
pub mod sched;
pub mod signal;
pub mod syscall;
pub mod time;
pub mod uapi;
