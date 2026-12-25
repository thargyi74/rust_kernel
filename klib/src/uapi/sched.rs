// SPDX-License-Identifier: GPL-2.0-only
//! `clone` flags. Linux counterpart: `include/uapi/linux/sched.h`.

/// The low byte of the flags: the signal sent to the parent at exit
/// (`sched.h:10`).
pub const CSIGNAL: u64 = 0xff;
/// Share the address space (`sched.h:11`): only for `vfork`, so only
/// together with `CLONE_VFORK`.
pub const CLONE_VM: u64 = 0x100;
/// The parent sleeps until the child execs or exits (`sched.h:17`).
pub const CLONE_VFORK: u64 = 0x4000;
