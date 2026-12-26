// SPDX-License-Identifier: GPL-2.0-only
//! The run queue and `schedule()`. Linux counterpart:
//! `kernel/sched/core.c` (`__schedule` at `:7111`, `wake_up_process` at
//! `:4568`, `wake_up_new_task` at `:4964`, `sched_tick` at `:5782`,
//! `sched_init` at `:8981`), with the fair class's pick from
//! `klib::sched::fair`.
//!
//! One run queue for each CPU, under its [`RQ`], always taken with
//! `lock_irqsave`, and never two of them at once. It holds the queued fair
//! tasks, the running task and the idle task. The idle task (PID 0, on CPU 0
//! the boot thread) is never queued: it runs only when the queue is
//! empty.
//!
//! The tick takes no lock (M4 plan, Decision 4): it only sets
//! [`NEED_RESCHED`] when two or more tasks are queued on its CPU.
//! `schedule()` charges the running task from a clock delta. A tick (4 ms)
//! is longer than a slice (0.7 ms), so every tick ends the slice; only where
//! the charge happens differs from Linux. A wake-up never preempts a fair task
//! (Decision 17): it sets `NEED_RESCHED` only when idle runs.

use crate::kernel::softirq;
use crate::kernel::task::{Task, TaskState};
use crate::time::sched_clock;
use alloc::format;
use alloc::sync::Arc;
use core::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Relaxed, SeqCst},
    fence,
};
use foundation::irq::{local_irq_restore, local_irq_save};
use foundation::mm::user_pt::activate_kernel_table;
use foundation::per_cpu;
use foundation::smp::{Ipi, PerCpu, online, send_ipi, this_cpu};
use foundation::sync::{SpinLock, locks_held};
use foundation::task::Thread;
use klib::cpumask::CpuMask;
use klib::sched::balance::{Load, select_cpu_new};
use klib::sched::fair::FairQueue;

struct RunQueue {
    /// Whose run queue this is.
    cpu: usize,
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
        t.set_cpu(self.cpu);
        self.fair.enqueue(t, se, initial);
        self.count();
    }

    /// Charges the running task for the time since `exec_start`
    /// (`update_curr`), if it is queued, and returns its index. Idle is
    /// never charged.
    fn charge_curr(&mut self) -> Option<usize> {
        let now = sched_clock();
        let delta = now.saturating_sub(self.exec_start);
        self.exec_start = now;
        let i = self.index_of(&self.curr)?;
        self.fair.update_curr(i, delta);
        Some(i)
    }

    /// Updates [`NR_QUEUED`].
    fn count(&self) {
        NR_QUEUED.of(self.cpu).store(self.fair.len() as u32, Relaxed);
    }

    /// A wake-up's preemption check (Decision 17): only idle gives way.
    fn resched_if_idle(&self) {
        if Arc::ptr_eq(&self.curr, &self.idle) {
            resched_cpu(self.cpu);
        }
    }
}

/// Each CPU's run queue; `None` until the CPU has one.
static RQ: PerCpu<SpinLock<Option<RunQueue>>> = per_cpu!(SpinLock::new(None));
/// How many tasks are queued on each CPU, for the tick, and for the choice of
/// a CPU for a new task. Written under that CPU's `RQ`; read without it.
/// Plain loads and stores.
static NR_QUEUED: PerCpu<AtomicU32> = per_cpu!(AtomicU32::new(0));
/// The task that a CPU runs should call `schedule()` soon (Linux
/// `TIF_NEED_RESCHED`). Plain loads and stores: that CPU sets it, with IRQs
/// masked, and any CPU that puts a task into its queue, under its `RQ`. Its
/// `schedule()` clears it under its `RQ`, before it looks at the queue: so
/// what it clears is never about a task that it does not see.
static NEED_RESCHED: PerCpu<AtomicBool> = per_cpu!(AtomicBool::new(false));

/// Runs `f` on this CPU's run queue, under its `RQ` with IRQs masked.
///
/// # Panics
///
/// Before [`sched_init`].
fn with_rq<R>(f: impl FnOnce(&mut RunQueue) -> R) -> R {
    // The task cannot change its CPU between the two: only `schedule()`
    // moves it.
    with_rq_of(this_cpu(), f)
}

/// Runs `f` on the run queue of `cpu`, under its `RQ` with IRQs masked.
///
/// # Panics
///
/// If that CPU has no run queue.
fn with_rq_of<R>(cpu: usize, f: impl FnOnce(&mut RunQueue) -> R) -> R {
    let mut guard = RQ.of(cpu).lock_irqsave();
    let Some(rq) = guard.as_mut() else {
        panic!("scheduler used on CPU {cpu} before sched_init");
    };
    f(rq)
}

/// Makes the boot thread this CPU's idle task and installs its run queue
/// (Linux `sched_init`, which calls `init_idle(current)`).
/// `foundation::task::init_idle` must have run.
///
/// # Panics
///
/// On a second call.
pub fn sched_init() {
    init_rq(this_cpu(), foundation::task::current());
}

/// Makes the idle task and the run queue of `cpu`, which has not started yet
/// (Linux `fork_idle`, `kernel/fork.c:2680`, and `init_idle`). Returns the
/// thread to start the CPU with, or `None` if no kernel stack is left.
///
/// # Panics
///
/// If the CPU has a run queue already.
pub fn init_idle_cpu(cpu: usize) -> Option<Arc<Thread>> {
    let thread = foundation::task::idle_thread()?;
    init_rq(cpu, thread.clone());
    Some(thread)
}

