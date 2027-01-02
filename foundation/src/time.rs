// SPDX-License-Identifier: GPL-2.0-only
//! The counter and the tick's timer as the kernel sees them. They are two
//! things, and each may have a rate of its own: only the counter's rate turns
//! counts into time. Linux counterpart: `include/linux/clocksource.h` (the
//! counter) and `include/linux/clockchips.h` (the timer). The hardware is in
//! `arch/<arch>/timer.rs`.

use crate::arch;
use crate::platform::Platform;
use core::fmt;

pub use crate::arch::timer::{NAME, TimerError};

/// What the machine has: the counter's rate in Hz, and the number of the
/// timer's interrupt.
#[derive(Debug, Clone, Copy)]
pub struct Timer {
    pub rate: u64,
    pub irq: u32,
}

/// Finds the counter and the timer, and prepares this CPU's timer as
/// [`init_secondary`] does.
pub fn init(platform: &Platform) -> Result<Timer, TimerError> {
    let irq = arch::timer::init(platform)?;
    Ok(Timer { rate: arch::counter_rate(), irq })
}

/// Hands the architecture's boot line about the counter and the timer to `out`.
/// Call it after [`init`].
pub fn describe(out: &mut dyn FnMut(fmt::Arguments<'_>)) {
    arch::timer::describe(out)
}

/// Prepares the timer of this CPU: it does not fire before the next
/// [`set_next_event`], and user mode cannot touch it.
pub fn init_secondary() {
    arch::timer::init_secondary()
}

/// Masks this CPU's timer until the next [`set_next_event`].
pub(crate) fn mask() {
    arch::timer::mask()
}

/// The counter. It goes on whatever the CPUs do, and is the same on all of
/// them.
pub fn read_counter() -> u64 {
    arch::read_counter()
}

/// Makes the timer fire when the counter reaches `deadline`.
pub fn set_next_event(deadline: u64) {
    arch::timer::set_next_event(deadline)
}

/// In the timer's interrupt handler: whether the timer has fired. Then it
/// does not fire again before the next [`set_next_event`].
pub fn ack() -> bool {
    arch::timer::ack()
}
