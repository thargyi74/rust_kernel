// SPDX-License-Identifier: GPL-2.0-only
//! The idle loop. Linux counterpart: `kernel/sched/idle.c` (`do_idle` at
//! `:278`, `cpu_startup_entry` at `:448`).

use super::core::{need_resched, schedule};
use foundation::irq::{local_irq_disable, local_irq_enable, wait_for_interrupt};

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
        if need_resched() {
            schedule();
        }
    }
}
