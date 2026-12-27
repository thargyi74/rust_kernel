// SPDX-License-Identifier: GPL-2.0-only
//! The scheduler. Linux counterpart: `kernel/sched/`, and `kernel_thread`
//! from `kernel/fork.c`.

pub mod core;
pub mod cputime;
pub mod gate;
pub mod idle;
pub mod loadavg;
pub mod measure;
pub mod selftest;
pub mod smp_selftest;
pub mod syscalls;
pub mod wait;

use self::core::{current, wake_up_new_task};
use crate::kernel::pid::{TASKLIST, alloc_pid};
use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use klib::cpumask::CpuMask;
use klib::uapi::errno::ENOMEM;

/// Starts a kernel thread that runs `f(arg)`, named `comm`, as a child of
/// `parent` (Linux `kernel_thread` → `kernel_clone`): a new task with a new
/// PID, in the process tree and queued to run, on the CPUs of the task that
/// calls this. A thread that never ends gets parent 0, so that no `wait4`
/// ever waits for it (M6 plan, Decision 12); in Linux that is `kthreadd`.
/// `-ENOMEM` if no kernel stack is left.
pub fn kernel_thread(f: fn(usize), arg: usize, comm: &str, parent: Pid) -> Result<Pid, i64> {
    kernel_thread_on(current().allowed(), f, arg, comm, parent)
}

/// As [`kernel_thread`], but the new thread may run on the CPUs of `cpus`
/// (Linux `kthread_create_on_cpu` and `kthread_bind_mask`).
///
/// # Panics
///
/// If none of `cpus` is online.
pub fn kernel_thread_on(cpus: CpuMask, f: fn(usize), arg: usize, comm: &str, parent: Pid) -> Result<Pid, i64> {
    let thread = foundation::task::kernel_thread(f, arg).ok_or(-ENOMEM)?;
    let task = {
        let mut tree = TASKLIST.lock();
        let pid = alloc_pid();
        let task = Arc::new(Task::new(pid, thread, comm, cpus));
        if let Err(e) = tree.insert(pid, parent, task.clone()) {
            panic!("kernel_thread: PID {pid} under {parent}: {e:?}");
        }
        task
    };
    let pid = task.pid;
    wake_up_new_task(task);
    Ok(pid)
}
