// SPDX-License-Identifier: GPL-2.0-only
//! Small calls that tell a program where it runs. Linux counterparts:
//! `kernel/sys.c`, `ksys_sync` in `fs/sync.c`, and `set_tid_address` in
//! `kernel/fork.c`.

use crate::kernel::sched::core::current;
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::uapi::errno::EFAULT;

/// The length of each field of `struct new_utsname`, its NUL included
/// (`include/uapi/linux/utsname.h:23-32`).
const NEW_UTS_LEN: usize = 65;

/// `struct new_utsname`: the system, the host name, the release, the version,
/// the machine and the domain. A program may read the release as "what can
/// this kernel do", so it is the Linux we follow.
const UTS_NAME: [&str; 6] = ["Linux", "(none)", "7.3.0", "#1 rust_kernel", "aarch64", "(none)"];

/// `uname(name)` (`newuname`, `sys.c:1351-1366`).
pub fn sys_uname(name: u64) -> i64 {
    let mut b = [0; 6 * NEW_UTS_LEN];
    for (field, text) in b.as_chunks_mut::<NEW_UTS_LEN>().0.iter_mut().zip(UTS_NAME) {
        field[..text.len()].copy_from_slice(text.as_bytes());
    }
    if copy_to_user(UserPtr(name), &b).is_ok() { 0 } else { -EFAULT }
}

/// `sync()` (`fs/sync.c:109-113`): there is no disk to write to.
pub fn sys_sync() -> i64 {
    0
}

/// `getuid`, `geteuid`, `getgid` and `getegid` (`sys.c:1027-1048`): everybody
/// is user 0 in group 0.
pub fn sys_getuid() -> i64 {
    0
}

/// `set_tid_address(tidptr)` (`kernel/fork.c:1837-1842`): returns the caller's
/// thread ID, which is its PID. Linux writes 0 to `tidptr` when the thread
/// ends and somebody else still uses its memory. That is for threads, and we
/// have none, so the address is not kept.
pub fn sys_set_tid_address(_tidptr: u64) -> i64 {
    i64::from(current().pid)
}
