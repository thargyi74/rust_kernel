// SPDX-License-Identifier: GPL-2.0-only
//! The numbers of the clocks. Linux counterpart: `include/uapi/linux/time.h`.

/// The time of day (`time.h:49`).
pub const CLOCK_REALTIME: i32 = 0;
/// The time since the boot, which nobody can set (`time.h:50`).
pub const CLOCK_MONOTONIC: i32 = 1;
/// The CPU time that the process has used (`time.h:51`).
pub const CLOCK_PROCESS_CPUTIME_ID: i32 = 2;
/// The CPU time that the thread has used (`time.h:52`).
pub const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
/// The time since the boot, without corrections from outside (`time.h:53`).
pub const CLOCK_MONOTONIC_RAW: i32 = 4;
/// [`CLOCK_REALTIME`] at the last tick (`time.h:54`).
pub const CLOCK_REALTIME_COARSE: i32 = 5;
/// [`CLOCK_MONOTONIC`] at the last tick (`time.h:55`).
pub const CLOCK_MONOTONIC_COARSE: i32 = 6;
/// The time since the boot, with the time in suspend (`time.h:56`).
pub const CLOCK_BOOTTIME: i32 = 7;

/// For `clock_nanosleep`: the time is a point in time, not a length
/// (`time.h:84`).
pub const TIMER_ABSTIME: i32 = 1;
