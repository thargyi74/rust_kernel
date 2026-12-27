// SPDX-License-Identifier: GPL-2.0-only
//! The tick rate, the arithmetic of the periodic tick, sleeps that end at a
//! time (in [`timer`]), and which clocks there are (in [`clock`]). Linux
//! counterpart: `kernel/Kconfig.hz` and `tick_handle_periodic` in
//! `kernel/time/tick-common.c`.

pub mod clock;
pub mod timer;

/// Ticks per second (`CONFIG_HZ_250`, `kernel/Kconfig.hz:8`).
pub const HZ: u64 = 250;

/// Counter ticks per kernel tick at `rate` Hz, or `None` if the counter is
/// slower than `HZ`.
pub fn tick_period(rate: u64) -> Option<u64> {
    Some(rate / HZ).filter(|&p| p != 0)
}

/// The next deadline after `next`, on the grid of `period`, that is still
/// in the future at `now`, and how many deadlines were skipped on the way
/// (extra ticks). This is the loop of `tick_handle_periodic`
/// (`tick-common.c:131-146`) done in one step: a deadline equal to `now`
/// counts as past, because `clockevents_program_event` refuses it.
/// `period` must not be 0; it is taken as 1 if it is.
pub fn advance(next: u64, period: u64, now: u64) -> (u64, u64) {
    let period = period.max(1);
    let late = now.saturating_sub(next) / period;
    let deadline = next.saturating_add(period.saturating_mul(late.saturating_add(1)));
    (deadline, late)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_follows_the_grid() {
        assert_eq!(advance(1000, 100, 1050), (1100, 0));
        assert_eq!(advance(1000, 100, 1100), (1200, 1));
        assert_eq!(advance(1000, 100, 1350), (1400, 3));
    }

    #[test]
    fn tick_period_values() {
        assert_eq!(HZ, 250);
        assert_eq!(tick_period(62_500_000), Some(250_000));
        assert_eq!(tick_period(100), None);
    }
}
