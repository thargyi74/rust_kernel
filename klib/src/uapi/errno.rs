// SPDX-License-Identifier: GPL-2.0-only
//! Error numbers. A system call returns `-errno` on failure. Linux
//! counterpart: `include/uapi/asm-generic/errno-base.h` and `errno.h`.

/// Operation not permitted (`errno-base.h:5`).
pub const EPERM: i64 = 1;
/// No such file or directory (`errno-base.h:6`).
pub const ENOENT: i64 = 2;
/// No such process (`errno-base.h:7`).
pub const ESRCH: i64 = 3;
/// Argument list too long (`errno-base.h:11`).
pub const E2BIG: i64 = 7;
/// Exec format error (`errno-base.h:12`).
pub const ENOEXEC: i64 = 8;
/// Bad file number (`errno-base.h:13`).
pub const EBADF: i64 = 9;
/// No child processes (`errno-base.h:14`).
pub const ECHILD: i64 = 10;
/// Out of memory (`errno-base.h:16`).
pub const ENOMEM: i64 = 12;
/// Bad address (`errno-base.h:18`).
pub const EFAULT: i64 = 14;
/// Invalid argument (`errno-base.h:26`).
pub const EINVAL: i64 = 22;
/// File name too long (`errno.h:8`).
pub const ENAMETOOLONG: i64 = 36;
/// Invalid system call number (`errno.h:18`).
pub const ENOSYS: i64 = 38;
