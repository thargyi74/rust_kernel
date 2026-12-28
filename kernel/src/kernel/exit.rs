// SPDX-License-Identifier: GPL-2.0-only
//! Ending a task and waiting for children. Linux counterpart:
//! `kernel/exit.c` (`do_exit` at `:906-1029`, `check_stack_usage` at
//! `:853-872`, `kill_orphaned_pgrp` at `:407-430`, `kernel_wait`, `do_wait`
//! and `kernel_wait4` at `:1857-1898`), and `getpid`/`getppid` (`kernel/sys.c:999-1022`).

use crate::drivers::tty::tty_jobctrl::disassociate_ctty;
use crate::fs::file::exit_files;
use crate::kernel::fork::mm_release;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::{current, schedule, set_current_state, wake_up_process};
use crate::kernel::sched::gate;
use crate::kernel::sched::wait::sleep_interruptible;
use crate::kernel::signal::{do_notify_parent, kill_pgrp_in};
use crate::kernel::task::{Pid, Task, TaskState};
use crate::pr_info;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::mm::layout::THREAD_SIZE;
use foundation::mm::user_pt::activate_kernel_table;
use foundation::uaccess::{UserPtr, put_user_i32};
use klib::process::{Also, INIT_PID, WaitError, WaitFor, Waited, exit_status};
use klib::signal::{ERESTARTSYS, SigFields, SigInfo};
use klib::uapi::errno::{ECHILD, EFAULT, EINVAL, ESRCH};
use klib::uapi::signal::{SI_KERNEL, SIGCONT, SIGHUP};
use klib::uapi::wait::{WCONTINUED, WNOHANG, WUNTRACED};

/// `exit(error_code)` (`kernel/exit.c:1094-1097`): only the low 8 bits of
/// the code are kept, as `do_exit((error_code & 0xff) << 8)` keeps them.
/// Each process has one thread, so `exit_group` does the same.
pub fn sys_exit(code: i32) -> ! {
    do_exit(exit_status(code))
}

/// The fewest unused stack bytes any task has left at its exit (Linux
/// `lowest_to_date`). A plain load and store, where Linux takes a lock: if
/// two CPUs are here at once, a depth is printed that is not the greatest
/// any more, or the greatest is printed again later. Nothing else uses it.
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
/// runs again. If its parent does not want to wait for it, it leaves the
/// process tree at once.
///
/// # Panics
///
/// For `init` (PID 1), with Linux's message.
pub fn do_exit(status: u32) -> ! {
    let pid = current().pid;
    if pid == INIT_PID {
        panic!("Attempted to kill init! exitcode=0x{status:08x}");
    }
    // `exit_mm` (`exit.c:974`): the address space goes first. This CPU stops
    // using its table before this task gives up its share. After a `vfork` the
    // other process still has the space: it may unmap a page and then come to
    // this CPU, or free the whole table (M7 plan, Task 11).
    let mm = current().mm.lock().take();
    activate_kernel_table();
    if cfg!(feature = "test-smp-gate") {
        gate::exit_unloaded();
    }
    drop(mm);
    // In Linux the arguments go with the memory.
    let cmdline = core::mem::take(&mut *current().cmdline.lock());
    drop(cmdline);
    // A `vfork` parent has its memory for itself again.
    mm_release(&current());
    if cfg!(feature = "test-smp-gate") {
        gate::exit_released();
    }
    // Before the parent hears of the exit (`exit.c:981`): the fds must not
    // stay open for as long as the task is a zombie.
    exit_files(&current());
    // `exit_fs` (`exit.c:982`).
    let cwd = current().cwd.lock().take();
    drop(cwd);
    // The end of a session leader frees its terminal (`exit.c:984`).
    disassociate_ctty(pid);
    check_stack_usage();
    // Dropped here, after the `TASKLIST` guard.
    drop(exit_notify(pid, status));
    if cfg!(feature = "test-smp-gate") {
        gate::exit_ends();
    }
    // This takes the run-queue lock before it stores the state. So a wake-up
    // that has seen an older `Interruptible` has stored its `Running` by now,
    // and none can overwrite `Dead` (Linux: `set_special_state`,
    // `core.c:7297`).
    set_current_state(TaskState::Dead);
    // Nothing of this task is left on its stack. The tree holds its `Task`
    // until the parent reaps it; if it has left the tree, the run queue holds
    // the last count, which this last `schedule()` drops.
    schedule();
    panic!("do_exit: PID {pid} ran again after it died");
}

