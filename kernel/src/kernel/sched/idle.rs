// SPDX-License-Identifier: GPL-2.0-only
//! The idle loop. Linux counterpart: `kernel/sched/idle.c` (`do_idle` at
//! `:278`, `cpu_startup_entry` at `:448`).

use super::core::{need_resched, schedule};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use foundation::irq::{local_irq_disable, local_irq_enable, wait_for_interrupt};
use foundation::per_cpu;
use foundation::smp::PerCpu;

/// How often each CPU's idle loop went round: it slept, an interrupt woke
/// it, and the handler ran. Only that CPU's idle task writes it.
static IDLE_LOOPS: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

/// How often the idle loop of `cpu` went round. While the CPU has nothing to
/// do, that is at least once for each tick.
pub fn idle_loops(cpu: usize) -> u64 {
    IDLE_LOOPS.of(cpu).load(Relaxed)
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
        loops.store(loops.load(Relaxed) + 1, Relaxed);
        if need_resched() {
            schedule();
        }
    }
}
