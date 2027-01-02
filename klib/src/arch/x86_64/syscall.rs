// SPDX-License-Identifier: GPL-2.0-only
//! x86-64's system-call numbers. Linux counterpart:
//! `arch/x86/entry/syscalls/syscall_64.tbl`.
//!
//! The table comes with Task 14 of the M8 plan. Until then every call is an
//! unknown one. No program can make one before that.

use crate::syscall::Syscall;

/// `read(fd, buf, count)` (`syscall_64.tbl:12`).
pub const NR_READ: u64 = 0;
/// `munmap(addr, len)` (`syscall_64.tbl:23`).
pub const NR_MUNMAP: u64 = 11;
/// `restart_syscall(void)` (`syscall_64.tbl:231`).
pub const NR_RESTART_SYSCALL: u64 = 219;

/// The call that `nr` names, with its arguments.
pub fn decode(nr: u64, _args: [u64; 6]) -> Syscall {
    Syscall::Unknown { nr }
}

/// The name of system call `nr`, if Linux has it.
pub fn syscall_name(_nr: u64) -> Option<&'static str> {
    None
}
