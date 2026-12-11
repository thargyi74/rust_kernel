// SPDX-License-Identifier: GPL-2.0-only
//! The scheduler. Linux counterpart: `kernel/sched/`, and `kernel_thread`
//! from `kernel/fork.c`.

pub mod core;
pub mod idle;
pub mod selftest;

use self::core::wake_up_new_task;
use crate::kernel::pid::alloc_pid;
use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use klib::uapi::errno::ENOMEM;

/// Starts a kernel thread that runs `f(arg)`, named `comm` (Linux
/// `kernel_thread` → `kernel_clone`): a new task with a new PID, queued to
/// run. `-ENOMEM` if no kernel stack is left.
pub fn kernel_thread(f: fn(usize), arg: usize, comm: &str) -> Result<Pid, i64> {
    let thread = foundation::task::kernel_thread(f, arg).ok_or(-ENOMEM)?;
    let pid = alloc_pid();
    wake_up_new_task(Arc::new(Task::new(pid, thread, comm)));
    Ok(pid)
}
