// SPDX-License-Identifier: GPL-2.0-only
//! Error numbers. A system call returns `-errno` on failure. Linux
//! counterpart: `include/uapi/asm-generic/errno-base.h` and `errno.h`.

/// Bad file number (`errno-base.h:13`).
pub const EBADF: i64 = 9;
/// No child processes (`errno-base.h:14`).
pub const ECHILD: i64 = 10;
/// Out of memory (`errno-base.h:16`).
pub const ENOMEM: i64 = 12;
/// Bad address (`errno-base.h:18`).
pub const EFAULT: i64 = 14;
/// Invalid system call number (`errno.h:18`).
pub const ENOSYS: i64 = 38;
