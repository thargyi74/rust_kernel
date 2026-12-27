// SPDX-License-Identifier: GPL-2.0-only
//! The run queue and `schedule()`. Linux counterpart:
//! `kernel/sched/core.c` (`__schedule` at `:7111`, `try_to_wake_up` at
//! `:4274`, `wake_up_process` at `:4568`, `wake_up_new_task` at `:4964`,
//! `sched_tick` at `:5782`, `sched_init` at `:8981`), with the fair class's
//! pick from `klib::sched::fair`, and `sched_balance_newidle`
//! (`kernel/sched/fair.c:14856`).
//!
//! One run queue for each CPU, under its [`RQ`], always taken with
//! `lock_irqsave`, and never two of them at once. It holds the queued fair
//! tasks, the running task and the idle task. The idle task (PID 0, on CPU 0
//! the boot thread) is never queued: it runs only when the queue is
//! empty.
//!
//! The tick takes no lock (M4 plan, Decision 4): it only sets
//! [`NEED_RESCHED`], when two or more tasks are queued on its CPU, or when its
//! CPU is idle and a task waits on another one.
//! `schedule()` charges the running task from a clock delta. A tick (4 ms)
//! is longer than a slice (0.7 ms), so every tick ends the slice; only where
//! the charge happens differs from Linux. A wake-up never preempts a fair task
//! (Decision 17): it sets `NEED_RESCHED` only when idle runs.
//!
//! **A task that changes its CPU** (M7 plan, Decision 6). Three facts about it
//! are easy to mix up: whether it is runnable (`Task::state`), in whose queue
//! it belongs (`Task::cpu`), and whether a CPU still uses its stack and its
//! registers (`Thread::on_cpu`).
//! - Only the lock of the queue that `Task::cpu` names lets anyone queue it
//!   or take it out. A move is two steps, each under one lock: a
//!   [`Transfer`] takes it away from the one queue, and its owner puts it into
//!   the other. In between the task is runnable, but nobody else may queue it.
//! - While `on_cpu` is set, the task stays where it is. So a wake-up during
//!   the switch away from it queues it on the same CPU, which can only pick
//!   it after that switch.
//! - A running task moves itself: it leaves its queue in `schedule()`, and the
//!   task that runs next finishes the move ([`finish_switch`]).
//!
//! A CPU whose queue is empty takes a waiting task from the fullest one
//! ([`pull_task`]). Nothing moves tasks between two CPUs that are both busy
//! (study note 07, question 2, option A): with more tasks than CPUs, one CPU
//! can have more of them than another one for a long time.

use super::{cputime, gate, measure, smp_selftest};
use crate::kernel::softirq;
use crate::kernel::task::{Task, TaskState};
use crate::time::sched_clock;
use alloc::format;
use alloc::sync::Arc;
use core::hint::spin_loop;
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
use foundation::time::read_counter;
use klib::cpumask::CpuMask;
use klib::sched::balance::{Load, busiest, select_cpu_new, select_cpu_wake};
use klib::sched::fair::FairQueue;

/// For so many tasks each run queue has room from the start. A queue keeps the
/// largest size that it ever had, so without this one more task than ever
/// before would look like a leak to the leak self-test.
const RQ_ROOM: usize = 32;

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

/// A runnable task on its way to the queue of another CPU: it is in no queue,
/// and [`Task::cpu`] says that it moves. Who holds this must [`finish`] it, and
/// nobody else may queue the task.
///
/// [`finish`]: Transfer::finish
#[must_use]
struct Transfer {
    task: Arc<Task>,
    to: usize,
}

impl Transfer {
    /// Under the lock of the queue that `task` belongs to, after it has left
    /// it. Its entity, with the lag, is in the task.
    fn claim(task: Arc<Task>, to: usize) -> Transfer {
        task.set_moving();
        Transfer { task, to }
    }

    /// Queues the task on its new CPU. Call it with no run queue locked.
    ///
    /// # Panics
    ///
    /// If the task may not run there, or if a CPU still uses its registers.
    fn finish(self) {
        let Transfer { task, to } = self;
        with_rq_of(to, |rq| {
            if !task.allowed().contains(to) {
                panic!("BUG: PID {} moves to CPU {to}, but may run on CPUs {}", task.pid, task.allowed());
            }
            if task.thread.on_cpu() {
                panic!("BUG: PID {} moves to CPU {to}, but still runs on another one", task.pid);
            }
            rq.enqueue(task, false);
            rq.resched_if_idle();
        });
    }
}

