// SPDX-License-Identifier: GPL-2.0-only
//! Making a new process. Linux counterpart: `kernel_clone`
//! (`kernel/fork.c:2727-2825`) and `clone` (`:2891-2894`), with
//! `copy_mm` → `dup_mm` copying every present user page (M4 plan,
//! answer 3: no copy-on-write), and `vfork`, whose child shares the memory
//! while the parent sleeps (`:1432-1509`, `:2818-2821`).

use crate::fs::file::dup_fd;
use crate::kernel::pid::{TASKLIST, alloc_pid};
use crate::kernel::sched::core::{current, schedule, set_current_state, wake_up_new_task, wake_up_process};
use crate::kernel::sched::gate;
use crate::kernel::signal::fatal_signal_pending;
use crate::kernel::task::{Pid, Task, TaskState};
use crate::mm::mmap::{SharedMm, current_mm, user_pages_available};
#[cfg(feature = "test-smp-reserve")]
use crate::mm::reserve_test;
use alloc::sync::Arc;
use foundation::sync::SpinLock;
use klib::mm::addr::PAGE_SIZE;
use klib::mm::layout::THREAD_SIZE;
use klib::signal::ERESTARTNOINTR;
use klib::uapi::errno::{EINVAL, ENOMEM};
use klib::uapi::sched::{CLONE_VFORK, CLONE_VM};
use klib::uapi::signal::SIGCHLD;

/// The flags of `fork`.
const FORK: u64 = SIGCHLD as u64;
/// The flags of `vfork`, and of musl's `posix_spawn`.
const VFORK: u64 = CLONE_VM | CLONE_VFORK | FORK;
/// The pages of an `Arc<Task>`, with its two counts. It is larger than every
/// slab class, so the heap takes whole pages, a power of two of them.
const TASK_PAGES: usize = (size_of::<Task>() + 2 * size_of::<usize>()).div_ceil(PAGE_SIZE as usize).next_power_of_two();
/// The pages that every child takes from the kernel: its stack, its `Task`,
/// and one for the small objects in the heap. A zombie keeps them until it is
/// reaped.
const CHILD_PAGES: usize = (THREAD_SIZE / PAGE_SIZE) as usize + TASK_PAGES + 1;

/// `clone(flags, newsp, ...)`, which is only `fork` (`flags` is `SIGCHLD`,
/// and `newsp` 0) or `vfork` (`flags` is [`VFORK`]); anything else is
/// `-EINVAL`. The child gets a new PID, a copy of the caller's user
/// registers and fd table, and the caller's name, arguments, working
/// directory and `umask`; it returns 0 from the call, and the caller gets the
/// child's PID. `-ENOMEM` if kernel stacks run out, or if only the kernel's
/// memory reserve is left; then nothing of the child is left but its unused PID.
/// The same is true if a signal comes meanwhile that the caller does not block,
/// but then the call starts again after it.
///
/// `fork` copies the address space. `vfork` shares it, puts the child's
/// stack at `newsp` (if it is not 0), and returns in the parent only once
/// the child has a new program or has ended, or once a signal has killed the
/// parent.
pub fn sys_clone(flags: u64, newsp: u64) -> i64 {
    let vfork = flags == VFORK;
    if !vfork && (flags != FORK || newsp != 0) {
        return -EINVAL;
    }
    // For `vfork` too, which copies no page: otherwise a program could use up
    // the reserve with children that it never reaps.
    if !user_pages_available(CHILD_PAGES) {
        return -ENOMEM;
    }
    let me = current();
    me.signal.lock().fork_starts();
    let pid = alloc_pid();
    let mm = if vfork {
        current_mm()
    } else {
        match current_mm().map(|mm| dup_mm(&mm)).transpose() {
            Ok(mm) => mm,
            Err(e) => return e,
        }
    };
    let newsp = (newsp != 0).then_some(newsp);
    let Some(thread) = foundation::task::fork_thread(newsp) else { return -ENOMEM };
    let child = Arc::new(Task::new(pid, thread, "", me.allowed()));
    child.set_comm(me.comm().as_bytes());
    let cmdline = me.cmdline.lock().clone();
    *child.cmdline.lock() = cmdline;
    *child.mm.lock() = mm;
    // `copy_files` (`fork.c:1669`).
    let files = dup_fd(&me);
    *child.files.lock() = files;
    // `copy_fs` (`fork.c:1627`): a copy for `vfork` too.
    let cwd = me.cwd.lock().clone();
    *child.cwd.lock() = cwd;
    child.set_umask(me.umask());
    // `copy_sighand` (`fork.c:1699`): a copy for `vfork` too.
    let signal = me.signal.lock().fork_copy();
    *child.signal.lock() = signal;
    if vfork {
        *child.vfork_parent.lock() = Some(Arc::downgrade(&me));
    }
    if !add_to_tree(pid, &me, &child) {
        return -ERESTARTNOINTR;
    }
    drop(me);
    if cfg!(feature = "test-smp-gate") && vfork {
        gate::vfork_starts(&child);
    }
    wake_up_new_task(child.clone());
    if vfork {
        if cfg!(feature = "test-smp-gate") {
            gate::vfork_started();
        }
        wait_for_vfork_done(&child);
        if cfg!(feature = "test-smp-gate") {
            gate::vfork_ends();
        }
    }
    i64::from(pid)
}