/// The process-tree part of an exit (`exit_notify`, `exit.c:748-789`): `pid`
/// becomes a zombie, its children go to `init`, and the new parents hear of
/// every zombie they have got. If the exit orphans a group with a stopped
/// member, nobody can continue it any more: the group gets `SIGHUP`, and then
/// `SIGCONT` (`kill_orphaned_pgrp`). Returns the tasks whose parent does not want
/// to wait for them: they are out of the tree, and the caller drops them
/// with no lock held.
///
/// All of it is under `TASKLIST`, as in Linux; a task's `signal` lock and the
/// run queue come after it in the lock order.
fn exit_notify(pid: Pid, status: u32) -> Vec<Arc<Task>> {
    let mut released = Vec::new();
    let mut tree = TASKLIST.lock();
    let notice = tree.exit(pid, status).unwrap_or_else(|e| panic!("do_exit: PID {pid}: {e:?}"));
    for &pgrp in &notice.orphaned {
        if tree.group(pgrp).any(|(_, t)| t.signal.lock().stopped().is_some()) {
            for signo in [SIGHUP, SIGCONT] {
                kill_pgrp_in(&mut tree, pgrp, SigInfo { signo, code: SI_KERNEL, fields: SigFields::None });
            }
        }
    }
    // The children that have ended already (`reparent_leader`,
    // `exit.c:685-707`), then the task itself.
    let orphans = notice.adopted.iter().filter_map(|&child| Some((INIT_PID, child, tree.zombie_status(child)?)));
    let ended: Vec<(Pid, Pid, u32)> = orphans.chain([(notice.parent, pid, status)]).collect();
    for (parent, child, status) in ended {
        // The idle task, PID 0, is not in the tree and waits for nobody.
        let Some(parent) = tree.get(parent).cloned() else { continue };
        if do_notify_parent(&parent, child, status) {
            released.extend(tree.reap_self(child));
        }
        // In any case: its `wait4` may now have to give `-ECHILD`.
        wake_up_process(&parent);
    }
    released
}

/// Waits for a child of the running task that `which` matches to exit,
/// reaps it, and returns its PID and wait status (Linux `kernel_wait` →
/// `do_wait`). `-ECHILD` if no child matches.
pub fn kernel_wait(which: WaitFor) -> Result<(Pid, u32), i64> {
    match do_wait(which, false, Also::default())? {
        Some(reaped) => Ok(reaped),
        None => panic!("kernel_wait: woke with no child reaped"),
    }
}

/// `do_wait`: reaps a child that `which` matches once one has exited, or
/// takes a report that `also` asks for: a child stopped, or goes on. Returns
/// the child's PID and wait status. With `nohang`, `Ok(None)` at once if there
/// is nothing yet; without, it sleeps until there is. `-ECHILD` if no child
/// matches; `-ERESTARTSYS` if a signal comes first. The children come before
/// the signal, so a child that has been reaped is always reported.
fn do_wait(which: WaitFor, nohang: bool, also: Also) -> Result<Option<(Pid, u32)>, i64> {
    let me = current().pid;
    loop {
        // Before the check, so that an exit or a stop after it still wakes us.
        set_current_state(TaskState::Interruptible);
        let waited = TASKLIST.lock().wait(me, which, also);
        match waited {
            Ok(Some(waited)) => {
                set_current_state(TaskState::Running);
                // `r` holds the child's `Task`; it goes here, after the
                // `TASKLIST` guard (dropped above).
                return Ok(Some(match waited {
                    Waited::Ended(r) => (r.pid, r.status),
                    Waited::Changed(pid, status) => (pid, status),
                }));
            }
            Err(WaitError::NoChild) => {
                set_current_state(TaskState::Running);
                return Err(-ECHILD);
            }
            Ok(None) if nohang => {
                set_current_state(TaskState::Running);
                return Ok(None);
            }
            Ok(None) => sleep_interruptible().map_err(|_| -ERESTARTSYS)?,
        }
    }
}

/// `wait4(pid, wstatus, options, rusage)` (`kernel_wait4`,
/// `exit.c:1857-1898`): `pid` is -1 (any child), a PID, 0 (a child in the
/// caller's process group) or minus the number of a group. `options` may hold
/// `WNOHANG`, `WUNTRACED` and `WCONTINUED`, and `rusage` is NULL; anything else
/// is `-EINVAL` (M4 plan, Decision 15). Returns the PID of the child that was
/// reaped, or that stopped or goes on, if the options ask for that; 0 with
/// `WNOHANG` while there is none. The status is written after the reap, outside
/// `TASKLIST`; if that write faults the call gives `-EFAULT`, and the child
/// stays reaped, as in Linux.
pub fn sys_wait4(pid: i32, wstatus: u64, options: i32, rusage: u64) -> i64 {
    if options & !(WNOHANG | WUNTRACED | WCONTINUED) != 0 {
        return -EINVAL;
    }
    // `-INT_MIN` is not defined.
    if pid == i32::MIN {
        return -ESRCH;
    }
    if rusage != 0 {
        return -EINVAL;
    }
    let which = match pid {
        -1 => WaitFor::Any,
        // The group that the caller is in now.
        0 => {
            let me = current().pid;
            WaitFor::Group(TASKLIST.lock().pgid(me).unwrap_or(0))
        }
        1.. => WaitFor::Pid(pid as Pid),
        _ => WaitFor::Group(pid.unsigned_abs()),
    };
    let also = Also { stopped: options & WUNTRACED != 0, continued: options & WCONTINUED != 0 };
    let (child, status) = match do_wait(which, options & WNOHANG != 0, also) {
        Ok(Some(reaped)) => reaped,
        Ok(None) => return 0,
        Err(e) => return e,
    };
    if wstatus != 0 && put_user_i32(UserPtr(wstatus), status as i32).is_err() {
        return -EFAULT;
    }
    i64::from(child)
}

/// `getpid()`.
pub fn sys_getpid() -> i64 {
    i64::from(current().pid)
}

/// `getppid()`: the parent in the process tree; 0 for PID 1, whose
/// parent is idle. An orphan's parent is `init`.
pub fn sys_getppid() -> i64 {
    let me = current().pid;
    i64::from(TASKLIST.lock().parent(me).unwrap_or(0))
}
