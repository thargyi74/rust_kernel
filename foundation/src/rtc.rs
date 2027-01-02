// SPDX-License-Identifier: GPL-2.0-only
//! The clock chip, which knows the time of day. Linux counterpart:
//! `drivers/rtc/`, cut down to one chip and to reading it. The chip is in
//! `arch/<arch>/rtc.rs`. A machine without one still works.

use crate::arch;
use crate::boot::BootFdt;

/// Finds the clock chip and remembers where it is, for `paging_init` to map.
/// It takes a [`BootFdt`] because the address becomes raw MMIO: a made-up
/// device tree could aim it at any memory. The feature `test-no-rtc` finds
/// nothing.
///
/// # Panics
///
/// After `paging_init`: then the chip would never be mapped.
pub fn probe(fdt: &BootFdt) {
    arch::rtc::probe(fdt)
}

/// The time of day: the seconds since 1970. `None` if the machine has no clock
/// chip that we know, and before `paging_init`.
pub fn read_time() -> Option<u32> {
    arch::rtc::read_time()
}
