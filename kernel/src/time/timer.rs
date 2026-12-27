// SPDX-License-Identifier: GPL-2.0-only
//! Sleeps with a time limit. Linux counterpart:
//! `kernel/time/sleep_timeout.c` (`schedule_timeout` at `:61`) and
//! `kernel/time/timer.c`. The list is `klib::time::timer`.
//!
//! The tick only compares `jiffies` with [`NEXT_EXPIRY`]; the wake-ups come
//! from `kernel::softirq`, in `schedule()`.

use crate::kernel::sched::core::{current, schedule, set_current_state, wake_up_process};
use crate::kernel::sched::wait::{Interrupted, sleep_interruptible};
use crate::kernel::signal::signal_pending;
use crate::kernel::softirq::{Softirq, raise};
use crate::kernel::task::{Task, TaskState};
use crate::time::sched_clock;
use crate::time::tick_common::jiffies;
use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use foundation::sync::SpinLock;
use klib::time::clock::split_ns;
use klib::time::timer::{Sleepers, timespec_to_jiffies, timespec_to_ns};

/// Who sleeps until when. A leaf lock. No interrupt handler takes it.
static SLEEPERS: SpinLock<Sleepers<Weak<Task>>> = SpinLock::new(Sleepers::new());
/// The tick at which the first sleeper must wake; `u64::MAX` if nobody
/// sleeps. For the tick, which takes no lock. Written under `SLEEPERS`.
static NEXT_EXPIRY: AtomicU64 = AtomicU64::new(u64::MAX);

/// Runs `f` on the sleepers, under their lock, and updates `NEXT_EXPIRY`.
fn with_sleepers<R>(f: impl FnOnce(&mut Sleepers<Weak<Task>>) -> R) -> R {
    let mut sleepers = SLEEPERS.lock();
    let r = f(&mut sleepers);
    NEXT_EXPIRY.store(sleepers.next_expiry().unwrap_or(u64::MAX), Relaxed);
    r
}

/// How many tasks sleep with a time limit.
pub fn nr_sleepers() -> usize {
    SLEEPERS.lock().len()
}

/// The tick's part (`run_local_timers`, from `update_process_times`).
/// Interrupt context: no lock.
pub fn run_local_timers() {
    if jiffies() >= NEXT_EXPIRY.load(Relaxed) {
        raise(Softirq::Timer);
    }
}

/// Wakes everybody whose time has come (`run_timer_softirq`), for
/// `kernel::softirq`. It allocates nothing: it runs inside `schedule()`,
/// also when there is no memory left.
pub fn run_timers() {
    let now = jiffies();
    while let Some(t) = with_sleepers(|s| s.pop_expired(now)) {
        if let Some(t) = t.upgrade() {
            wake_up_process(&t);
        }
    }
}

/// As [`sleep_interruptible`], but tick `expires` wakes the task too, if there
/// is one (`schedule_timeout`). The caller looks at its condition and at the
/// time after each `Ok`. Without memory for the entry in the list it does not
/// sleep, but only lets others run; then the caller's loop is a busy one.
pub fn sleep_until(expires: Option<u64>) -> Result<(), Interrupted> {
    let Some(expires) = expires else { return sleep_interruptible() };
    let me = Arc::downgrade(&current());
    let Ok(id) = with_sleepers(|s| s.insert(expires, me)) else {
        set_current_state(TaskState::Running);
        if signal_pending() {
            return Err(Interrupted);
        }
        schedule();
        return Ok(());
    };
    let slept = sleep_interruptible();
    // Something else may have woken it.
    with_sleepers(|s| s.remove(id));
    slept
}

/// When a call with a time limit must end.
#[derive(Debug, Clone, Copy)]
pub struct Deadline {
    /// The tick that ends it.
    expires: u64,
    /// The exact end, on `sched_clock`, for the time that is left.
    end_ns: u64,
}

impl Deadline {
    /// `sec` seconds and `nsec` nanoseconds from now; `-EINVAL` for a bad
    /// time. A time of 0 has passed at once.
    pub fn after(sec: i64, nsec: i64) -> Result<Deadline, i64> {
        let ticks = timespec_to_jiffies(sec, nsec)?;
        let ns = timespec_to_ns(sec, nsec)?;
        let ticks = if ns == 0 { 0 } else { ticks };
        Ok(Deadline { expires: jiffies() + ticks, end_ns: sched_clock().saturating_add(ns) })
    }

    /// `ns` nanoseconds after the boot. A time that is over has passed at once.
    pub fn at(ns: u64) -> Deadline {
        let (sec, nsec) = split_ns(ns.saturating_sub(sched_clock()));
        // It cannot fail: `split_ns` gives a good time.
        let ticks = if (sec, nsec) == (0, 0) { 0 } else { timespec_to_jiffies(sec, nsec).unwrap_or(0) };
        Deadline { expires: jiffies() + ticks, end_ns: ns }
    }

    /// The tick for [`sleep_until`].
    pub fn expires(&self) -> u64 {
        self.expires
    }

    pub fn passed(&self) -> bool {
        jiffies() >= self.expires
    }

    /// The time that is left, as seconds and nanoseconds.
    pub fn left(&self) -> (i64, i64) {
        split_ns(self.end_ns.saturating_sub(sched_clock()))
    }
}
