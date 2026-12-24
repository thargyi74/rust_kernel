// SPDX-License-Identifier: GPL-2.0-only
//! The arguments of `mmap`. Linux counterparts:
//! `include/uapi/asm-generic/mman-common.h`, `mman.h` and
//! `include/uapi/linux/mman.h`.

// What the memory may be used for (`mman-common.h:10-12`).
pub const PROT_READ: i32 = 1;
pub const PROT_WRITE: i32 = 2;
pub const PROT_EXEC: i32 = 4;

/// Other processes see the changes (`linux/mman.h:17`). Not supported.
pub const MAP_SHARED: i32 = 1;
/// Only this process sees the changes (`linux/mman.h:18`).
pub const MAP_PRIVATE: i32 = 2;
/// Exactly at `addr`, in place of what is there (`mman-common.h:22`).
pub const MAP_FIXED: i32 = 0x10;
/// No file: the memory starts as zeros (`mman-common.h:23`).
pub const MAP_ANONYMOUS: i32 = 0x20;
/// Do not reserve memory (`asm-generic/mman.h:11`). We never do.
pub const MAP_NORESERVE: i32 = 0x4000;
/// A hint that this is a stack (`mman-common.h:28`). It changes nothing.
pub const MAP_STACK: i32 = 0x2_0000;
/// `MAP_FIXED`, but fail if something is there (`mman-common.h:31`).
pub const MAP_FIXED_NOREPLACE: i32 = 0x10_0000;
