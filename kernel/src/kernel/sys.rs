// SPDX-License-Identifier: GPL-2.0-only
//! Small calls that tell a program where it runs. Linux counterparts:
//! `kernel/sys.c`, `ksys_sync` in `fs/sync.c`, and `set_tid_address` in
//! `kernel/fork.c`. Also process groups and sessions, whose rules are in
//! `klib::process`. And `sysinfo`: the time, the load and the memory at a
//! glance.

use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::current;
use crate::kernel::sched::loadavg::avenrun;
use crate::kernel::task::Pid;
use crate::time::timekeeping::ktime_get;
use foundation::arch::NAME;
use foundation::mm::{nr_free_pages, totalram_pages};
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::mm::addr::PAGE_SIZE;
use klib::sched::loadavg::FSHIFT;
use klib::time::timer::NSEC_PER_SEC;
use klib::uapi::errno::{EFAULT, ESRCH};
use klib::uapi::sysinfo::{SI_LOAD_SHIFT, SysInfo};

/// The length of each field of `struct new_utsname`, its NUL included
/// (`include/uapi/linux/utsname.h:23-32`).
const NEW_UTS_LEN: usize = 65;

/// `struct new_utsname`: the system, the host name, the release, the version,
/// the machine and the domain. A program may read the release as "what can
/// this kernel do", so it is the Linux we follow.
const UTS_NAME: [&str; 6] = ["Linux", "(none)", "7.3.0", "#1 rust_kernel", NAME, "(none)"];

/// `uname(name)` (`newuname`, `sys.c:1351-1366`).
pub fn sys_uname(name: u64) -> i64 {
    let mut b = [0; 6 * NEW_UTS_LEN];
    for (field, text) in b.as_chunks_mut::<NEW_UTS_LEN>().0.iter_mut().zip(UTS_NAME) {
        field[..text.len()].copy_from_slice(text.as_bytes());
    }
    if copy_to_user(UserPtr(name), &b).is_ok() { 0 } else { -EFAULT }
}

/// `sysinfo(info)` (`do_sysinfo`, `sys.c:2934-3007`): the time since the boot,
/// the load, the memory and the number of processes. `-EFAULT` for a bad
/// pointer.
pub fn sys_sysinfo(info: u64) -> i64 {
    let procs = TASKLIST.lock().len();
    let sysinfo = SysInfo {
        uptime: ktime_get().div_ceil(NSEC_PER_SEC as u64) as i64,
        loads: avenrun().map(|load| load << (SI_LOAD_SHIFT - FSHIFT)),
        totalram: totalram_pages() * PAGE_SIZE,
        freeram: nr_free_pages() * PAGE_SIZE,
        // Linux cuts the number to 16 bits, too.
        procs: procs as u16,
    };
    if copy_to_user(UserPtr(info), &sysinfo.to_bytes()).is_ok() { 0 } else { -EFAULT }
}

/// `umask(mask)` (`sys.c:1960-1964`): a new file or directory of the caller
/// gets none of the rights in `mask`. Returns the mask before. Children start
/// with a copy, and it stays over an `execve`.
pub fn sys_umask(mask: i32) -> i64 {
    let me = current();
    let old = me.umask();
    me.set_umask(mask as u32 & 0o777);
    i64::from(old)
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

/// `setsid()` (`sys.c:1268-1306`): the caller leads a new session, which has
/// no controlling terminal. Returns its PID; `-EPERM` if a group has that
/// number.
pub fn sys_setsid() -> i64 {
    let me = current().pid;
    let new = TASKLIST.lock().setsid(me);
    new.map_or_else(|e| e, i64::from)
}

/// `setpgid(pid, pgid)` (`sys.c:1114-1185`): moves the caller or a child of it
/// to a process group.
pub fn sys_setpgid(pid: i32, pgid: i32) -> i64 {
    let me = current().pid;
    let moved = TASKLIST.lock().setpgid(me, pid, pgid);
    moved.map_or_else(|e| e, |()| 0)
}

/// `getpgid(pid)` (`sys.c:1187-1218`): the process group of `pid`, or with 0 of
/// the caller. `-ESRCH` if there is no such process.
pub fn sys_getpgid(pid: i32) -> i64 {
    let Some(pid) = pid_or_me(pid) else { return -ESRCH };
    TASKLIST.lock().pgid(pid).map_or(-ESRCH, i64::from)
}

/// `getsid(pid)` (`sys.c:1229-1254`): the same for the session.
pub fn sys_getsid(pid: i32) -> i64 {
    let Some(pid) = pid_or_me(pid) else { return -ESRCH };
    TASKLIST.lock().sid(pid).map_or(-ESRCH, i64::from)
}

/// `pid`, or the caller's PID for 0; `None` for a negative number.
fn pid_or_me(pid: i32) -> Option<Pid> {
    if pid == 0 { Some(current().pid) } else { Pid::try_from(pid).ok() }
}
