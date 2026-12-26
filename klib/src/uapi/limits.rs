// SPDX-License-Identifier: GPL-2.0-only
//! Limits that user space sees. Linux counterpart:
//! `include/uapi/linux/limits.h`.

/// The longest file name, without its NUL (`limits.h:12`).
pub const NAME_MAX: usize = 255;
/// The longest path, with its NUL (`limits.h:13`).
pub const PATH_MAX: usize = 4096;
/// The longest write to a pipe that is never mixed with another one
/// (`limits.h:14`).
pub const PIPE_BUF: usize = 4096;
/// The most pieces of one `writev` (`include/uapi/linux/uio.h:46`).
pub const UIO_MAXIOV: u64 = 1024;
