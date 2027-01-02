// SPDX-License-Identifier: GPL-2.0-only
//! Masking interrupts with `RFLAGS.IF`. Linux counterpart:
//! `arch/x86/include/asm/irqflags.h`.
//!
//! The asm leaves out `nomem`, so the compiler moves no load or store across it
//! (Linux's `"memory"` clobber).

use core::arch::asm;

/// `RFLAGS.IF`: interrupts can arrive (`processor-flags.h:25`).
const X86_EFLAGS_IF: u64 = 1 << 9;

/// Lets interrupts in (`native_irq_enable`).
pub(crate) fn local_irq_enable() {
    // SAFETY: the handlers in the IDT save and restore everything they touch.
    unsafe { asm!("sti", options(nostack)) };
}

/// Masks interrupts (`native_irq_disable`).
pub(crate) fn local_irq_disable() {
    // SAFETY: masking interrupts touches no memory and cannot break Rust code.
    unsafe { asm!("cli", options(nostack)) };
}

/// Reads `RFLAGS` (`native_save_fl`).
fn local_save_flags() -> u64 {
    let flags: u64;
    // SAFETY: this pushes the flags and takes them off the stack again.
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags
}

/// Reads `RFLAGS`, then masks interrupts (`arch_local_irq_save`).
pub(crate) fn local_irq_save() -> u64 {
    let flags = local_save_flags();
    local_irq_disable();
    flags
}

/// Lets interrupts in again if they were on in `flags`, from
/// [`local_irq_save`] (`arch_local_irq_restore`).
pub(crate) fn local_irq_restore(flags: u64) {
    if flags & X86_EFLAGS_IF != 0 {
        local_irq_enable();
    } else {
        local_irq_disable();
    }
}

/// Whether interrupts are masked (`arch_irqs_disabled`).
pub(crate) fn irqs_disabled() -> bool {
    local_save_flags() & X86_EFLAGS_IF == 0
}

/// Waits for an interrupt (`native_safe_halt`). Unlike ARM64's `wfi`, `hlt`
/// waits forever if interrupts are masked. So they come in here for the time of
/// the wait, and the handler runs before this returns. `sti` lets the first one
/// in only after the next instruction, so none is missed between the two.
pub(crate) fn wait_for_interrupt() {
    let masked = irqs_disabled();
    // SAFETY: see `local_irq_enable`; `hlt` only waits.
    unsafe { asm!("sti", "hlt", options(nostack)) };
    if masked {
        local_irq_disable();
    }
}