/// Installs the run queue of `cpu`, with `thread` as its idle task (PID 0,
/// `swapper/N`, `core.c:8374`).
fn init_rq(cpu: usize, thread: Arc<Thread>) {
    // Idle belongs to its CPU for good (`init_idle` → `cpumask_of(cpu)`).
    let idle = Arc::new(Task::new(0, thread, &format!("swapper/{cpu}"), CpuMask::of(cpu)));
    idle.set_cpu(cpu);
    let mut rq = RQ.of(cpu).lock_irqsave();
    if rq.is_some() {
        panic!("CPU {cpu} has a run queue already");
    }
    *rq = Some(RunQueue { cpu, fair: FairQueue::new(), curr: idle.clone(), idle, exec_start: sched_clock() });
}

/// The timer tick's part (`sched_tick`, from `tick_handle_periodic`): ask
/// for a reschedule when another task is waiting on this CPU. IRQ context:
/// no lock.
pub fn sched_tick() {
    if NR_QUEUED.this().load(Relaxed) > 1 {
        set_need_resched();
    }
}

/// Asks `cpu` to call `schedule()` soon (Linux `resched_curr`,
/// `core.c:1241`). Another CPU may sleep in its idle loop, so it also gets an
/// interrupt, after the flag: `send_ipi` has the barrier.
pub fn resched_cpu(cpu: usize) {
    NEED_RESCHED.of(cpu).store(true, Relaxed);
    if cpu != this_cpu() {
        send_ipi(cpu, Ipi::Reschedule);
    }
}

/// Asks the running task to call `schedule()` soon (Linux
/// `set_need_resched_current`). For interrupt handlers too: it takes no lock.
pub fn set_need_resched() {
    NEED_RESCHED.this().store(true, Relaxed);
}

/// Whether the running task should call `schedule()`.
pub fn need_resched() -> bool {
    NEED_RESCHED.this().load(Relaxed)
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
/// again, or at once if it is still the best pick. Before that it does what
/// interrupt handlers have left for later, so a task that this wakes can be
/// the one it picks.
///
/// No `SpinLock` may be held by the caller: the switch may run any task.
///
/// # Panics
///
/// If one is held, with Linux's message (`__schedule_bug`, from
/// `schedule_debug`): on several CPUs this would end in a deadlock without a
/// word.
pub fn schedule() {
    let held = locks_held();
    if held != 0 {
        let s = if held == 1 { "" } else { "s" };
        panic!("BUG: scheduling while atomic: {held} spinlock{s} held");
    }
    let flags = local_irq_save();
    softirq::run_pending();
    let mut guard = RQ.this().lock_irqsave();
    let Some(rq) = guard.as_mut() else {
        panic!("schedule before sched_init");
    };
    NEED_RESCHED.this().store(false, Relaxed);
    if let Some(i) = rq.charge_curr()
        && rq.curr.state() != TaskState::Running
    {
        let (t, se) = rq.fair.dequeue(i);
        t.put_se(se);
        rq.count();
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
    // `RQ` guard is gone: the order is the `mm` slot, the space, then the
    // loaded table.
    let mm = next_task.mm.lock().clone();
    match &mm {
        Some(mm) => mm.lock().activate(),
        None => activate_kernel_table(),
    }
    // The task's own slot keeps the space alive.
    drop(mm);
    drop(next_task);
    foundation::task::switch_to(thread);
    local_irq_restore(flags);
}

/// `sched_yield()` (`do_sched_yield`, `syscalls.c:1335-1363`, and
/// `yield_task_fair`, `fair.c:10377-10414`): under `RQ`, charge the
/// running task and, if it is eligible, end its slice with a new deadline;
/// then `schedule()`. Always 0.
pub fn sys_sched_yield() -> i64 {
    with_rq(|rq| {
        if let Some(i) = rq.charge_curr() {
            rq.fair.yield_entity(i);
        }
    });
    schedule();
    0
}

/// How many tasks each CPU has. Read without a lock, so it is a hint.
fn loads() -> Load {
    core::array::from_fn(|cpu| NR_QUEUED.of(cpu).load(Relaxed))
}

/// Queues a new task, with half a slice so it starts soon (Linux
/// `wake_up_new_task`), on the emptiest of the online CPUs that it may use
/// (`select_task_rq`). It has never run, so no CPU is still saving its
/// registers.
///
/// # Panics
///
/// If it may use no online CPU.
pub fn wake_up_new_task(t: Arc<Task>) {
    let cpu = select_cpu_new(this_cpu(), t.allowed().and(online()), &loads());
    with_rq_of(cpu, |rq| {
        rq.enqueue(t, true);
        rq.resched_if_idle();
    })
}

/// Wakes `t` if it is `Interruptible` (Linux `wake_up_process`): it
/// becomes `Running` and, unless it never left the queue, is queued again
/// with its lag. Returns whether it was asleep.
pub fn wake_up_process(t: &Arc<Task>) -> bool {
    // The caller has made a condition true. Before this looks at the state:
    // see `Task::set_state_mb` (`smp_mb__after_spinlock` in Linux).
    fence(SeqCst);
    // It moves, so it is awake already.
    let Some(cpu) = t.cpu() else { return false };
    with_rq_of(cpu, |rq| {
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

/// Sets the running task's state (Linux `set_current_state`), with the full
/// barrier of [`Task::set_state_mb`]. Set `Interruptible` before checking
/// the condition to sleep on, so that a wake-up in between is not lost. It
/// takes the run-queue lock for a moment.
pub fn set_current_state(s: TaskState) {
    current().set_state_mb(s);
}

/// The running task.
pub fn current() -> Arc<Task> {
    with_rq(|rq| rq.curr.clone())
}

/// The running task, or `None` before [`sched_init`].
pub fn try_current() -> Option<Arc<Task>> {
    RQ.this().lock_irqsave().as_ref().map(|rq| rq.curr.clone())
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
