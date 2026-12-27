// SPDX-License-Identifier: GPL-2.0-only
//! The idle loop. Linux counterpart: `kernel/sched/idle.c` (`do_idle` at
//! `:278`, `cpu_startup_entry` at `:448`).

use super::core::{is_idle, loads, moves_left, need_resched, schedule};
use crate::kernel::smp::Deadline;
use core::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use foundation::irq::{local_irq_disable, local_irq_enable, wait_for_interrupt};
use foundation::per_cpu;
use foundation::smp::{NR_CPUS, PerCpu, online, this_cpu};

/// How often each CPU's idle loop went round: it slept, an interrupt woke
/// it, and the handler ran. Only that CPU's idle task writes it, with
/// `Release`: who sees a new number also sees all that this CPU did before.
static IDLE_LOOPS: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

/// How often the idle loop of `cpu` went round. While the CPU has nothing to
/// do, that is at least once for each tick.
pub fn idle_loops(cpu: usize) -> u64 {
    IDLE_LOOPS.of(cpu).load(Acquire)
}

/// How long [`wait_all_idle`] waits.
const IDLE_LIMIT_MS: u64 = 5000;

/// Waits until every other online CPU has nothing to do and has let go of its
/// last task: a task that has been reaped may still be on its way out, and its
/// stack goes only after the switch away from it. For the self-tests, before
/// they count what is alive. The caller has ended all that it started.
///
/// # Panics
///
/// If a CPU stays busy.
pub fn wait_all_idle() {
    let others = online().without(this_cpu());
    let limit = Deadline::after_ms(IDLE_LIMIT_MS);
    let mut seen = [0; NR_CPUS];
    for cpu in others.iter() {
        if !limit.wait_until(|| is_idle(cpu)) {
            still_busy(cpu);
        }
        seen[cpu] = idle_loops(cpu);
    }
    for cpu in others.iter() {
        // The idle task runs by then, so the switch to it is over.
        if !limit.wait_until(|| idle_loops(cpu) > seen[cpu]) || !is_idle(cpu) || moves_left() != 0 {
            still_busy(cpu);
        }
    }
}

fn still_busy(cpu: usize) -> ! {
    let (loads, loops, moves) = (loads(), idle_loops(cpu), moves_left());
    panic!("CPU {cpu} does not come to rest: loads {loads:?}, {loops} idle loops, {moves} moves left");
}

/// The idle task's loop, forever: sleep in `wfi` until something needs
/// the CPU, then `schedule()`. IRQs are masked from the check to the
/// `wfi`, so a wake-up in between still wakes the `wfi`.
pub fn cpu_startup_entry() -> ! {
    loop {
        local_irq_disable();
        if !need_resched() {
            wait_for_interrupt();
        }
        local_irq_enable();
        let loops = IDLE_LOOPS.this();
        loops.store(loops.load(Relaxed) + 1, Release);
        if need_resched() {
            schedule();
        }
    }
}
