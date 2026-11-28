// SPDX-License-Identifier: GPL-2.0-only
//! Turning interrupts on and off on this CPU. Linux counterpart:
//! `include/linux/irqflags.h` (`local_irq_save` and friends), built on
//! `arch/arm64/include/asm/irqflags.h`.

use crate::arch;

/// The interrupt state that [`local_irq_save`] saved. It is neither `Clone`
/// nor `Copy`, so a saved state is restored at most once.
#[must_use = "a saved interrupt state must be given back to local_irq_restore"]
pub struct IrqFlags(u64);

/// Unmasks interrupts on this CPU (Linux: `local_irq_enable`).
pub fn local_irq_enable() {
    arch::local_irq_enable()
}

/// Masks interrupts on this CPU (Linux: `local_irq_disable`).
pub fn local_irq_disable() {
    arch::local_irq_disable()
}

/// Saves the interrupt state, then masks interrupts (Linux:
/// `local_irq_save`). Restoring the saved state, rather than enabling, keeps
/// nesting safe: inner code never turns interrupts on early.
pub fn local_irq_save() -> IrqFlags {
    IrqFlags(arch::local_irq_save())
}

/// Puts back the state from [`local_irq_save`] (Linux: `local_irq_restore`).
pub fn local_irq_restore(flags: IrqFlags) {
    arch::local_irq_restore(flags.0)
}

/// Whether interrupts are masked on this CPU (Linux: `irqs_disabled`).
pub fn irqs_disabled() -> bool {
    arch::irqs_disabled()
}

/// Sleeps until an interrupt arrives (`wfi`). With interrupts masked, a
/// pending interrupt still wakes the CPU, but its handler does not run.
pub fn wait_for_interrupt() {
    arch::wfi()
}
