// SPDX-License-Identifier: GPL-2.0-only
//! Error numbers. A system call returns `-errno` on failure. Linux
//! counterpart: `include/uapi/asm-generic/errno-base.h` and `errno.h`.

/// Operation not permitted (`errno-base.h:5`).
pub const EPERM: i64 = 1;
/// No such file or directory (`errno-base.h:6`).
pub const ENOENT: i64 = 2;
/// No such process (`errno-base.h:7`).
pub const ESRCH: i64 = 3;
/// Interrupted system call (`errno-base.h:8`).
pub const EINTR: i64 = 4;
/// I/O error (`errno-base.h:9`).
pub const EIO: i64 = 5;
/// No such device or address (`errno-base.h:10`).
pub const ENXIO: i64 = 6;
/// Argument list too long (`errno-base.h:11`).
pub const E2BIG: i64 = 7;
/// Exec format error (`errno-base.h:12`).
pub const ENOEXEC: i64 = 8;
/// Bad file number (`errno-base.h:13`).
pub const EBADF: i64 = 9;
/// No child processes (`errno-base.h:14`).
pub const ECHILD: i64 = 10;
/// Try again (`errno-base.h:15`).
pub const EAGAIN: i64 = 11;
/// Out of memory (`errno-base.h:16`).
pub const ENOMEM: i64 = 12;
/// Permission denied (`errno-base.h:17`).
pub const EACCES: i64 = 13;
/// Bad address (`errno-base.h:18`).
pub const EFAULT: i64 = 14;
/// Device or resource busy (`errno-base.h:20`).
pub const EBUSY: i64 = 16;
/// File exists (`errno-base.h:21`).
pub const EEXIST: i64 = 17;
/// No such device (`errno-base.h:23`).
pub const ENODEV: i64 = 19;
/// Not a directory (`errno-base.h:24`).
pub const ENOTDIR: i64 = 20;
/// Is a directory (`errno-base.h:25`).
pub const EISDIR: i64 = 21;
/// Invalid argument (`errno-base.h:26`).
pub const EINVAL: i64 = 22;
/// File table overflow (`errno-base.h:27`).
pub const ENFILE: i64 = 23;
/// Too many open files (`errno-base.h:28`).
pub const EMFILE: i64 = 24;
/// Not a typewriter (`errno-base.h:29`): an `ioctl` the file does not know.
pub const ENOTTY: i64 = 25;
/// File too large (`errno-base.h:31`).
pub const EFBIG: i64 = 27;
/// No space left on device (`errno-base.h:32`).
pub const ENOSPC: i64 = 28;
/// Illegal seek (`errno-base.h:33`): a pipe or a terminal has no positions.
pub const ESPIPE: i64 = 29;
/// Broken pipe (`errno-base.h:36`).
pub const EPIPE: i64 = 32;
/// Math result not representable (`errno-base.h:38`): `getcwd`'s buffer is too small.
pub const ERANGE: i64 = 34;
/// File name too long (`errno.h:8`).
pub const ENAMETOOLONG: i64 = 36;
/// Invalid system call number (`errno.h:18`).
pub const ENOSYS: i64 = 38;
/// Directory not empty (`errno.h:20`).
pub const ENOTEMPTY: i64 = 39;
/// Operation not supported on transport endpoint (`errno.h:79`): here a clock
/// that nobody can sleep on.
pub const EOPNOTSUPP: i64 = 95;
