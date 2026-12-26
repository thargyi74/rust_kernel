// SPDX-License-Identifier: GPL-2.0-only
//! Work that an interrupt handler leaves for later, because it may take no
//! lock and wake nobody. Linux counterpart: `kernel/softirq.c`
//! (`raise_softirq` at `:813`, `handle_softirqs` at `:602`), much simpler:
//! `schedule()` does the work, and a handler asks for a `schedule()`. That
//! comes at the latest on the way back to user mode, or in the idle loop.

use crate::drivers::tty::tty_io::wake_ttyd;
use crate::kernel::sched::core::set_need_resched;
use crate::time::timer::run_timers;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use foundation::per_cpu;
use foundation::smp::PerCpu;

/// What can be left for later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Softirq {
    /// The time of a sleeping task has come.
    Timer,
    /// Keys have come in for the terminal's thread.
    Tty,
}

/// Every kind, in the order they run.
const ALL: [Softirq; 2] = [Softirq::Timer, Softirq::Tty];

/// Which kinds are waiting on each CPU (Linux `__softirq_pending`). Only
/// their own CPU uses them, with IRQs masked, so plain loads and stores are
/// enough.
static PENDING: PerCpu<[AtomicBool; ALL.len()]> = per_cpu!([const { AtomicBool::new(false) }; ALL.len()]);

/// Leaves `s` for the next `schedule()` on this CPU, and asks for one. For
/// interrupt handlers: it takes no lock.
pub fn raise(s: Softirq) {
    PENDING.this()[s as usize].store(true, Relaxed);
    set_need_resched();
}

/// Does the waiting work of this CPU. Only `schedule()` calls it, with IRQs masked and
/// no lock held. It must not sleep, and what it takes long for keeps the
/// interrupts waiting.
pub fn run_pending() {
    let all = PENDING.this();
    for s in ALL {
        let pending = &all[s as usize];
        if pending.load(Relaxed) {
            pending.store(false, Relaxed);
            match s {
                Softirq::Timer => run_timers(),
                Softirq::Tty => wake_ttyd(),
            }
        }
    }
}
