// SPDX-License-Identifier: GPL-2.0-only
//! Process IDs and the process tree. Linux counterpart: `alloc_pid` in
//! `kernel/pid.c`, without the IDR: PIDs count up from 1 and are never
//! reused (M4 plan); and `tasklist_lock` with the task list.

use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use foundation::sync::SpinLock;
use klib::process::ProcessTree;

/// Every task but idle, with its parent (Linux `tasklist_lock` and the
/// task list). The lock order is `TASKLIST`, then the run queue, then a
/// task's own locks. No interrupt handler takes it.
pub static TASKLIST: SpinLock<ProcessTree<Arc<Task>>> = SpinLock::new(ProcessTree::new());

/// The next PID to hand out (Linux `pidmap_lock` and the IDR). A leaf lock:
/// `kernel_thread` takes it under `TASKLIST`.
static NEXT_PID: SpinLock<Pid> = SpinLock::new(1);

/// A new PID.
///
/// # Panics
///
/// When all 2^32 - 1 are used.
pub fn alloc_pid() -> Pid {
    let mut next = NEXT_PID.lock();
    let pid = *next;
    *next = pid.checked_add(1).unwrap_or_else(|| panic!("alloc_pid: out of PIDs"));
    pid
}

/// The PID that was handed out last, 0 before the first one (Linux
/// `idr_get_cursor` in `loadavg_proc_show`). There have been at most so many
/// processes: a `fork` that fails uses up a PID.
pub fn last_pid() -> Pid {
    *NEXT_PID.lock() - 1
}
