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
/// `sched_yield()` (`syscall.tbl:159`).
pub const NR_SCHED_YIELD: u64 = 124;
/// `reboot(magic1, magic2, cmd, arg)` (`syscall.tbl:179`).
pub const NR_REBOOT: u64 = 142;
/// `getpid()` (`syscall.tbl:213`).
pub const NR_GETPID: u64 = 172;
/// `getppid()` (`syscall.tbl:214`).
pub const NR_GETPPID: u64 = 173;
/// `clone(flags, newsp, parent_tid, tls, child_tid)` (`syscall.tbl:264`).
pub const NR_CLONE: u64 = 220;
/// `execve(filename, argv, envp)` (`syscall.tbl:265`).
pub const NR_EXECVE: u64 = 221;
/// `wait4(pid, wstatus, options, rusage)` (`syscall.tbl:309`).
pub const NR_WAIT4: u64 = 260;
