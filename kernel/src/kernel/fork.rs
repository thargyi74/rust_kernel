// SPDX-License-Identifier: GPL-2.0-only
//! Making a new process. Linux counterpart: `kernel_clone`
//! (`kernel/fork.c:2727-2825`) and `clone` (`:2891-2894`), with
//! `copy_mm` → `dup_mm` copying every present user page (M4 plan,
//! answer 3: no copy-on-write).

use crate::fs::file::dup_fd;
use crate::kernel::pid::{TASKLIST, alloc_pid};
use crate::kernel::sched::core::{current, wake_up_new_task};
use crate::kernel::task::Task;
use crate::mm::mmap::current_mm;
use alloc::sync::Arc;
use foundation::sync::SpinLock;
use klib::uapi::errno::{EINVAL, ENOMEM};
use klib::uapi::signal::SIGCHLD;

/// `clone(flags, newsp, ...)`, which in M4 is only `fork` (Decision 15):
/// `flags` must be exactly `SIGCHLD` and `newsp` 0, or it is `-EINVAL`.
/// The child gets a new PID, a copy of the caller's address space, user
/// registers and fd table, and the caller's name; it returns 0 from the call, and
/// the caller gets the child's PID. `-ENOMEM` if memory or kernel stacks
/// run out; then nothing of the child is left but its unused PID.
pub fn sys_clone(flags: u64, newsp: u64) -> i64 {
    if flags != u64::from(SIGCHLD) || newsp != 0 {
        return -EINVAL;
    }
    let me = current();
    let pid = alloc_pid();
    // Under the space's lock: the copy reads every page through the linear
    // map and makes no user copy.
    let copy = current_mm().map(|mm| mm.lock().duplicate()).transpose();
    let mm = match copy {
        Ok(mm) => mm.map(|mm| Arc::new(SpinLock::new(mm))),
        Err(e) => return e,
    };
    let Some(thread) = foundation::task::fork_thread() else { return -ENOMEM };
    let child = Arc::new(Task::new(pid, thread, ""));
    child.set_comm(me.comm().as_bytes());
    *child.mm.lock() = mm;
    // `copy_files` (`fork.c:1669`).
    let files = dup_fd(&me);
    *child.files.lock() = files;
    if let Err(e) = TASKLIST.lock().insert(pid, me.pid, child.clone()) {
        panic!("clone: PID {pid} under {}: {e:?}", me.pid);
    }
    drop(me);
    wake_up_new_task(child);
    i64::from(pid)
}
