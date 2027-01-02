// SPDX-License-Identifier: GPL-2.0-only
//! The counter, and the EL1 virtual timer that makes the tick. Linux
//! counterpart: `drivers/clocksource/arm_arch_timer.c`, and for the registers
//! `arch/arm64/include/asm/arch_timer.h` (`arch_timer_reg_write_cp15`,
//! `arch_timer_reg_read_cp15`, `arch_timer_get_cntfrq`,
//! `arch_timer_read_cntvct_el0`, `arch_timer_get_cntkctl`,
//! `arch_timer_set_cntkctl`). The device-tree facts and the control bits are
//! in `klib::drivers::clocksource::arm_arch_timer`.
//!
//! On ARM64 the timer compares with the counter itself, so both have one
//! rate.
//!
//! The asm leaves out `nomem`, so the compiler moves no load or store
//! across a timer register access.

use crate::platform::Platform;
use core::arch::asm;
use core::fmt;
pub use klib::drivers::clocksource::arm_arch_timer::TimerError;
use klib::drivers::clocksource::arm_arch_timer::{
    ARCH_TIMER_CTRL_ENABLE, ARCH_TIMER_CTRL_IT_MASK, ARCH_TIMER_CTRL_IT_STAT, Rate, cntkctl_user_access,
    virt_timer_intid,
};

/// What the kernel's messages call the timer.
pub const NAME: &str = "arch_timer";

/// Finds the virtual timer's INTID in the boot device tree, checks the
/// counter rate in `CNTFRQ_EL0` (Linux `arch_timer_of_init`), and prepares
/// this CPU's timer as [`init_secondary`] does. Returns the INTID.
pub(crate) fn init(platform: &Platform) -> Result<u32, TimerError> {
    let intid = virt_timer_intid(platform.fdt())?;
    if counter_rate() == 0 {
        return Err(TimerError::ZeroRate);
    }
    init_secondary();
    Ok(intid)
}

/// Hands the boot line about the timer to `out` (Linux `arch_timer_banner`).
pub(crate) fn describe(out: &mut dyn FnMut(fmt::Arguments<'_>)) {
    out(format_args!("{NAME}: cp15 timer running at {} (virt).", Rate(counter_rate())));
}

/// Prepares the timer of this CPU: masks it, so an old deadline cannot
/// fire, and closes the timers to EL0 (`arch_timer_starting_cpu`,
/// `arm_arch_timer.c:823`, with `arch_counter_set_user_access`).
pub(crate) fn init_secondary() {
    mask();
    write_cntkctl(cntkctl_user_access(read_cntkctl()));
}

/// Masks this CPU's timer until the next [`set_next_event`].
pub(crate) fn mask() {
    write_cntv_ctl(ARCH_TIMER_CTRL_IT_MASK);
}

/// Makes the timer fire when the counter reaches `deadline`, and unmasks
/// it (`set_next_event`, `arm_arch_timer.c:612-629`, given an absolute
/// deadline instead of a delta).
pub(crate) fn set_next_event(deadline: u64) {
    write_cntv_cval(deadline);
    write_cntv_ctl(ARCH_TIMER_CTRL_ENABLE);
}

/// In the timer's interrupt handler: if the timer has fired, masks it
/// (keeping it enabled) and returns `true`; otherwise `false`, the
/// interrupt was not ours (`timer_handler`, `arm_arch_timer.c:560-574`).
pub(crate) fn ack() -> bool {
    let ctl = read_cntv_ctl();
    if ctl & ARCH_TIMER_CTRL_IT_STAT == 0 {
        return false;
    }
    write_cntv_ctl(ctl | ARCH_TIMER_CTRL_IT_MASK);
    true
}

/// The counter's frequency in Hz, set by firmware (`arch_timer_get_cntfrq`,
/// `arch_timer.h:154-157`).
pub(crate) fn counter_rate() -> u64 {
    let f: u64;
    // SAFETY: reading CNTFRQ_EL0 has no side effects.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) f, options(nostack, preserves_flags)) };
    f
}

/// The virtual counter. The `isb` keeps the read from happening before
/// earlier instructions (`arch_timer_read_cntvct_el0`, `arch_timer.h:77-87`).
pub(crate) fn read_counter() -> u64 {
    let c: u64;
    // SAFETY: `isb` and reading CNTVCT_EL0 have no side effects.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) c, options(nostack, preserves_flags)) };
    c
}

/// The virtual timer's control register (`arch_timer_reg_read_cp15`).
fn read_cntv_ctl() -> u64 {
    let v: u64;
    // SAFETY: reading CNTV_CTL_EL0 has no side effects.
    unsafe { asm!("mrs {}, cntv_ctl_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// Writes the control register, then `isb` so the change takes effect at
/// once (`arch_timer_reg_write_cp15`, `arch_timer.h:114-119`).
fn write_cntv_ctl(v: u64) {
    // SAFETY: the timer's control bits only enable, mask or report its
    // interrupt, whose handler the kernel installs before enabling it.
    unsafe { asm!("msr cntv_ctl_el0, {}", "isb", in(reg) v, options(nostack, preserves_flags)) };
}

/// Writes the compare value: the counter value at which the timer fires
/// (`arch_timer_reg_write_cp15`, `arch_timer.h:120-122`).
fn write_cntv_cval(v: u64) {
    // SAFETY: setting the deadline touches no memory; see `write_cntv_ctl`.
    unsafe { asm!("msr cntv_cval_el0, {}", in(reg) v, options(nostack, preserves_flags)) };
}

/// What EL0 may do with the counters and timers (`arch_timer_get_cntkctl`,
/// `arch_timer.h:159-162`).
fn read_cntkctl() -> u64 {
    let v: u64;
    // SAFETY: reading CNTKCTL_EL1 has no side effects.
    unsafe { asm!("mrs {}, cntkctl_el1", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// Sets what EL0 may do with the counters and timers, then `isb`
/// (`arch_timer_set_cntkctl`, `arch_timer.h:164-168`).
fn write_cntkctl(v: u64) {
    // SAFETY: CNTKCTL_EL1 only decides which counter and timer registers
    // EL0 may use and whether an event stream runs; it touches no memory.
    unsafe { asm!("msr cntkctl_el1, {}", "isb", in(reg) v, options(nostack, preserves_flags)) };
}