/// Puts `child` into the process tree, under the caller `me`. A signal to the
/// whole process group may have come during the `fork`, from another CPU, and
/// has not found the child, which would live on after a Ctrl-C. Such a signal
/// goes out under `TASKLIST` too, so it comes before this look, or finds the
/// child.
///
/// If the caller blocks it, as musl does in every `fork`, the child gets it from
/// here, and has it blocked too. If any other signal waits, nothing is done:
/// the caller gets that first, and calls `fork` again. (Linux ends only a
/// `fork` whose caller must die, `kernel/fork.c:2505-2509`, and gives the child
/// all other signals of the group, `:2122-2139` and `:2539`.)
fn add_to_tree(pid: Pid, me: &Task, child: &Arc<Task>) -> bool {
    let mut tree = TASKLIST.lock();
    let missed = {
        let signal = me.signal.lock();
        if signal.pending() {
            return false;
        }
        signal.missed_by_child()
    };
    child.signal.lock().receive_missed(missed);
    if let Err(e) = tree.insert(pid, me.pid, child.clone()) {
        panic!("clone: PID {pid} under {}: {e:?}", me.pid);
    }
    true
}

/// A copy of the caller's address space `mm` (`dup_mm`, `kernel/fork.c:1527`).
/// `-ENOMEM` at once if it would not leave the kernel's reserve, and also if
/// another CPU takes the pages meanwhile.
fn dup_mm(mm: &SharedMm) -> Result<SharedMm, i64> {
    // Its size cannot change before the copy: only this task uses it now.
    let pages = mm.lock().copy_pages();
    if !user_pages_available(pages) {
        return Err(-ENOMEM);
    }
    #[cfg(feature = "test-smp-reserve")]
    reserve_test::before_copy(mm);
    // Under the space's lock: the copy reads every page through the linear
    // map and makes no user copy.
    let copy = mm.lock().duplicate();
    #[cfg(feature = "test-smp-reserve")]
    reserve_test::after_copy();
    copy.map(|copy| Arc::new(SpinLock::new(copy)))
}

/// Sleeps until `child` has called [`mm_release`] (`fork.c:1445-1463`).
/// Other wake-ups, such as another child's exit or a signal with a handler,
/// only check again. A signal that will kill this task ends the wait at once
/// (`TASK_KILLABLE`): it takes the link, so that nobody wakes a task that is
/// gone. The memory lives as long as the child uses it.
fn wait_for_vfork_done(child: &Task) {
    loop {
        // Before the check, so that a release after it still wakes us.
        set_current_state(TaskState::Interruptible);
        if child.vfork_parent.lock().is_none() {
            set_current_state(TaskState::Running);
            return;
        }
        if fatal_signal_pending() {
            set_current_state(TaskState::Running);
            child.vfork_parent.lock().take();
            return;
        }
        schedule();
    }
}

/// `t`, the running task, does not use its old address space any more: if
/// that was its `vfork` parent's, the parent goes on (`mm_release` and
/// `complete_vfork_done`, `fork.c:1432-1509`). Called only by `exec_file`,
/// once the new space is in place, and by `do_exit`, once there is none.
pub fn mm_release(t: &Task) {
    let parent = t.vfork_parent.lock().take();
    if let Some(parent) = parent.and_then(|p| p.upgrade()) {
        wake_up_process(&parent);
    }
}
