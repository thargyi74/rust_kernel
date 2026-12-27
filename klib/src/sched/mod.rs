// SPDX-License-Identifier: GPL-2.0-only
//! Scheduler numbers: nice weights, the base slice and the tick length.
//! Linux counterpart: `kernel/sched/core.c` (`sched_prio_to_weight`),
//! `kernel/sched/fair.c` (`sysctl_sched_base_slice`) and
//! `include/vdso/jiffies.h` (`TICK_NSEC`).

pub mod balance;
pub mod cputime;
pub mod fair;
pub mod loadavg;

use crate::time::HZ;

/// The load weight of each nice level, from -20 to 19 (Linux
/// `sched_prio_to_weight`, `kernel/sched/core.c:10673-10682`). One nice
/// level is about 10% of CPU time: each weight is about 1.25 times the
/// next.
pub const SCHED_PRIO_TO_WEIGHT: [u32; 40] = [
    88761, 71755, 56483, 46273, 36291, // -20
    29154, 23254, 18705, 14949, 11916, // -15
    9548, 7620, 6100, 4904, 3906, // -10
    3121, 2501, 1991, 1586, 1277, // -5
    1024, 820, 655, 526, 423, // 0
    335, 272, 215, 172, 137, // 5
    110, 87, 70, 56, 45, // 10
    36, 29, 23, 18, 15, // 15
];

/// The weight of nice 0 (Linux `NICE_0_LOAD` without the 64-bit extra
/// 2^10 scale, M4 plan, Global Constraints).
pub const NICE_0_WEIGHT: u64 = 1024;

/// The slice a task asks for each time (`sysctl_sched_base_slice`,
/// `kernel/sched/fair.c:85`), in nanoseconds.
pub const BASE_SLICE_NS: u64 = 700_000;

/// The length of a tick in nanoseconds (`TICK_NSEC`,
/// `include/vdso/jiffies.h:9`).
pub const TICK_NSEC: u64 = (1_000_000_000 + HZ / 2) / HZ;

/// The weight of `nice`, or `None` outside `-20..=19`.
pub fn nice_to_weight(nice: i32) -> Option<u64> {
    let i = usize::try_from(nice.checked_add(20)?).ok()?;
    SCHED_PRIO_TO_WEIGHT.get(i).map(|&w| u64::from(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_match_linux() {
        assert_eq!(nice_to_weight(0), Some(1024));
        assert_eq!(nice_to_weight(-20), Some(88761));
        assert_eq!(nice_to_weight(19), Some(15));
        assert_eq!(nice_to_weight(20), None);
        assert_eq!(nice_to_weight(-21), None);
        assert_eq!(nice_to_weight(-5), Some(3121));
        assert_eq!(TICK_NSEC, 4_000_000);
        assert_eq!(BASE_SLICE_NS, 700_000);
    }
}
