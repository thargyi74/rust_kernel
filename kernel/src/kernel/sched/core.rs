// SPDX-License-Identifier: GPL-2.0-only
//! The run queue and `schedule()`. Linux counterpart:
//! `kernel/sched/core.c` (`__schedule` at `:7111`, `wake_up_process` at
//! `:4568`, `wake_up_new_task` at `:4964`, `sched_tick` at `:5782`,
//! `sched_init` at `:8981`), with the fair class's pick from
//! `klib::sched::fair`.
//!
//! One run queue, under [`RQ`], always taken with `lock_irqsave`. It holds
//! the queued fair tasks, the running task and the idle task. The idle
//! task (PID 0, the boot thread) is never queued: it runs only when the
//! queue is empty.
//!
//! The tick takes no lock (M4 plan, Decision 4): it only sets
//! [`NEED_RESCHED`] when two or more tasks are queued. `schedule()` charges
//! the running task from a clock delta. A tick (4 ms) is longer than a
//! slice (0.7 ms), so every tick ends the slice; only where the charge
//! happens differs from Linux. A wake-up never preempts a fair task
//! (Decision 17): it sets `NEED_RESCHED` only when idle runs.

use crate::kernel::task::{Task, TaskState};
use crate::time::sched_clock;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use foundation::irq::{local_irq_restore, local_irq_save};
use foundation::mm::user_pt::activate_kernel_table;
use foundation::sync::SpinLock;
use klib::sched::fair::FairQueue;

struct RunQueue {
    fair: FairQueue<Arc<Task>>,
    /// The running task: queued in `fair`, or `idle`.
    curr: Arc<Task>,
    idle: Arc<Task>,
    /// `sched_clock()` when `curr` was last charged or started.
    exec_start: u64,
}

impl RunQueue {
    fn index_of(&self, t: &Arc<Task>) -> Option<usize> {
        self.fair.position(|q| Arc::ptr_eq(q, t))
    }

    /// Queues `t` with the entity it kept while it was out.
    fn enqueue(&mut self, t: Arc<Task>, initial: bool) {
        let Some(se) = t.take_se() else {
            panic!("enqueue of PID {}, which is already queued", t.pid);
        };
        self.fair.enqueue(t, se, initial);
        self.count();
    }

    /// Updates [`NR_QUEUED`].
    fn count(&self) {
        NR_QUEUED.store(self.fair.len() as u32, Relaxed);
    }

    /// A wake-up's preemption check (Decision 17): only idle gives way.
    fn resched_if_idle(&self) {
        if Arc::ptr_eq(&self.curr, &self.idle) {
            NEED_RESCHED.store(true, Relaxed);
        }
    }
}

static RQ: SpinLock<Option<RunQueue>> = SpinLock::new(None);
/// How many tasks are queued, for the tick. Written under `RQ`; read
/// without it. Plain loads and stores.
static NR_QUEUED: AtomicU32 = AtomicU32::new(0);
/// The running task should call `schedule()` soon (Linux
/// `TIF_NEED_RESCHED`). Plain loads and stores: the tick and the wake-ups
/// set it, `schedule()` clears it, all with IRQs masked.
static NEED_RESCHED: AtomicBool = AtomicBool::new(false);

/// Runs `f` on the run queue, under `RQ` with IRQs masked.
///
/// # Panics
///
/// Before [`sched_init`].
fn with_rq<R>(f: impl FnOnce(&mut RunQueue) -> R) -> R {
    let mut guard = RQ.lock_irqsave();
    let Some(rq) = guard.as_mut() else {
        panic!("scheduler used before sched_init");
    };
    f(rq)
}

/// Makes the boot thread the idle task (PID 0, `swapper`) and installs
/// the run queue (Linux `sched_init`, which calls `init_idle(current)`).
/// `foundation::task::init_idle` must have run.
///
/// # Panics
///
/// On a second call.
pub fn sched_init() {
    let idle = Arc::new(Task::new(0, foundation::task::current(), "swapper"));
    let mut rq = RQ.lock_irqsave();
    if rq.is_some() {
        panic!("sched_init called twice");
    }
    *rq = Some(RunQueue { fair: FairQueue::new(), curr: idle.clone(), idle, exec_start: sched_clock() });
}

/// The timer tick's part (`sched_tick`, from `tick_handle_periodic`): ask
/// for a reschedule when another task is waiting. IRQ context: no lock.
pub fn sched_tick() {
    if NR_QUEUED.load(Relaxed) > 1 {
        NEED_RESCHED.store(true, Relaxed);
    }
}

