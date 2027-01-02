// SPDX-License-Identifier: GPL-2.0-only
//! The periodic tick and `jiffies`. Linux counterpart:
//! `kernel/time/tick-common.c` (`tick_handle_periodic`), `time_init`
//! (`arch/arm64/kernel/time.c`) and `do_timer`
//! (`kernel/time/timekeeping.c`).
//!
//! Every CPU has its own timer and its own tick. CPU 0 alone counts
//! `jiffies` and looks at the sleepers (Linux's `tick_do_timer_cpu`, which
//! may be any CPU).
//!
//! `JIFFIES`, `NEXT` and `PERIOD` have one writer each and use plain loads
//! and stores: `time_init` writes `PERIOD`, `RATE` and `TIMER_IRQ` before any
//! timer is enabled, and afterwards only the tick handler, which runs with
//! interrupts masked, writes `JIFFIES` (on CPU 0) and its CPU's `NEXT`.

use crate::kernel::sched::core::sched_tick;
use crate::kernel::sched::cputime::account_process_tick;
use crate::kernel::sched::loadavg::calc_global_load;
use crate::pr_info;
use crate::time::timer::run_local_timers;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use foundation::irq::{enable_irq, request_irq, wait_for_interrupt};
use foundation::per_cpu;
use foundation::platform::Platform;
use foundation::smp::{PerCpu, this_cpu};
use foundation::time::{ack, read_counter, set_next_event};
use klib::drivers::clocksource::arm_arch_timer::Rate;
use klib::time::{HZ, advance, tick_period};

/// Ticks since the tick started (Linux `jiffies_64`).
static JIFFIES: AtomicU64 = AtomicU64::new(0);
/// The CPU that counts the time (`tick_do_timer_cpu`).
const TIMEKEEPER: usize = 0;
/// The counter value of each CPU's next tick.
static NEXT: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// Counter ticks per kernel tick.
static PERIOD: AtomicU64 = AtomicU64::new(0);
/// The counter's rate in Hz.
static RATE: AtomicU64 = AtomicU64::new(0);
/// The timer's interrupt: the same number on every CPU, but each CPU has its
/// own.
static TIMER_IRQ: AtomicU32 = AtomicU32::new(0);

/// How many jiffies the self-test waits for.
const SELFTEST_JIFFIES: u64 = 25;

/// Starts the timer and the periodic tick, with interrupts still masked
/// (Linux `time_init`, called from `start_kernel`, `init/main.c:1103`).
///
/// # Panics
///
/// If the machine has no usable timer, the counter is slower than
/// `HZ`, or the timer's interrupt cannot be set up.
pub fn time_init(platform: &Platform) {
    let timer = foundation::time::init(platform).unwrap_or_else(|e| panic!("arch_timer: {:?}", e));
    pr_info!("arch_timer: cp15 timer running at {} (virt).", Rate(timer.rate));
    let Some(period) = tick_period(timer.rate) else {
        panic!("arch_timer: rate {} Hz is below HZ={}", timer.rate, HZ);
    };
    PERIOD.store(period, Relaxed);
    RATE.store(timer.rate, Relaxed);
    TIMER_IRQ.store(timer.irq, Relaxed);
    request_irq(timer.irq, tick_handle_periodic).unwrap_or_else(|e| panic!("arch_timer: {:?}", e));
    start_tick();
}

/// Starts the tick of another CPU than the boot CPU, on that CPU, with
/// interrupts masked (Linux `arch_timer_starting_cpu` → `tick_setup_device`).
///
/// # Panics
///
/// Before [`time_init`].
pub fn tick_init_secondary() {
    foundation::time::init_secondary();
    start_tick();
}

/// This CPU's first deadline, one period from now, and its interrupt.
fn start_tick() {
    let next = read_counter() + PERIOD.load(Relaxed);
    NEXT.this().store(next, Relaxed);
    set_next_event(next);
    enable_irq(TIMER_IRQ.load(Relaxed)).unwrap_or_else(|e| panic!("arch_timer: {:?}", e));
}

/// The counter in nanoseconds (Linux `sched_clock`,
/// `kernel/time/sched_clock.c`), in `u128` on the way; 0 before
/// `time_init`.
pub fn sched_clock() -> u64 {
    let rate = RATE.load(Relaxed);
    if rate == 0 {
        return 0;
    }
    u64::try_from(u128::from(read_counter()) * 1_000_000_000 / u128::from(rate)).unwrap_or(u64::MAX)
}

/// How far the counter goes in a second; 0 before `time_init`.
pub fn counter_rate() -> u64 {
    RATE.load(Relaxed)
}

/// Ticks since the tick started (Linux `get_jiffies_64`).
pub fn jiffies() -> u64 {
    JIFFIES.load(Relaxed)
}

/// `do_timer` (`timekeeping.c:2828-2831`): `jiffies_64 += ticks`. A load
/// and a store, because only the tick handler of CPU 0 calls it.
fn do_timer(ticks: u64) {
    JIFFIES.store(JIFFIES.load(Relaxed) + ticks, Relaxed);
}

/// The timer's interrupt handler (`timer_handler` → `tick_handle_periodic`,
/// `tick-common.c:108-147`). It moves the deadline on before `handle_irq`
/// writes the EOI, which also lowers the level-triggered line. It runs in
/// interrupt context: no lock, no allocation. Last, `run_local_timers`,
/// `account_process_tick` and `sched_tick` (Linux calls all three from
/// `update_process_times`). The jiffies, the load and the sleepers are the work
/// of one CPU (`tick_periodic`, `:86-102`). If ticks were lost, this one stands
/// for them all.
fn tick_handle_periodic() {
    if !ack() {
        return;
    }
    let deadline = NEXT.this();
    let (next, extra) = advance(deadline.load(Relaxed), PERIOD.load(Relaxed), read_counter());
    deadline.store(next, Relaxed);
    set_next_event(next);
    if this_cpu() == TIMEKEEPER {
        do_timer(1 + extra);
        calc_global_load();
        run_local_timers();
    }
    account_process_tick(1 + extra);
    sched_tick();
}

/// Waits, with interrupts on, until `jiffies` has grown by 25, and checks
/// that this took at least 24 tick periods of the counter: fewer means the
/// timer fires again before its deadline (an interrupt storm).
///
/// The periodic tick always wakes `wfi`, so a tick that arrives between
/// the check and `wfi` costs at most one more tick.
pub fn tick_selftest() {
    let start = read_counter();
    let j0 = jiffies();
    while jiffies() - j0 < SELFTEST_JIFFIES {
        wait_for_interrupt();
    }
    let elapsed = read_counter() - start;
    if elapsed < (SELFTEST_JIFFIES - 1) * PERIOD.load(Relaxed) {
        panic!("tick self-test: 25 jiffies in only {} counter ticks (interrupt storm?)", elapsed);
    }
    let ms = elapsed * 1000 / RATE.load(Relaxed);
    pr_info!("rust_kernel: tick self-test OK (HZ={}, {} jiffies in {} ms)", HZ, SELFTEST_JIFFIES, ms);
}
