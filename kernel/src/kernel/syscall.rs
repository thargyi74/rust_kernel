// SPDX-License-Identifier: GPL-2.0-only
//! The system-call dispatcher. Linux counterpart: `invoke_syscall`
//! (`arch/arm64/kernel/syscall.c:38-55`), its table, and `sys_ni_syscall`
//! (`kernel/sys_ni.c:20-23`) for numbers with no call. A `match` on the
//! decoded call has no empty slots, so it needs no bounds check.

use crate::fs::read_write::sys_write;
use crate::kernel::exit::sys_exit;
use crate::pr_info;
use foundation::user::SyscallAction;
use klib::syscall::{Syscall, decode};
use klib::uapi::errno::ENOSYS;

/// Runs system call `nr` with the argument registers `args`.
pub fn invoke_syscall(nr: u64, args: [u64; 6]) -> SyscallAction {
    match decode(nr, args) {
        Syscall::Write { fd, buf, count } => SyscallAction::Return(sys_write(fd, buf, count)),
        Syscall::Exit { code } | Syscall::ExitGroup { code } => sys_exit(code),
        Syscall::Unknown { nr } => {
            pr_info!("rust_kernel: unknown system call {}", nr);
            SyscallAction::Return(-ENOSYS)
        }
    }
}
