// SPDX-License-Identifier: GPL-2.0-only
//! Masking interrupts with DAIF. Linux counterpart:
//! `arch/arm64/include/asm/irqflags.h` (the DAIF versions, without pseudo-NMI).
//!
//! The `msr` and `wfi` asm leaves out `nomem`, so the compiler treats each
//! one as a memory barrier and moves no load or store across it (Linux's
//! `barrier()` and `"memory"` clobber).

use core::arch::asm;

/// DAIF.I, the IRQ mask bit (`PSR_I_BIT`, `uapi/asm/ptrace.h:46`).
const PSR_I_BIT: u64 = 0x80;

/// Unmasks IRQ and FIQ (`msr daifclr, #3`, `irqflags.h:23-57`).
pub(crate) fn local_irq_enable() {
    // SAFETY: unmasking only lets interrupts reach the vectors, whose
    // handlers save and restore everything they touch.
    unsafe { asm!("msr daifclr, #3", options(nostack, preserves_flags)) };
}

/// Masks IRQ and FIQ (`msr daifset, #3`).
pub(crate) fn local_irq_disable() {
    // SAFETY: masking interrupts touches no memory and cannot break Rust code.
    unsafe { asm!("msr daifset, #3", options(nostack, preserves_flags)) };
}

/// Reads DAIF (`arch_local_save_flags`).
pub(crate) fn local_save_flags() -> u64 {
    let flags: u64;
    // SAFETY: reading DAIF has no side effects.
    unsafe { asm!("mrs {}, daif", out(reg) flags, options(nostack, preserves_flags)) };
    flags
}

/// Reads DAIF, then masks IRQ and FIQ (`arch_local_irq_save`,
/// `irqflags.h:163-197`).
pub(crate) fn local_irq_save() -> u64 {
    let flags = local_save_flags();
    local_irq_disable();
    flags
}

/// Writes back a DAIF value from [`local_irq_save`] (`arch_local_irq_restore`).
pub(crate) fn local_irq_restore(flags: u64) {
    // SAFETY: `flags` came from DAIF itself, so this only puts back a mask
    // state that this CPU had before; see `local_irq_enable`.
    unsafe { asm!("msr daif, {}", in(reg) flags, options(nostack, preserves_flags)) };
}

/// Whether DAIF.I masks IRQs (`arch_irqs_disabled_flags`).
pub(crate) fn irqs_disabled() -> bool {
    local_save_flags() & PSR_I_BIT != 0
}

/// Waits for an interrupt (`wfi`, Linux `cpu_do_idle`).
pub(crate) fn wait_for_interrupt() {
    // SAFETY: `wfi` only waits; any interrupt it waits for is taken by the
    // vectors and returns here.
    unsafe { asm!("wfi", options(nostack, preserves_flags)) };
}