/// What a task has used so far.
pub struct Usage {
    /// Ticks that found it in user mode, and in the kernel.
    pub user_ticks: u64,
    pub system_ticks: u64,
    /// Its exact run time in nanoseconds (`sum_exec_runtime`).
    pub runtime_ns: u64,
}

/// What [`RunQueue::try_to_wake_up`] has done.
enum WakeUp {
    /// Nothing: the task belongs to another queue by now.
    Elsewhere,
    /// Nothing: the task does not sleep.
    Awake,
    /// The task is runnable again, and in this queue.
    Queued,
    /// The task is runnable again, and must go to another CPU.
    Moves(Transfer),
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
        self.fair.enqueue(t.clone(), se, initial);
        self.count();
        // Last, with `Release`: who reads this number and then takes this
        // lock finds the task queued.
        t.set_cpu(self.cpu);
    }

    /// Takes the `i`-th task out. It keeps its entity, with the lag.
    fn dequeue(&mut self, i: usize) -> Arc<Task> {
        let (t, se) = self.fair.dequeue(i);
        t.put_se(se);
        self.count();
        t
    }

    /// The first half of `schedule()`: charges the running task, and takes it
    /// out of the queue if it is no longer `Running` (`put_prev_task`,
    /// `try_to_block_task`). With `new_mask` it gets that mask and leaves for
    /// another CPU, in the same step: a queue never holds a task that may not
    /// run there.
    ///
    /// # Panics
    ///
    /// If the idle task, or a task that wants to sleep, has a `new_mask`.
    fn put_prev(&mut self, new_mask: Option<CpuMask>) -> Option<Transfer> {
        let queued = self.charge_curr();
        let runs = self.curr.state() == TaskState::Running;
        if let Some(mask) = new_mask {
            let Some(i) = queued.filter(|_| runs) else {
                panic!("PID {} ({:?}) cannot leave CPU {}", self.curr.pid, self.curr.state(), self.cpu);
            };
            let t = self.dequeue(i);
            t.set_allowed(mask);
            let to = select_cpu_wake(self.cpu, mask.and(online()), &loads());
            return Some(Transfer::claim(t, to));
        }
        if let Some(i) = queued
            && !runs
        {
            self.dequeue(i);
        }
        None
    }

    /// The second half: picks the next task and makes it the running one
    /// (`pick_next_task`). Returns the task that ran and the one that runs
    /// next, or `None` if that is the same.
    fn pick_next(&mut self) -> Option<(Arc<Task>, Arc<Task>)> {
        // Before the look at the queue; see `NEED_RESCHED`.
        NEED_RESCHED.of(self.cpu).store(false, Relaxed);
        let next = match self.fair.pick().and_then(|i| self.fair.get(i)) {
            Some((t, _)) => t.clone(),
            None => self.idle.clone(),
        };
        if cfg!(feature = "measure") {
            measure::picked(&next);
        }
        if Arc::ptr_eq(&next, &self.curr) {
            return None;
        }
        let prev = core::mem::replace(&mut self.curr, next.clone());
        cputime::task_switched(self.cpu, &prev, Arc::ptr_eq(&next, &self.idle));
        Some((prev, next))
    }

    /// Wakes `t`, which belonged to this queue a moment ago, if it is
    /// `Interruptible`, or with `stopped_too` also if it is `Stopped` (the part
    /// of `try_to_wake_up` under a lock).
    fn try_to_wake_up(&mut self, t: &Arc<Task>, stopped_too: bool) -> WakeUp {
        if t.cpu() != Some(self.cpu) {
            return WakeUp::Elsewhere;
        }
        let wakes = match t.state() {
            TaskState::Interruptible => true,
            TaskState::Stopped => stopped_too,
            TaskState::Running | TaskState::Dead => false,
        };
        if !wakes {
            return WakeUp::Awake;
        }
        t.set_state(TaskState::Running);
        if self.index_of(t).is_some() {
            // It has not left the queue yet, so it is the running task, and
            // `schedule()` will find it `Running`.
            return WakeUp::Queued;
        }
        // While this CPU saves its registers, no other CPU may run it (Linux
        // waits for the end of that, `core.c:4414`). With `false` come the
        // saved registers.
        let to = if t.thread.on_cpu() {
            self.cpu
        } else {
            select_cpu_wake(self.cpu, t.allowed().and(online()), &loads())
        };
        if cfg!(feature = "measure") {
            measure::woken(t, to, loads()[to] == 0);
        }
        if to != self.cpu {
            return WakeUp::Moves(Transfer::claim(t.clone(), to));
        }
        self.enqueue(t.clone(), false);
        self.resched_if_idle();
        WakeUp::Queued
    }

    /// Gives a waiting task to the idle CPU `to`: the first one that may run
    /// there and whose registers are saved (`detach_one_task`). `None` if this
    /// CPU has only one task by now.
    fn give_away(&mut self, to: usize) -> Option<Transfer> {
        if self.fair.len() < 2 {
            return None;
        }
        // The lag of the task that leaves depends on what the running one has
        // used by now (`update_curr` in `dequeue_entity`).
        self.charge_curr();
        let i = self.fair.position(|t| {
            !Arc::ptr_eq(t, &self.curr) && !t.thread.on_cpu() && t.allowed().contains(to)
        })?;
        Some(Transfer::claim(self.dequeue(i), to))
    }

    /// For the self-tests, each time the lock is given back: every task in
    /// this queue belongs here, and may run here.
    fn check(&self) {
        for (t, _) in (0..self.fair.len()).filter_map(|i| self.fair.get(i)) {
            if t.cpu() != Some(self.cpu) || !t.allowed().contains(self.cpu) {
                let (cpu, mask) = (t.cpu(), t.allowed());
                panic!("BUG: PID {} is queued on CPU {}: it belongs to {cpu:?}, mask {mask}", t.pid, self.cpu);
            }
        }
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

    /// What `t` has used so far, or `None` if it does not belong to this queue,
    /// or is on its way into one.
    fn usage(&self, t: &Arc<Task>) -> Option<Usage> {
        if t.cpu() != Some(self.cpu) {
            return None;
        }
        let (user_ticks, system_ticks) = t.ticks();
        let mut used = Usage { user_ticks, system_ticks, runtime_ns: 0 };
        match self.index_of(t).and_then(|i| self.fair.get(i)) {
            Some((_, se)) => used.runtime_ns = se.sum_exec_runtime,
            // It sleeps, has ended or is new. If the running task is about to
            // leave, it has been charged, and gets its ticks in a moment.
            None => {
                used.runtime_ns = t.se_runtime()?;
                return Some(used);
            }
        }
        if Arc::ptr_eq(t, &self.curr) {
            let (user, system) = cputime::task_ticks(self.cpu);
            used.user_ticks += user;
            used.system_ticks += system;
            used.runtime_ns += sched_clock().saturating_sub(self.exec_start);
        }
        Some(used)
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
/// The task that has just left each CPU for another one, until its registers
/// are saved. Only that CPU uses it, with IRQs masked: `schedule()` fills it,
/// [`finish_switch`] empties it. A leaf lock.
static LEAVING: PerCpu<SpinLock<Option<Transfer>>> = per_cpu!(SpinLock::new(None));

/// Runs `f` on this CPU's run queue, under its `RQ` with IRQs masked.
///
/// # Panics
///
/// Before [`sched_init`].
fn with_rq<R>(f: impl FnOnce(&mut RunQueue) -> R) -> R {
    // The task cannot change its CPU between the two: a running task only
    // moves in `schedule()`.
    with_rq_of(this_cpu(), f)
}

/// Runs `f` on the run queue of `cpu`, under its `RQ` with IRQs masked.
///
/// # Panics
///
/// If that CPU has no run queue.
fn with_rq_of<R>(cpu: usize, f: impl FnOnce(&mut RunQueue) -> R) -> R {
    // No interrupt may come between the two looks at the counter.
    let measured = cfg!(feature = "measure").then(|| (local_irq_save(), read_counter()));
    let mut guard = RQ.of(cpu).lock_irqsave();
    if let Some((_, start)) = measured {
        measure::run_queue_locked(start);
    }
    let Some(rq) = guard.as_mut() else {
        panic!("scheduler used on CPU {cpu} before sched_init");
    };
    let r = f(rq);
    if cfg!(feature = "test-smp") {
        rq.check();
    }
    drop(guard);
    if let Some((flags, _)) = measured {
        local_irq_restore(flags);
    }
    r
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
    let fair = FairQueue::with_capacity(RQ_ROOM);
    let mut rq = RQ.of(cpu).lock_irqsave();
    if rq.is_some() {
        panic!("CPU {cpu} has a run queue already");
    }
    *rq = Some(RunQueue { cpu, fair, curr: idle.clone(), idle, exec_start: sched_clock() });
}

/// The timer tick's part (`sched_tick`, from `tick_handle_periodic`): ask
/// for a reschedule when another task is waiting on this CPU, or when this CPU
/// is idle and a task is waiting on another one. IRQ context: no lock.
pub fn sched_tick() {
    let wanted = match NR_QUEUED.this().load(Relaxed) {
        0 => busiest(this_cpu(), online(), &loads()).is_some(),
        1 => false,
        _ => true,
    };
    if wanted {
        set_need_resched();
    }
}

/// Takes a waiting task from the fullest CPU, for this one, which has nothing
/// to run (Linux `sched_balance_newidle`, `fair.c:14856`). If all that wait
/// there must stay there, it asks the next one. There may be none that can
/// come. Only `schedule()` calls it, with IRQs masked and no run queue locked.
fn pull_task() {
    let this = this_cpu();
    let mut others = online();
    while let Some(from) = busiest(this, others, &loads()) {
        let taken = with_rq_of(from, |rq| rq.give_away(this));
        if let Some(transfer) = taken {
            transfer.finish();
            return;
        }
        others = others.without(from);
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
/// longer `Running`, it leaves the queue. If that makes the queue empty, this
/// CPU looks for a task on the other ones. Returns when this task runs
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
    __schedule(None)
}

/// [`schedule`]; with `new_mask`, the running task gets this CPU mask and goes
/// to another CPU, because it may not stay on this one.
fn __schedule(new_mask: Option<CpuMask>) {
    let held = locks_held();
    if held != 0 {
        let s = if held == 1 { "" } else { "s" };
        panic!("BUG: scheduling while atomic: {held} spinlock{s} held");
    }
    let flags = local_irq_save();
    softirq::run_pending();
    if cfg!(feature = "measure") {
        measure::switch_starts();
    }
    let (leaving, empty) = with_rq(|rq| (rq.put_prev(new_mask), rq.fair.is_empty()));
    if empty {
        // The queue is free meanwhile. If the running task is woken now, it
        // comes back into this queue, because `on_cpu` is set, and may be the
        // one that is picked.
        pull_task();
    }
    let picked = with_rq(|rq| rq.pick_next());
    let Some((prev, next)) = picked else {
        local_irq_restore(flags);
        return;
    };
    if leaving.is_some() {
        // Its registers are still in use. `finish_switch` goes on with it.
        *LEAVING.this().lock() = leaving;
    }
    if cfg!(feature = "test-smp") {
        smp_selftest::in_switch(&prev, &next);
    }
    if cfg!(feature = "test-smp-gate") {
        gate::in_switch(&prev, &next);
    }
    // No `Arc` may stay on this stack across the switch: a task that never
    // runs again would keep it for good. `foundation` keeps this thread
    // alive until the next one has switched away from it.
    drop(prev);
    let thread = next.thread.clone();
    // The next task's address space, or the kernel's own low table for a
    // kernel thread (`context_switch` → `switch_mm_irqs_off`), after the
    // `RQ` guard is gone: the order is the `mm` slot, the space, then the
    // loaded table.
    let mm = next.mm.lock().clone();
    match &mm {
        Some(mm) => mm.lock().activate(),
        None => activate_kernel_table(),
    }
    // The task's own slot keeps the space alive.
    drop(mm);
    drop(next);
    foundation::task::switch_to(thread);
    // This may be another CPU than before.
    local_irq_restore(flags);
}

/// The end of every task switch (`KernelHooks::finish_switch`), on the stack
/// of the task that runs now, with IRQs masked: the registers of the one
/// before it are saved. If that one leaves this CPU, it can go on now.
pub fn finish_switch() {
    if cfg!(feature = "measure") {
        measure::switch_ends();
    }
    let leaving = LEAVING.this().lock().take();
    if let Some(transfer) = leaving {
        let (pid, to) = (transfer.task.pid, transfer.to);
        transfer.finish();
        if cfg!(feature = "test-smp-gate") {
            gate::moved(pid, to);
        }
    }
}

/// Gives the running task a new CPU mask (Linux `__set_cpus_allowed_ptr` for
/// `current`, `core.c:3207`). If this CPU is not in it, the task moves: one
/// switch away from it, and it comes back on a CPU of `mask`. No signal ends
/// that. Only the task itself may take a CPU out of its mask.
///
/// # Panics
///
/// If no CPU of `mask` is online, or on the idle task.
pub fn set_cpus_allowed_current(mask: CpuMask) {
    assert!(!mask.and(online()).is_empty(), "set_cpus_allowed_current: no CPU of {mask} is online");
    let stays = with_rq(|rq| {
        let stays = mask.contains(rq.cpu);
        if stays {
            rq.curr.set_allowed(mask);
        }
        stays
    });
    if !stays {
        __schedule(Some(mask));
    }
    let cpu = this_cpu();
    assert!(mask.contains(cpu), "BUG: a task that may run on CPUs {mask} came back on CPU {cpu}");
}

/// How many tasks are on their way from a running CPU to another one. For the
/// self-tests.
pub fn moves_left() -> usize {
    LEAVING.iter().filter(|leaving| leaving.lock_irqsave().is_some()).count()
}

/// Whether `cpu` has no task but its idle one. It takes the lock of the queue,
/// so a `true` comes after all that its last task did up to its last
/// `schedule()`. For the self-tests.
pub fn is_idle(cpu: usize) -> bool {
    with_rq_of(cpu, |rq| rq.fair.is_empty() && Arc::ptr_eq(&rq.curr, &rq.idle))
}

/// In how many places `t` is queued. For the self-tests: it takes the lock of
/// one queue after the other.
pub fn times_queued(t: &Arc<Task>) -> usize {
    let on = |rq: &mut RunQueue| {
        (0..rq.fair.len()).filter_map(|i| rq.fair.get(i)).filter(|(q, _)| Arc::ptr_eq(q, t)).count()
    };
    online().iter().map(|cpu| with_rq_of(cpu, on)).sum()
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

/// How many tasks each CPU has. Read without a lock, so it is a hint: a wrong
/// one costs time, and nothing else.
pub fn loads() -> Load {
    core::array::from_fn(|cpu| NR_QUEUED.of(cpu).load(Relaxed))
}

/// How many tasks run or are ready to run (`nr_running`, `core.c:5545`). For
/// interrupt handlers too: it takes no lock.
pub fn nr_running() -> u64 {
    loads().into_iter().map(u64::from).sum()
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

/// Wakes `t` if it is `Interruptible` (Linux `wake_up_process` →
/// `try_to_wake_up`): it becomes `Running` and, unless it never left the
/// queue, is queued again with its lag, on the CPU that
/// [`select_cpu_wake`] chooses. Returns whether it was asleep. A `Stopped`
/// task stays stopped.
pub fn wake_up_process(t: &Arc<Task>) -> bool {
    wake_up(t, false)
}

/// Wakes `t` if it is `Interruptible` or `Stopped` (Linux `wake_up_state` with
/// `__TASK_STOPPED`, `kernel/signal.c:910`): `SIGCONT` or `SIGKILL` has come.
/// The caller holds `TASKLIST`, under which a task stops, so it has either
/// stopped by now, or sees the signal before it does.
pub fn wake_up_stopped(t: &Arc<Task>) -> bool {
    wake_up(t, true)
}

fn wake_up(t: &Arc<Task>, stopped_too: bool) -> bool {
    // The caller has made a condition true. Before this looks at the task:
    // see `Task::set_state_mb` (`smp_mb__after_spinlock` in Linux). If the
    // sleeper has missed the condition, this now sees its last state, and
    // also the CPU where it ran then: no older `cpu`, and no old move.
    fence(SeqCst);
    loop {
        // It moves, so it is awake already, and its mover queues it.
        let Some(cpu) = t.cpu() else { return false };
        if cfg!(feature = "test-smp") {
            smp_selftest::in_wake(t);
        }
        match with_rq_of(cpu, |rq| rq.try_to_wake_up(t, stopped_too)) {
            WakeUp::Elsewhere => {}
            WakeUp::Awake => return false,
            WakeUp::Queued => return true,
            WakeUp::Moves(transfer) => {
                if cfg!(feature = "test-smp") {
                    smp_selftest::in_move(&transfer.task);
                }
                transfer.finish();
                return true;
            }
        }
    }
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

/// What `t` has used so far, the part since its last charge and its last switch
/// included (`task_sched_runtime`, `core.c:5694`). Call it with no run queue
/// locked.
pub fn usage(t: &Arc<Task>) -> Usage {
    loop {
        // While it moves to another CPU, its mover holds no lock that the caller
        // could wait for, and puts it into the other queue at once.
        if let Some(used) = t.cpu().and_then(|cpu| with_rq_of(cpu, |rq| rq.usage(t))) {
            return used;
        }
        spin_loop();
    }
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
