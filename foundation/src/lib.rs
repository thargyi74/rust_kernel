// SPDX-License-Identifier: GPL-2.0-only
//! `foundation`: the only crate in rust_kernel allowed to use `unsafe`.
//!
//! It owns everything that touches the machine directly (boot entry, CPU
//! registers, device registers, firmware calls) and offers safe functions to
//! the `kernel` crate, which is compiled with `#![forbid(unsafe_code)]`.
//! Linux counterpart: `arch/*`, plus the low-level parts of `mm/` and locking.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

extern crate alloc;

pub mod arch;
pub mod boot;
pub mod console;
pub mod irq;
pub mod mm;
pub mod platform;
pub mod power;
pub mod rtc;
pub mod smp;
pub mod sync;
pub mod task;
pub mod time;
pub mod uaccess;
pub mod user;
#[cfg(feature = "test-hooks")]
pub mod testing;
