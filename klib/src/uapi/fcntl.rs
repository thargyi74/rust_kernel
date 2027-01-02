// SPDX-License-Identifier: GPL-2.0-only
//! The flags of `openat` and its relatives, and the commands of `fcntl`.
//! Four flags have their own value on some architectures
//! (`klib::arch::native::uapi`). Linux counterparts:
//! `include/uapi/asm-generic/fcntl.h:18-66` and
//! `include/uapi/linux/fcntl.h`.

pub use crate::arch::native::uapi::{O_DIRECT, O_DIRECTORY, O_LARGEFILE, O_NOFOLLOW};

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
/// Every write goes to the end of the file.
pub const O_APPEND: i32 = 0x400;
/// Return `-EAGAIN` instead of waiting.
pub const O_NONBLOCK: i32 = 0x800;
/// Close the fd on `execve`.
pub const O_CLOEXEC: i32 = 0x8_0000;

/// `fcntl`: a second fd for the file, the lowest one from the argument on
/// (`asm-generic/fcntl.h:110-114`).
pub const F_DUPFD: u32 = 0;
/// Read the fd's own flags: only [`FD_CLOEXEC`].
pub const F_GETFD: u32 = 1;
pub const F_SETFD: u32 = 2;
/// Read the open file's flags.
pub const F_GETFL: u32 = 3;
pub const F_SETFL: u32 = 4;
/// `F_DUPFD` with the close-on-exec bit set (`linux/fcntl.h:30`).
pub const F_DUPFD_CLOEXEC: u32 = 1030;
/// The fd is closed on `execve` (`asm-generic/fcntl.h:172`).
pub const FD_CLOEXEC: u32 = 1;

/// As a directory fd: the working directory (`linux/fcntl.h:106`).
pub const AT_FDCWD: i32 = -100;
/// `unlinkat`: remove a directory (`linux/fcntl.h:181`).
pub const AT_REMOVEDIR: i32 = 0x200;
/// `newfstatat`: tell about a link itself (`linux/fcntl.h:133`). We have no
/// symbolic links.
pub const AT_SYMLINK_NOFOLLOW: i32 = 0x100;
/// Don't mount anything on the way (`linux/fcntl.h:137`).
pub const AT_NO_AUTOMOUNT: i32 = 0x800;
/// An empty path means the directory fd itself (`linux/fcntl.h:139`).
pub const AT_EMPTY_PATH: i32 = 0x1000;
