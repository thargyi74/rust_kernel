// SPDX-License-Identifier: GPL-2.0-only
//! Ending a program. Linux counterpart: `kernel/exit.c`.

use foundation::user::SyscallAction;

/// `exit(error_code)` (`kernel/exit.c:1094-1097`): only the low 8 bits of
/// the code are kept, as `do_exit((error_code & 0xff) << 8)` keeps them.
/// One program runs at a time, so `exit_group` does the same.
pub fn sys_exit(code: i32) -> SyscallAction {
    SyscallAction::Exit((code & 0xff) as u8)
}
