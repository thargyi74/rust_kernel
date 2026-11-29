// SPDX-License-Identifier: GPL-2.0-only
//! System-call numbers, the value user code puts in `x8`. Linux
//! counterpart: `scripts/syscall.tbl` (the generic table that arm64 uses),
//! from which `include/uapi/asm-generic/unistd.h` is made.

/// `write(fd, buf, count)` (`syscall.tbl:83`).
pub const NR_WRITE: u64 = 64;
/// `exit(code)` (`syscall.tbl:120`).
pub const NR_EXIT: u64 = 93;
/// `exit_group(code)` (`syscall.tbl:121`).
pub const NR_EXIT_GROUP: u64 = 94;
