// SPDX-License-Identifier: GPL-2.0-only
//! How much of its run time a task has spent in user mode, and how much in the
//! kernel. Linux counterpart: `cputime_adjust` (`kernel/sched/cputime.c:739`).
//!
//! The tick sees only where the CPU is each 4 ms. The scheduler knows the run
//! time exactly, but not where it went. So the ticks give the ratio, and the run
//! time the sum.

/// The run time of a task in nanoseconds, in two parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTime {
    pub user_ns: u64,
    pub system_ns: u64,
}

/// Splits `runtime_ns` in the ratio of the ticks. Without a tick in the kernel
/// all of it is user time. `prev` is the last answer for this task: neither part
/// is ever smaller than there.
pub fn adjust(user_ticks: u64, system_ticks: u64, runtime_ns: u64, prev: CpuTime) -> CpuTime {
    // Two CPUs may ask at once, and the older run time may come last.
    if prev.user_ns.saturating_add(prev.system_ns) >= runtime_ns {
        return prev;
    }
    let system = match (user_ticks, system_ticks) {
        (_, 0) => 0,
        (0, _) => runtime_ns,
        (user, system) => {
            let all = u128::from(user) + u128::from(system);
            // Not more than `runtime_ns`, so the cast keeps every bit.
            (u128::from(runtime_ns) * u128::from(system) / all) as u64
        }
    };
    // The two old parts together are less than the run time, so both limits can
    // hold: `prev.system_ns <= runtime_ns - prev.user_ns`.
    let system_ns = system.max(prev.system_ns).min(runtime_ns - prev.user_ns);
    CpuTime { user_ns: runtime_ns - system_ns, system_ns }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(user_ns: u64, system_ns: u64) -> CpuTime {
        CpuTime { user_ns, system_ns }
    }

    #[test]
    fn splits_the_exact_time() {
        assert_eq!(adjust(3, 1, 100_000_000, time(0, 0)), time(75_000_000, 25_000_000));
        assert_eq!(adjust(0, 0, 5, time(0, 0)), time(5, 0));
        assert_eq!(adjust(0, 2, 7, time(0, 0)), time(0, 7));
        assert_eq!(adjust(2, 0, 7, time(0, 0)), time(7, 0));
    }

    #[test]
    fn never_goes_down() {
        // The ticks alone would say 25 and 75 ms.
        let prev = time(75_000_000, 5_000_000);
        assert_eq!(adjust(1, 3, 100_000_000, prev), time(75_000_000, 25_000_000));
        // Alone: 75 and 25 ms.
        let prev = time(5_000_000, 75_000_000);
        assert_eq!(adjust(3, 1, 100_000_000, prev), time(25_000_000, 75_000_000));
        // An older run time.
        assert_eq!(adjust(9, 9, 50, time(40, 20)), time(40, 20));
    }

    #[test]
    fn no_overflow() {
        let t = adjust(1, 1, u64::MAX, time(0, 0));
        assert_eq!(t, time(u64::MAX - u64::MAX / 2, u64::MAX / 2));
        assert_eq!(t.user_ns + t.system_ns, u64::MAX);
        assert_eq!(adjust(u64::MAX, u64::MAX, 10, time(0, 0)), time(5, 5));
        assert_eq!(adjust(1, 1, 10, time(u64::MAX, u64::MAX)), time(u64::MAX, u64::MAX));
    }
}
