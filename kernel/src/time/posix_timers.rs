// SPDX-License-Identifier: GPL-2.0-only
//! The system calls that tell the time. Linux counterpart:
//! `kernel/time/posix-timers.c` (`clock_gettime`, `clock_getres`,
//! `clock_nanosleep`) and `kernel/time/time.c` (`gettimeofday`). Which clocks
//! there are is `klib::time::clock`.

use crate::kernel::sched::core::current_runtime_ns;
use crate::time::hrtimer::{nanosleep_until, sleep};
use crate::time::timekeeping::{ktime_get, ktime_get_real, real_to_monotonic};
use crate::time::timer::Deadline;
use crate::time::{get_timespec64, put_timespec64};
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::signal::ERESTARTNOHAND;
use klib::time::clock::{self, Clock, split_ns};
use klib::time::timer::timespec_to_ns;
use klib::uapi::errno::EFAULT;
use klib::uapi::time::TIMER_ABSTIME;

/// What `clock` shows now, in nanoseconds.
fn read(clock: Clock) -> u64 {
    match clock {
        Clock::Realtime => ktime_get_real(),
        Clock::Monotonic => ktime_get(),
        Clock::ProcessCpu => current_runtime_ns(),
    }
}

/// `clock_gettime(which_clock, tp)` (`posix-timers.c:1142-1157`): writes the
/// time to `tp`. `-EINVAL` for a clock that we do not have, also if `tp` is bad;
/// `-EFAULT` for a bad `tp`.
pub fn sys_clock_gettime(which_clock: i32, tp: u64) -> i64 {
    let time = clock::clock(which_clock).map(|clock| split_ns(read(clock)));
    match time.and_then(|time| put_timespec64(tp, time)) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// `clock_getres(which_clock, tp)` (`posix-timers.c:1262-1278`): writes the
/// clock's resolution to `tp`. With a NULL `tp` it only says whether there is
/// such a clock.
pub fn sys_clock_getres(which_clock: i32, tp: u64) -> i64 {
    let put = |ns| if tp == 0 { Ok(()) } else { put_timespec64(tp, (0, ns)) };
    match clock::resolution(which_clock).and_then(put) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// `clock_nanosleep(which_clock, flags, rqtp, rmtp)` (`posix-timers.c:1383-1407`):
/// without `TIMER_ABSTIME` as `nanosleep`. With it, it sleeps until the clock
/// shows the time at `rqtp`: 0 at once if that is over, and no use of `rmtp`. A
/// handler ends such a sleep with `-EINTR`; after any other signal the call runs
/// again, with the same end. Other bits of `flags` are ignored.
/// `-EINVAL` for a clock that we do not have, `-EOPNOTSUPP` for one that can only
/// be read, `-EFAULT`, and `-EINVAL` for a bad time, in this order.
pub fn sys_clock_nanosleep(which_clock: i32, flags: i32, rqtp: u64, rmtp: u64) -> i64 {
    match do_clock_nanosleep(which_clock, flags, rqtp, rmtp) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_clock_nanosleep(which_clock: i32, flags: i32, rqtp: u64, rmtp: u64) -> Result<(), i64> {
    let clock = clock::sleep_clock(which_clock)?;
    let (sec, nsec) = get_timespec64(rqtp)?;
    if flags & TIMER_ABSTIME == 0 {
        return nanosleep_until(Deadline::after(sec, nsec)?, rmtp);
    }
    let ns = timespec_to_ns(sec, nsec)?;
    // Nobody can set the time of day, so its distance to the time since the boot
    // does not change during the sleep.
    let ns = if clock == Clock::Realtime { real_to_monotonic(ns) } else { ns };
    sleep(&Deadline::at(ns)).map_err(|_| -ERESTARTNOHAND)
}

/// `gettimeofday(tv, tz)` (`time.c:148-164`): writes the time of day to `tv`,
/// in seconds and microseconds, and the time zone to `tz`. Either may be NULL.
/// Our time zone (`struct timezone`, two `int`s) is always UTC.
pub fn sys_gettimeofday(tv: u64, tz: u64) -> i64 {
    if tv != 0 {
        let (sec, nsec) = split_ns(ktime_get_real());
        // A `struct timeval` is two 64-bit words, as a `struct timespec` is.
        if let Err(e) = put_timespec64(tv, (sec, nsec / 1000)) {
            return e;
        }
    }
    if tz != 0 && copy_to_user(UserPtr(tz), &[0; 8]).is_err() {
        return -EFAULT;
    }
    0
}
