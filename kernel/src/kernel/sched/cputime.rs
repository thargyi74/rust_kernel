// SPDX-License-Identifier: GPL-2.0-only
//! The time that each CPU and each task has used. Linux counterpart:
//! `kernel/sched/cputime.c` (`account_process_tick` at `:688`,
//! `task_cputime_adjusted` at `:811`). How the ticks split a run time is in
//! `klib::sched::cputime`.
//!
//! The tick takes no lock, so it does not write to the task that it finds. It
//! counts for its CPU, and `schedule()` gives the count to the task that leaves.

use super::core::usage;
use crate::kernel::task::Task;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use foundation::irq::interrupted_user;
use foundation::per_cpu;
use foundation::smp::PerCpu;
use klib::sched::cputime::{CpuTime, adjust};

/// The counters of one CPU. That CPU alone writes them, with interrupts masked:
/// the tick, and `schedule()` under the lock of its run queue. So plain loads
/// and stores are enough.
struct Counters {
    /// Ticks since the boot: in user mode, in the kernel, and without a task
    /// (Linux `kernel_cpustat`).
    user: AtomicU64,
    system: AtomicU64,
    idle: AtomicU64,
    /// The part of `user` and `system` that belongs to the task that runs now.
    task_user: AtomicU64,
    task_system: AtomicU64,
    /// Whether a task runs, and not the idle one.
    busy: AtomicBool,
    /// How often the CPU has changed its task (Linux `rq->nr_switches`).
    switches: AtomicU64,
}

impl Counters {
    const fn new() -> Counters {
        Counters {
            user: AtomicU64::new(0),
            system: AtomicU64::new(0),
            idle: AtomicU64::new(0),
            task_user: AtomicU64::new(0),
            task_system: AtomicU64::new(0),
            busy: AtomicBool::new(false),
            switches: AtomicU64::new(0),
        }
    }
}

static COUNTERS: PerCpu<Counters> = per_cpu!(Counters::new());

/// Adds to a counter that only this CPU writes.
fn add(counter: &AtomicU64, more: u64) {
    counter.store(counter.load(Relaxed) + more, Relaxed);
}

/// The tick's part (`account_process_tick`, from `update_process_times`):
/// `ticks` ticks went to where the interrupt has found this CPU. Interrupt
/// context: no lock.
pub fn account_process_tick(ticks: u64) {
    let cpu = COUNTERS.this();
    if !cpu.busy.load(Relaxed) {
        add(&cpu.idle, ticks);
    } else if interrupted_user() {
        add(&cpu.user, ticks);
        add(&cpu.task_user, ticks);
    } else {
        add(&cpu.system, ticks);
        add(&cpu.task_system, ticks);
    }
}

/// `cpu`, which calls this, goes from `prev` to another task, or with `idle` to
/// its idle one: `prev` gets its ticks. Under the lock of the CPU's run queue.
pub fn task_switched(cpu: usize, prev: &Task, idle: bool) {
    let counters = COUNTERS.of(cpu);
    // For the idle task both are 0.
    let (user, system) = task_ticks(cpu);
    prev.add_ticks(user, system);
    counters.task_user.store(0, Relaxed);
    counters.task_system.store(0, Relaxed);
    counters.busy.store(!idle, Relaxed);
    add(&counters.switches, 1);
}

/// The ticks in user mode and in the kernel that the task on `cpu` has not got
/// yet. Under the lock of the CPU's run queue, so it stays the same task.
pub fn task_ticks(cpu: usize) -> (u64, u64) {
    let counters = COUNTERS.of(cpu);
    (counters.task_user.load(Relaxed), counters.task_system.load(Relaxed))
}

/// Where a CPU has been since the boot, in ticks.
#[derive(Debug, Clone, Copy)]
pub struct CpuTicks {
    pub user: u64,
    pub system: u64,
    pub idle: u64,
}

/// The ticks of `cpu`. Another CPU may be counting: each number is right, but
/// they may be of two different moments.
pub fn cpu_ticks(cpu: usize) -> CpuTicks {
    let counters = COUNTERS.of(cpu);
    CpuTicks {
        user: counters.user.load(Relaxed),
        system: counters.system.load(Relaxed),
        idle: counters.idle.load(Relaxed),
    }
}

/// How often the CPUs have changed their task since the boot
/// (`nr_context_switches`, `core.c:5579`).
pub fn nr_switches() -> u64 {
    COUNTERS.iter().map(|counters| counters.switches.load(Relaxed)).sum()
}

/// The run time of `t` so far, in user mode and in the kernel
/// (`task_cputime_adjusted`). Neither part ever goes down. Call it with no run
/// queue locked.
pub fn task_cputime(t: &Arc<Task>) -> CpuTime {
    let used = usage(t);
    let mut last = t.cputime.lock();
    *last = adjust(used.user_ticks, used.system_ticks, used.runtime_ns, *last);
    *last
}
