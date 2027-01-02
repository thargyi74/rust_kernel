// SPDX-License-Identifier: GPL-2.0-only
//! The clock chip, which knows the time of day. Linux counterpart:
//! `drivers/rtc/`, cut down to one chip and to reading it. The chip is in
//! `arch/<arch>/rtc.rs`. A machine without one still works.

use crate::arch;
use crate::platform::Platform;

/// Finds the clock chip and remembers where it is, for `paging_init` to map.
/// It takes the [`Platform`] because the address becomes raw MMIO: made-up
/// facts could aim it at any memory. The feature `test-no-rtc` finds
/// nothing.
///
/// # Panics
///
/// After `paging_init`: then the chip would never be mapped.
pub fn probe(platform: &Platform) {
    arch::rtc::probe(platform)
}

/// The time of day: the seconds since 1970. `None` if the machine has no clock
/// chip that we know, and before `paging_init`.
pub fn read_time() -> Option<u32> {
    arch::rtc::read_time()
}
