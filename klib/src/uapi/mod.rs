// SPDX-License-Identifier: GPL-2.0-only
//! Numbers that user space sees: error codes, signals, limits, file types
//! and system-call numbers. Linux counterpart: `include/uapi/`.

pub mod errno;
pub mod fcntl;
pub mod fs;
pub mod ioctls;
pub mod limits;
pub mod mman;
pub mod poll;
pub mod reboot;
pub mod sched;
pub mod signal;
pub mod stat;
pub mod syscall_names;
pub mod sysinfo;
pub mod termbits;
pub mod time;
pub mod unistd;
pub mod wait;
