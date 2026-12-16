// SPDX-License-Identifier: GPL-2.0-only
//! Numbers that user space sees: error codes, signals and system-call
//! numbers. Linux counterpart: `include/uapi/asm-generic/`.

pub mod errno;
pub mod reboot;
pub mod sched;
pub mod signal;
pub mod unistd;
pub mod wait;
