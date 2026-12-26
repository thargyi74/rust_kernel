// SPDX-License-Identifier: GPL-2.0-only
//! `nanosleep`. Linux counterpart: `kernel/time/hrtimer.c`
//! (`hrtimer_nanosleep`, and the call at `:2503`). Linux sleeps on a timer
//! that is exact; ours wakes on a tick, so a sleep is up to two ticks (8 ms)
//! too long, and never too short.

use crate::kernel::sched::core::set_current_state;
use crate::kernel::task::TaskState;
use crate::time::timer::{Deadline, sleep_until};
use crate::time::{get_timespec64, put_timespec64};
use klib::uapi::errno::EINTR;

/// `nanosleep(rqtp, rmtp)`: 0 when the time is over. A handler ends the
/// sleep with `-EINTR`, and the time that is left goes to `rmtp`, if that is
/// not NULL (M6 plan, Decision 9). `-EINVAL` for a bad time.
pub fn sys_nanosleep(rqtp: u64, rmtp: u64) -> i64 {
    match do_nanosleep(rqtp, rmtp) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_nanosleep(rqtp: u64, rmtp: u64) -> Result<(), i64> {
    let (sec, nsec) = get_timespec64(rqtp)?;
    let deadline = Deadline::after(sec, nsec)?;
    loop {
        // Before the look at the time, so that a tick after it still wakes
        // us.
        set_current_state(TaskState::Interruptible);
        if deadline.passed() {
            set_current_state(TaskState::Running);
            return Ok(());
        }
        if sleep_until(Some(deadline.expires())).is_err() {
            let left = deadline.left();
            if left == (0, 0) {
                return Ok(());
            }
            if rmtp != 0 {
                put_timespec64(rmtp, left)?;
            }
            return Err(-EINTR);
        }
    }
}
