// SPDX-License-Identifier: GPL-2.0-only
//! The load average: how many tasks run or are ready to run, as a mean over the
//! last 1, 5 and 15 minutes, where the past counts less and less. Linux
//! counterpart: `include/linux/sched/loadavg.h`.
//!
//! The numbers are fixed point: [`FIXED_1`] is one task.

use crate::time::HZ;

/// How many bits follow the point (`FSHIFT`, `loadavg.h:18`).
pub const FSHIFT: u32 = 11;
/// 1.0 (`loadavg.h:19`).
pub const FIXED_1: u64 = 1 << FSHIFT;
/// From one step to the next, in ticks: 5 seconds and one tick (`:20`).
pub const LOAD_FREQ: u64 = 5 * HZ + 1;
/// What is left of the old load after a step, for 1, 5 and 15 minutes:
/// `1/exp(5 s / 1 min)` and so on (`:21-23`).
pub const EXP: [u64; 3] = [1884, 2014, 2037];

/// One step: the new load after `load`, when `active` tasks (as fixed point)
/// want to run now (`calc_load`, `loadavg.h:28-38`). It rounds towards `active`,
/// so the load gets there.
pub fn calc_load(load: u64, exp: u64, active: u64) -> u64 {
    let round = if active >= load { FIXED_1 - 1 } else { 0 };
    (load * exp + active * (FIXED_1 - exp) + round) / FIXED_1
}

/// `load` as a whole number and hundredths, rounded (`LOAD_INT` and `LOAD_FRAC`,
/// `loadavg.h:43-44`, after `get_avenrun` with `FIXED_1/200`,
/// `fs/proc/loadavg.c:18`).
pub fn load_parts(load: u64) -> (u64, u64) {
    let load = load + FIXED_1 / 200;
    (load >> FSHIFT, ((load & (FIXED_1 - 1)) * 100) >> FSHIFT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The load after `steps` steps with `active` tasks.
    fn after(steps: usize, start: u64, active: u64) -> [u64; 3] {
        EXP.map(|exp| (0..steps).fold(start, |load, _| calc_load(load, exp, active)))
    }

    #[test]
    fn load_steps() {
        assert_eq!(LOAD_FREQ, 1251);
        assert_eq!(after(1, 0, FIXED_1), [164, 34, 11]);
        assert_eq!(after(1, FIXED_1, 0), EXP);
        // Without work it ends at 0, also the slowest one (after 561 steps).
        assert_eq!(after(400, FIXED_1, 0)[..2], [0, 0]);
        assert_eq!(after(600, FIXED_1, 0), [0, 0, 0]);
        // With one task it ends at 1.0, and stays there.
        assert_eq!(after(2000, 0, FIXED_1), [FIXED_1; 3]);
    }

    #[test]
    fn load_after_a_minute() {
        let load = after(12, 0, FIXED_1);
        assert_eq!(load, [1299, 378, 132]);
        assert_eq!(load.map(load_parts), [(0, 63), (0, 18), (0, 6)]);
    }

    #[test]
    fn whole_numbers() {
        assert_eq!(load_parts(0), (0, 0));
        assert_eq!(load_parts(FIXED_1), (1, 0));
        assert_eq!(load_parts(FIXED_1 - 1), (1, 0));
        assert_eq!(load_parts(5 * FIXED_1 / 2), (2, 50));
    }
}
