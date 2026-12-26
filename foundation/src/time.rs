// SPDX-License-Identifier: GPL-2.0-only
//! The ARM architected timer as the kernel sees it: the virtual timer, its
//! counter and its deadline. Linux counterpart:
//! `drivers/clocksource/arm_arch_timer.c`. The device-tree facts and the
//! control bits are in `klib::drivers::clocksource::arm_arch_timer`.

use crate::arch;
use crate::boot::BootFdt;
use klib::drivers::clocksource::arm_arch_timer::{
    ARCH_TIMER_CTRL_ENABLE, ARCH_TIMER_CTRL_IT_MASK, ARCH_TIMER_CTRL_IT_STAT, TimerError, cntkctl_user_access,
    virt_timer_intid,
};

/// The virtual timer: its counter rate in Hz and its INTID.
#[derive(Debug, Clone, Copy)]
pub struct ArchTimer {
    pub rate: u64,
    pub intid: u32,
}

/// Finds the virtual timer's INTID in the boot device tree, reads the
/// counter rate from `CNTFRQ_EL0` (Linux `arch_timer_of_init`), and prepares
/// this CPU's timer as [`init_secondary`] does.
pub fn init(fdt: &BootFdt) -> Result<ArchTimer, TimerError> {
    let intid = virt_timer_intid(fdt)?;
    let rate = arch::read_cntfrq();
    if rate == 0 {
        return Err(TimerError::ZeroRate);
    }
    init_secondary();
    Ok(ArchTimer { rate, intid })
}

/// Prepares the timer of this CPU: masks it, so an old deadline cannot
/// fire, and closes the timers to EL0 (`arch_timer_starting_cpu`,
/// `arm_arch_timer.c:823`, with `arch_counter_set_user_access`).
pub fn init_secondary() {
    mask();
    arch::write_cntkctl(cntkctl_user_access(arch::read_cntkctl()));
}

/// Masks this CPU's timer until the next [`set_next_event`].
pub(crate) fn mask() {
    arch::write_cntv_ctl(ARCH_TIMER_CTRL_IT_MASK);
}

/// The virtual counter (`__arch_counter_get_cntvct`).
pub fn read_counter() -> u64 {
    arch::read_cntvct()
}

/// Makes the timer fire when the counter reaches `deadline`, and unmasks
/// it (`set_next_event`, `arm_arch_timer.c:612-629`, given an absolute
/// deadline instead of a delta).
pub fn set_next_event(deadline: u64) {
    arch::write_cntv_cval(deadline);
    arch::write_cntv_ctl(ARCH_TIMER_CTRL_ENABLE);
}

/// In the timer's interrupt handler: if the timer has fired, masks it
/// (keeping it enabled) and returns `true`; otherwise `false`, the
/// interrupt was not ours (`timer_handler`, `arm_arch_timer.c:560-574`).
pub fn ack() -> bool {
    let ctl = arch::read_cntv_ctl();
    if ctl & ARCH_TIMER_CTRL_IT_STAT == 0 {
        return false;
    }
    arch::write_cntv_ctl(ctl | ARCH_TIMER_CTRL_IT_MASK);
    true
}
