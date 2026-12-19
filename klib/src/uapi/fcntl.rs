// SPDX-License-Identifier: GPL-2.0-only
//! The flags of `openat` and its relatives, with arm64's values. Linux
//! counterparts: `include/uapi/asm-generic/fcntl.h:18-66` and
//! `arch/arm64/include/uapi/asm/fcntl.h:23-26`, which replaces four of
//! them, and `include/uapi/linux/fcntl.h`.

/// The access mode: the two low bits.
pub const O_ACCMODE: i32 = 3;
pub const O_RDONLY: i32 = 0;
pub const O_WRONLY: i32 = 1;
pub const O_RDWR: i32 = 2;
/// Create the file if it is missing.
pub const O_CREAT: i32 = 0x40;
/// With `O_CREAT`: the file must not exist.
pub const O_EXCL: i32 = 0x80;
/// Don't make a terminal the controlling one.
pub const O_NOCTTY: i32 = 0x100;
/// Empty the file.
pub const O_TRUNC: i32 = 0x200;
pub const O_APPEND: i32 = 0x400;
/// Return `-EAGAIN` instead of waiting.
pub const O_NONBLOCK: i32 = 0x800;
/// Must be a directory. The generic value is `1 << 16`.
pub const O_DIRECTORY: i32 = 0x4000;
/// Don't follow a link. The generic value is `1 << 17`.
pub const O_NOFOLLOW: i32 = 0x8000;
/// The generic value is `1 << 14`.
pub const O_DIRECT: i32 = 0x1_0000;
/// The generic value is `1 << 15`.
pub const O_LARGEFILE: i32 = 0x2_0000;
/// Close the fd on `execve`.
pub const O_CLOEXEC: i32 = 0x8_0000;

/// As a directory fd: the working directory (`linux/fcntl.h:106`).
pub const AT_FDCWD: i32 = -100;
/// `unlinkat`: remove a directory (`linux/fcntl.h:181`).
pub const AT_REMOVEDIR: i32 = 0x200;
