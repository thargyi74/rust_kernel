// SPDX-License-Identifier: GPL-2.0-only
//! Which clocks there are, and how a time becomes a date. Linux counterpart:
//! the table `posix_clocks` (`kernel/time/posix-timers.c:1524-1539`) and
//! `rtc_time64_to_tm` (`drivers/rtc/lib.c:52-153`).

use crate::time::{HZ, timer};
use crate::uapi::errno::{EINVAL, EOPNOTSUPP};
use crate::uapi::time::{
    CLOCK_BOOTTIME, CLOCK_MONOTONIC, CLOCK_MONOTONIC_COARSE, CLOCK_MONOTONIC_RAW, CLOCK_PROCESS_CPUTIME_ID,
    CLOCK_REALTIME, CLOCK_REALTIME_COARSE, CLOCK_THREAD_CPUTIME_ID,
};
use core::fmt;

const NSEC_PER_SEC: u64 = timer::NSEC_PER_SEC as u64;
const SECS_PER_DAY: u64 = 86_400;

/// What a clock of user space reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// The time since 1970.
    Realtime,
    /// The time since the boot. Nothing here corrects the counter and the
    /// machine never sleeps, so the raw clock and the boot-time clock are the
    /// same.
    Monotonic,
    /// The CPU time of the caller. A process has one thread, so its clock and
    /// that of the thread are the same.
    ProcessCpu,
}

/// The clock with number `id`, for `clock_gettime`. A coarse clock gives the
/// exact time. `-EINVAL` for every other number (M7 leftovers plan, Decision
/// 2): the alarm clocks, TAI, and the negative numbers, with which Linux names
/// the CPU time of another process.
pub fn clock(id: i32) -> Result<Clock, i64> {
    match id {
        CLOCK_REALTIME | CLOCK_REALTIME_COARSE => Ok(Clock::Realtime),
        CLOCK_MONOTONIC | CLOCK_MONOTONIC_RAW | CLOCK_MONOTONIC_COARSE | CLOCK_BOOTTIME => Ok(Clock::Monotonic),
        CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => Ok(Clock::ProcessCpu),
        _ => Err(-EINVAL),
    }
}

/// The clock with number `id`, for a sleep. A clock that can only be read
/// gives `-EOPNOTSUPP` (Linux: no `nsleep` in its `struct k_clock`; there the
/// CPU time of a process has one).
pub fn sleep_clock(id: i32) -> Result<Clock, i64> {
    let clock = clock(id)?;
    match id {
        CLOCK_REALTIME | CLOCK_MONOTONIC | CLOCK_BOOTTIME => Ok(clock),
        _ => Err(-EOPNOTSUPP),
    }
}

/// The resolution of clock `id` in nanoseconds: one tick for the coarse
/// clocks, as in Linux (`posix_get_coarse_res`), and 1 for the others.
pub fn resolution(id: i32) -> Result<i64, i64> {
    clock(id)?;
    match id {
        CLOCK_REALTIME_COARSE | CLOCK_MONOTONIC_COARSE => Ok((NSEC_PER_SEC / HZ) as i64),
        _ => Ok(1),
    }
}

/// `ns` as seconds and nanoseconds, the two halves of a `struct timespec`.
pub fn split_ns(ns: u64) -> (i64, i64) {
    ((ns / NSEC_PER_SEC) as i64, (ns % NSEC_PER_SEC) as i64)
}

/// A date and a time of day in UTC. It prints as Linux's `%ptR` does:
/// `2026-01-02T03:04:05`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let DateTime { year, month, day, hour, minute, second } = self;
        write!(f, "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
    }
}

