// SPDX-License-Identifier: GPL-2.0-only
//! Machine power control. Linux counterpart: `kernel_power_off`
//! (`kernel/reboot.c:715`) and `pm_power_off`. How the machine does it is in
//! `arch/<arch>/power.rs`.

use crate::arch;
use crate::platform::Platform;

pub use crate::arch::power::PowerError;

/// Finds out how the machine is turned off, for [`power_off`].
pub fn init(platform: &Platform) -> Result<(), PowerError> {
    arch::power::init(platform)
}

/// Powers the machine off. Never returns. If [`init`] has found no way, it
/// halts the CPU instead.
pub fn power_off() -> ! {
    arch::power::power_off()
}
