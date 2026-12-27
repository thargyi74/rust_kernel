// SPDX-License-Identifier: GPL-2.0-only
//! `nanosleep`, and the sleep of `clock_nanosleep`. Linux counterpart:
//! `kernel/time/hrtimer.c` (`hrtimer_nanosleep` at `:2474`, its restart at
//! `:2462`, and the call at `:2503`). Linux sleeps on a timer that is exact;
//! ours wakes on a tick, so a sleep is up to two ticks (8 ms) too long, and
//! never too short.

use crate::kernel::sched::core::{current, set_current_state};
use crate::kernel::sched::wait::Interrupted;
use crate::kernel::task::{RestartBlock, TaskState};
use crate::time::timer::{Deadline, sleep_until};
use crate::time::{get_timespec64, put_timespec64};
use klib::signal::ERESTART_RESTARTBLOCK;

/// `nanosleep(rqtp, rmtp)`: 0 when the time is over. A handler ends the
/// sleep with `-EINTR`, and the time that is left goes to `rmtp`, if that is
/// not NULL. After any other signal, such as a stop and a `SIGCONT`, the sleep
/// goes on until the same end. `-EINVAL` for a bad time.
pub fn sys_nanosleep(rqtp: u64, rmtp: u64) -> i64 {
    let until = get_timespec64(rqtp).and_then(|(sec, nsec)| Deadline::after(sec, nsec));
    match until.and_then(|until| nanosleep_until(until, rmtp)) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// Sleeps until `until`. If a signal comes first, it writes what is left to
/// `rmtp`, if that is not NULL, and keeps the end for `restart_syscall`
/// (`nanosleep_copyout` and `hrtimer_nanosleep_restart`).
pub fn nanosleep_until(until: Deadline, rmtp: u64) -> Result<(), i64> {
    if sleep(&until).is_ok() {
        return Ok(());
    }
    let left = until.left();
    if left == (0, 0) {
        return Ok(());
    }
    if rmtp != 0 {
        put_timespec64(rmtp, left)?;
    }
    *current().restart.lock() = RestartBlock::Nanosleep { until, rmtp };
    Err(-ERESTART_RESTARTBLOCK)
}

/// Sleeps until `until`, or until a signal comes (`do_nanosleep`).
pub fn sleep(until: &Deadline) -> Result<(), Interrupted> {
    loop {
        // Before the look at the time, so that a tick after it still wakes
        // us.
        set_current_state(TaskState::Interruptible);
        if until.passed() {
            set_current_state(TaskState::Running);
            return Ok(());
        }
        sleep_until(Some(until.expires()))?;
    }
}