/// The date `seconds` after the start of 1970.
///
/// It counts in years that begin on 1 March, so that a leap day is the last day
/// of its year, and in blocks of 400 such years, which all have the same number
/// of days. A year too large for a `u32` is cut off; no clock gets that far.
pub fn date_time(seconds: u64) -> DateTime {
    /// From 1 March of year 0 to 1 January 1970.
    const DAYS_BEFORE_1970: u64 = 719_468;
    const DAYS_IN_400_YEARS: u64 = 146_097;

    let days = seconds / SECS_PER_DAY + DAYS_BEFORE_1970;
    let day_of_block = days % DAYS_IN_400_YEARS;
    // The leap days are taken out: one every 1,460 days, but not at the end of
    // a century, and yet at the end of the block.
    let year_of_block = (day_of_block - day_of_block / 1460 + day_of_block / 36_524 - day_of_block / 146_096) / 365;
    let day_of_year = day_of_block - (365 * year_of_block + year_of_block / 4 - year_of_block / 100);
    // From March on, five months in a row have 153 days.
    let months_since_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * months_since_march + 2) / 5 + 1;
    let (month, next_year) =
        if months_since_march < 10 { (months_since_march + 3, 0) } else { (months_since_march - 9, 1) };
    let year = days / DAYS_IN_400_YEARS * 400 + year_of_block + next_year;
    let second = seconds % SECS_PER_DAY;
    DateTime {
        year: year as u32,
        month: month as u32,
        day: day as u32,
        hour: (second / 3600) as u32,
        minute: (second / 60 % 60) as u32,
        second: (second % 60) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        for (seconds, date) in [
            (0, "1970-01-01T00:00:00"),
            (951_782_400, "2000-02-29T00:00:00"),
            (1_767_323_045, "2026-01-02T03:04:05"),
            (4_107_542_400, "2100-03-01T00:00:00"),
            (u64::from(u32::MAX), "2106-02-07T06:28:15"),
        ] {
            assert_eq!(date_time(seconds).to_string(), date, "{seconds}");
        }
        // No panic, whatever the number is.
        assert_eq!(date_time(u64::MAX).second, 15);
    }

    /// Every day from 1970 to 2399 follows the one before.
    #[test]
    fn days_follow_each_other() {
        let days_in = |year: u32, month: u32| match month {
            2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let (mut year, mut month, mut day) = (1970, 1, 1);
        for n in 0..157_000 {
            let last_second = date_time(n * SECS_PER_DAY + SECS_PER_DAY - 1);
            let want = DateTime { year, month, day, hour: 23, minute: 59, second: 59 };
            assert_eq!(last_second, want, "day {n}");
            day += 1;
            if day > days_in(year, month) {
                (month, day) = (month + 1, 1);
            }
            if month > 12 {
                (year, month) = (year + 1, 1);
            }
        }
    }

    #[test]
    fn clock_numbers() {
        for id in [0, 5] {
            assert_eq!(clock(id), Ok(Clock::Realtime), "{id}");
        }
        for id in [1, 4, 6, 7] {
            assert_eq!(clock(id), Ok(Clock::Monotonic), "{id}");
        }
        for id in [2, 3] {
            assert_eq!(clock(id), Ok(Clock::ProcessCpu), "{id}");
        }
        for id in [8, 9, 10, 11, 12, -1, i32::MIN] {
            assert_eq!(clock(id), Err(-EINVAL), "{id}");
        }
    }

    #[test]
    fn clocks_to_sleep_on() {
        assert_eq!(sleep_clock(0), Ok(Clock::Realtime));
        assert_eq!(sleep_clock(1), Ok(Clock::Monotonic));
        assert_eq!(sleep_clock(7), Ok(Clock::Monotonic));
        for id in 2..=6 {
            assert_eq!(sleep_clock(id), Err(-EOPNOTSUPP), "{id}");
        }
        for id in [8, -1] {
            assert_eq!(sleep_clock(id), Err(-EINVAL), "{id}");
        }
    }

    #[test]
    fn resolutions() {
        for id in [0, 1, 2, 3, 4, 7] {
            assert_eq!(resolution(id), Ok(1), "{id}");
        }
        for id in [5, 6] {
            assert_eq!(resolution(id), Ok(4_000_000), "{id}");
        }
        assert_eq!(resolution(12), Err(-EINVAL));
    }

    #[test]
    fn splits_ns() {
        assert_eq!(split_ns(1_500_000_001), (1, 500_000_001));
        assert_eq!(split_ns(999_999_999), (0, 999_999_999));
        assert_eq!(split_ns(u64::MAX), (18_446_744_073, 709_551_615));
    }
}
