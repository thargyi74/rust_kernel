// SPDX-License-Identifier: GPL-2.0-only
//! The scheduler. Linux counterpart: `kernel/sched/`, and `kernel_thread`
//! from `kernel/fork.c`.

pub mod core;
pub mod idle;
pub mod selftest;
pub mod wait;

use self::core::{current, wake_up_new_task};
use crate::kernel::pid::{TASKLIST, alloc_pid};
use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use klib::uapi::errno::ENOMEM;

/// Starts a kernel thread that runs `f(arg)`, named `comm`, as a child of
/// the running task (Linux `kernel_thread` → `kernel_clone`): a new task
/// with a new PID, in the process tree and queued to run. `-ENOMEM` if no
/// kernel stack is left.
pub fn kernel_thread(f: fn(usize), arg: usize, comm: &str) -> Result<Pid, i64> {
    let thread = foundation::task::kernel_thread(f, arg).ok_or(-ENOMEM)?;
    let parent = current().pid;
    let task = {
        let mut tree = TASKLIST.lock();
        let pid = alloc_pid();
        let task = Arc::new(Task::new(pid, thread, comm));
        if let Err(e) = tree.insert(pid, parent, task.clone()) {
            panic!("kernel_thread: PID {pid} under {parent}: {e:?}");
        }
        task
    };
    let pid = task.pid;
    wake_up_new_task(task);
    Ok(pid)
}
