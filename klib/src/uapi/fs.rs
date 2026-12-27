// SPDX-License-Identifier: GPL-2.0-only
//! What `lseek` counts from. Linux counterpart: `include/uapi/linux/fs.h`.

/// The start of the file (`fs.h:52`).
pub const SEEK_SET: u32 = 0;
/// The position now (`fs.h:53`).
pub const SEEK_CUR: u32 = 1;
/// The end of the file (`fs.h:54`).
pub const SEEK_END: u32 = 2;
/// The next byte of data from the offset on (`fs.h:55`).
pub const SEEK_DATA: u32 = 3;
/// The next hole from the offset on (`fs.h:56`).
pub const SEEK_HOLE: u32 = 4;
