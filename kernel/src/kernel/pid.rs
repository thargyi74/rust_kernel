// SPDX-License-Identifier: GPL-2.0-only
//! Process IDs and the process tree. Linux counterpart: `alloc_pid` in
//! `kernel/pid.c`, without the IDR: PIDs count up from 1 and are never
//! reused (M4 plan); and `tasklist_lock` with the task list.

use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use foundation::sync::SpinLock;
use klib::process::ProcessTree;

/// Every task but idle, with its parent (Linux `tasklist_lock` and the
/// task list). The lock order is `TASKLIST`, then the run queue, then a
/// task's own locks. No interrupt handler takes it.
pub static TASKLIST: SpinLock<ProcessTree<Arc<Task>>> = SpinLock::new(ProcessTree::new());

/// The next PID to hand out.
static NEXT_PID: AtomicU32 = AtomicU32::new(1);

/// A new PID.
///
/// # Panics
///
/// When all 2^32 - 1 are used.
pub fn alloc_pid() -> Pid {
    // A plain load and store: tasks switch only inside `schedule()`, and no
    // interrupt handler allocates a PID, so nothing runs between the two on
    // the one CPU (until M7).
    let pid = NEXT_PID.load(Relaxed);
    let next = pid.checked_add(1).unwrap_or_else(|| panic!("alloc_pid: out of PIDs"));
    NEXT_PID.store(next, Relaxed);
    pid
}
