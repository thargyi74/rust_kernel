// SPDX-License-Identifier: GPL-2.0-only
//! Machine power control. Linux counterpart: `kernel_power_off`
//! (`kernel/reboot.c:715`) and `pm_power_off`. How the machine does it is in
//! `arch/<arch>/power.rs`.

use crate::arch;
use klib::fdt::Fdt;

pub use crate::arch::power::PowerError;

/// Finds out how the machine is turned off, for [`power_off`].
pub fn init(fdt: &Fdt<'_>) -> Result<(), PowerError> {
    arch::power::init(fdt)
}

/// Powers the machine off. Never returns. If [`init`] has found no way, it
/// halts the CPU instead.
pub fn power_off() -> ! {
    arch::power::power_off()
}