/// Whether the running task should call `schedule()`.
pub fn need_resched() -> bool {
    NEED_RESCHED.load(Relaxed)
}

/// Calls `schedule()` if a reschedule is due (Linux `cond_resched`).
pub fn cond_resched() {
    if need_resched() {
        schedule();
    }
}

/// Picks the next task and switches to it (Linux `__schedule`,
/// `core.c:7111-7292`). The running task is charged first; if it is no
/// longer `Running`, it leaves the queue. Returns when this task runs
/// again, or at once if it is still the best pick.
///
/// No `SpinLock` may be held by the caller: the switch may run any task.
pub fn schedule() {
    let flags = local_irq_save();
    let mut guard = RQ.lock_irqsave();
    let Some(rq) = guard.as_mut() else {
        panic!("schedule before sched_init");
    };
    NEED_RESCHED.store(false, Relaxed);
    let now = sched_clock();
    let delta = now.saturating_sub(rq.exec_start);
    rq.exec_start = now;
    if let Some(i) = rq.index_of(&rq.curr) {
        rq.fair.update_curr(i, delta);
        if rq.curr.state() != TaskState::Running {
            let (t, se) = rq.fair.dequeue(i);
            t.put_se(se);
            rq.count();
        }
    }
    let next = match rq.fair.pick().and_then(|i| rq.fair.get(i)) {
        Some((t, _)) => t.clone(),
        None => rq.idle.clone(),
    };
    if Arc::ptr_eq(&next, &rq.curr) {
        drop(guard);
        local_irq_restore(flags);
        return;
    }
    let thread = next.thread.clone();
    let next_task = next.clone();
    let prev = core::mem::replace(&mut rq.curr, next);
    drop(guard);
    // No `Arc` may stay on this stack across the switch: a task that never
    // runs again would keep it for good. `foundation` keeps this thread
    // alive until the next one has switched away from it.
    drop(prev);
    // The next task's address space, or the kernel's own low table for a
    // kernel thread (`context_switch` → `switch_mm_irqs_off`), after the
    // `RQ` guard is gone: the order is `mm`, then the loaded table.
    match next_task.mm.lock().as_ref() {
        Some(mm) => mm.activate(),
        None => activate_kernel_table(),
    }
    drop(next_task);
    foundation::task::switch_to(thread);
    local_irq_restore(flags);
}

/// Queues a new task, with half a slice so it starts soon (Linux
/// `wake_up_new_task`).
pub fn wake_up_new_task(t: Arc<Task>) {
    with_rq(|rq| {
        rq.enqueue(t, true);
        rq.resched_if_idle();
    })
}

/// Wakes `t` if it is `Interruptible` (Linux `wake_up_process`): it
/// becomes `Running` and, unless it never left the queue, is queued again
/// with its lag. Returns whether it was asleep.
pub fn wake_up_process(t: &Arc<Task>) -> bool {
    with_rq(|rq| {
        if t.state() != TaskState::Interruptible {
            return false;
        }
        t.set_state(TaskState::Running);
        if rq.index_of(t).is_none() {
            rq.enqueue(t.clone(), false);
        }
        rq.resched_if_idle();
        true
    })
}

/// Sets the running task's state (Linux `set_current_state`). Set
/// `Interruptible` before checking the condition to sleep on, so that a
/// wake-up in between is not lost.
pub fn set_current_state(s: TaskState) {
    current().set_state(s);
}

/// The running task.
pub fn current() -> Arc<Task> {
    with_rq(|rq| rq.curr.clone())
}

/// The running task, or `None` before [`sched_init`].
pub fn try_current() -> Option<Arc<Task>> {
    RQ.lock_irqsave().as_ref().map(|rq| rq.curr.clone())
}

/// The running task's run time so far, in nanoseconds, the part since its
/// last charge included (Linux `task_sched_runtime`).
pub fn current_runtime_ns() -> u64 {
    with_rq(|rq| {
        let pending = sched_clock().saturating_sub(rq.exec_start);
        let charged = match rq.index_of(&rq.curr) {
            Some(i) => rq.fair.get(i).map_or(0, |(_, se)| se.sum_exec_runtime),
            None => rq.curr.se_runtime().unwrap_or(0),
        };
        charged + pending
    })
}
