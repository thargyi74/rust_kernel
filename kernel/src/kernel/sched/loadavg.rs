// SPDX-License-Identifier: GPL-2.0-only
//! The load average. Linux counterpart: `kernel/sched/loadavg.c`
//! (`calc_global_load` at `:351`, `get_avenrun` at `:73`). The arithmetic is in
//! `klib::sched::loadavg`.
//!
//! In Linux each CPU adds its part shortly before the step, because a CPU
//! without a tick could miss it. All our CPUs have a tick, and CPU 0 reads the
//! length of every queue itself. Linux also counts tasks in a sleep that no
//! signal ends; we have none.

use super::core::nr_running;
use crate::time::tick_common::jiffies;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::sched::loadavg::{EXP, FIXED_1, LOAD_FREQ, calc_load};

/// The load for 1, 5 and 15 minutes, as fixed point (`avenrun`). Only the tick
/// of CPU 0 writes it.
static AVENRUN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The tick of the next step (`calc_load_update`). Only the tick of CPU 0 uses
/// it.
static NEXT_STEP: AtomicU64 = AtomicU64::new(LOAD_FREQ);

/// The tick's part on CPU 0, after it has counted `jiffies` (from `do_timer`):
/// every five seconds a step. Interrupt context: no lock.
pub fn calc_global_load() {
    let step = NEXT_STEP.load(Relaxed);
    if jiffies() < step {
        return;
    }
    NEXT_STEP.store(step + LOAD_FREQ, Relaxed);
    let active = nr_running() * FIXED_1;
    for (load, exp) in AVENRUN.iter().zip(EXP) {
        load.store(calc_load(load.load(Relaxed), exp, active), Relaxed);
    }
}

/// The load for 1, 5 and 15 minutes, as fixed point.
pub fn avenrun() -> [u64; 3] {
    AVENRUN.each_ref().map(|load| load.load(Relaxed))
}
