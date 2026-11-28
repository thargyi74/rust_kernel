// SPDX-License-Identifier: GPL-2.0-only
//! The EL1 virtual timer's system registers. Linux counterpart:
//! `arch/arm64/include/asm/arch_timer.h` (`arch_timer_reg_write_cp15`,
//! `arch_timer_reg_read_cp15`, `arch_timer_get_cntfrq`,
//! `arch_timer_read_cntvct_el0`).
//!
//! The asm leaves out `nomem`, so the compiler moves no load or store
//! across a timer register access.

use core::arch::asm;

/// The counter's frequency in Hz, set by firmware (`arch_timer_get_cntfrq`,
/// `arch_timer.h:154-157`).
pub(crate) fn read_cntfrq() -> u64 {
    let f: u64;
    // SAFETY: reading CNTFRQ_EL0 has no side effects.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) f, options(nostack, preserves_flags)) };
    f
}

/// The virtual counter. The `isb` keeps the read from happening before
/// earlier instructions (`arch_timer_read_cntvct_el0`, `arch_timer.h:77-87`).
pub(crate) fn read_cntvct() -> u64 {
    let c: u64;
    // SAFETY: `isb` and reading CNTVCT_EL0 have no side effects.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) c, options(nostack, preserves_flags)) };
    c
}

/// The virtual timer's control register (`arch_timer_reg_read_cp15`).
pub(crate) fn read_cntv_ctl() -> u64 {
    let v: u64;
    // SAFETY: reading CNTV_CTL_EL0 has no side effects.
    unsafe { asm!("mrs {}, cntv_ctl_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// Writes the control register, then `isb` so the change takes effect at
/// once (`arch_timer_reg_write_cp15`, `arch_timer.h:114-119`).
pub(crate) fn write_cntv_ctl(v: u64) {
    // SAFETY: the timer's control bits only enable, mask or report its
    // interrupt, whose handler the kernel installs before enabling it.
    unsafe { asm!("msr cntv_ctl_el0, {}", "isb", in(reg) v, options(nostack, preserves_flags)) };
}

/// Writes the compare value: the counter value at which the timer fires
/// (`arch_timer_reg_write_cp15`, `arch_timer.h:120-122`).
pub(crate) fn write_cntv_cval(v: u64) {
    // SAFETY: setting the deadline touches no memory; see `write_cntv_ctl`.
    unsafe { asm!("msr cntv_cval_el0, {}", in(reg) v, options(nostack, preserves_flags)) };
}
