// SPDX-License-Identifier: GPL-2.0-only
//! The time since the boot and the time of day. Linux counterpart:
//! `kernel/time/timekeeping.c`, and `rtc_hctosys` (`drivers/rtc/class.c:58-89`)
//! for the start.
//!
//! Both come from the counter, which is the same on every CPU, so no time ever
//! goes back when a task changes its CPU. The time of day adds one number,
//! which is written once at boot. So nobody needs a lock (Linux has a seqlock,
//! because it corrects the rate and the time while others read them).

use crate::pr_info;
use crate::time::tick_common::sched_clock;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::time::clock::date_time;
use klib::time::timer::NSEC_PER_SEC;

/// From the time since the boot to the time of day, in nanoseconds (Linux
/// `offs_real`). Written once, by [`timekeeping_init`]; 0 without a clock chip.
static REALTIME_OFFSET: AtomicU64 = AtomicU64::new(0);

/// The chip counts whole seconds. On average it is this much further
/// (`class.c:47-56`).
const HALF_A_SECOND: u64 = NSEC_PER_SEC as u64 / 2;

/// Sets the time of day from the clock chip (`rtc_hctosys`), and says so.
/// Without a chip it starts at 1970. Call it once, after `time_init`, before
/// the other CPUs start.
pub fn timekeeping_init() {
    let Some(seconds) = foundation::rtc::read_time() else {
        pr_info!("rust_kernel: no clock chip: the time of day starts at {} UTC", date_time(0));
        return;
    };
    let now = u64::from(seconds) * NSEC_PER_SEC as u64 + HALF_A_SECOND;
    REALTIME_OFFSET.store(now.saturating_sub(ktime_get()), Relaxed);
    pr_info!("rust_kernel: setting system clock to {} UTC ({})", date_time(u64::from(seconds)), seconds);
}

/// The time since the boot in nanoseconds (`ktime_get`, `:992`). It never goes
/// back, on whatever CPU it is read.
pub fn ktime_get() -> u64 {
    sched_clock()
}

/// The time of day at the boot, in seconds since 1970 (`getboottime64`).
pub fn boot_time() -> u64 {
    REALTIME_OFFSET.load(Relaxed) / NSEC_PER_SEC as u64
}

/// The time since the boot at which the time of day is `ns`; 0 if that was
/// before the boot.
pub fn real_to_monotonic(ns: u64) -> u64 {
    ns.saturating_sub(REALTIME_OFFSET.load(Relaxed))
}

/// The time of day: nanoseconds since 1970 (`ktime_get_real`).
pub fn ktime_get_real() -> u64 {
    ktime_get().saturating_add(REALTIME_OFFSET.load(Relaxed))
}
