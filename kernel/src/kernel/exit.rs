// SPDX-License-Identifier: GPL-2.0-only
//! Ending a task and waiting for children. Linux counterpart:
//! `kernel/exit.c` (`do_exit` at `:906-1029`, `check_stack_usage` at
//! `:853-872`, `kernel_wait` and `do_wait`).

use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::{current, schedule, set_current_state, wake_up_process};
use crate::kernel::task::{Pid, TaskState};
use crate::pr_info;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use foundation::user::SyscallAction;
use klib::mm::layout::THREAD_SIZE;
use klib::process::{INIT_PID, WaitError, WaitFor, exit_status};
use klib::uapi::errno::ECHILD;

/// `exit(error_code)` (`kernel/exit.c:1094-1097`): only the low 8 bits of
/// the code are kept, as `do_exit((error_code & 0xff) << 8)` keeps them.
/// Each process has one thread, so `exit_group` does the same. A process
/// ends in `do_exit`; a program that `run_user` runs inside PID 1 (it has
/// no address space of its own) ends its run.
pub fn sys_exit(code: i32) -> SyscallAction {
    let is_process = current().mm.lock().is_some();
    if is_process {
        do_exit(exit_status(code));
    }
    SyscallAction::Exit((code & 0xff) as u8)
}

/// The fewest unused stack bytes any task has left at its exit (Linux
/// `lowest_to_date`). A plain load and store: tasks switch only in
/// `schedule()`, so two exits never interleave on the one CPU.
static LOWEST_TO_DATE: AtomicU64 = AtomicU64::new(THREAD_SIZE);

/// Prints Linux's line when the exiting task used more of its stack than
/// any before it (`check_stack_usage`, `exit.c:853-872`; M4 plan,
/// Decision 18).
fn check_stack_usage() {
    let tsk = current();
    let free = tsk.thread.stack_unused();
    if free < LOWEST_TO_DATE.load(Relaxed) {
        pr_info!("{} ({}) used greatest stack depth: {} bytes left", tsk.comm(), tsk.pid, free);
        LOWEST_TO_DATE.store(free, Relaxed);
    }
}

/// Ends the running task with wait status `status` (`do_exit`): it becomes
/// a zombie that its parent reaps, its children go to `init`, and it never
/// runs again.
///
/// # Panics
///
/// For `init` (PID 1), with Linux's message.
pub fn do_exit(status: u32) -> ! {
    let pid = current().pid;
    if pid == INIT_PID {
        panic!("Attempted to kill init! exitcode=0x{status:08x}");
    }
    // `exit_mm` (`exit.c:974`): the address space goes first. If its table
    // is loaded, it loads the kernel's own first (M4 plan, Decision 8).
    let mm = current().mm.lock().take();
    drop(mm);
    check_stack_usage();
    {
        let mut tree = TASKLIST.lock();
        let notice = tree.exit(pid, status).unwrap_or_else(|e| panic!("do_exit: PID {pid}: {e:?}"));
        // Under `TASKLIST`, as `exit_notify` wakes the parent under
        // `tasklist_lock`; the run queue comes after it in the lock order.
        if let Some(parent) = tree.get(notice.parent) {
            wake_up_process(parent);
        }
        if notice.init_has_zombie
            && let Some(init) = tree.get(INIT_PID)
        {
            wake_up_process(init);
        }
    }
    set_current_state(TaskState::Dead);
    // Nothing of this task is left on its stack: the tree holds its
    // `Task` until the parent reaps it.
    schedule();
    panic!("do_exit: PID {pid} ran again after it died");
}

/// Waits for a child of the running task that `which` matches to exit,
/// reaps it, and returns its PID and wait status (Linux `kernel_wait` →
/// `do_wait`). `-ECHILD` if no child matches.
pub fn kernel_wait(which: WaitFor) -> Result<(Pid, u32), i64> {
    let me = current().pid;
    loop {
        // Before the check, so that an exit after it still wakes us.
        set_current_state(TaskState::Interruptible);
        let reaped = TASKLIST.lock().reap(me, which);
        match reaped {
            Ok(Some(r)) => {
                set_current_state(TaskState::Running);
                // `r` holds the child's `Task`; it goes here, after the
                // `TASKLIST` guard (dropped above).
                return Ok((r.pid, r.status));
            }
            Err(WaitError::NoChild) => {
                set_current_state(TaskState::Running);
                return Err(-ECHILD);
            }
            Ok(None) => schedule(),
        }
    }
}
