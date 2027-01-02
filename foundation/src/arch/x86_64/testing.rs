// SPDX-License-Identifier: GPL-2.0-only
//! x86-64's part of the faults on purpose (feature `test-hooks`). Linux
//! counterpart: the crash tests of `drivers/misc/lkdtm/bugs.c`.

use core::arch::asm;

/// A console "port" that is none. [`broken_console`] reads this address for
/// it: a write to a wrong I/O port would only be lost. No table maps it.
pub(crate) const BROKEN_CONSOLE: usize = 0xffff_ff00_0000_0000;

/// What a write to the console does when its port is `base`, and that is no
/// port.
pub(crate) fn broken_console(base: usize) {
    if base == BROKEN_CONSOLE {
        // SAFETY: the read faults, so it never completes. The second fault
        // report powers the machine off. It writes nothing.
        unsafe { (base as *const u8).read_volatile() };
    }
}

/// A breakpoint, for the scenario `fault`.
pub(crate) fn breakpoint() {
    // SAFETY: `int3` raises an exception, which `exception_handler` reports
    // before the panic powers off; it touches no memory itself.
    unsafe { asm!("int3", options(nomem, nostack)) };
}

/// Reads the first address above the lower half. It is not canonical, so the
/// CPU does not even look into the page tables: this is a general protection
/// fault, not a page fault.
pub fn read_noncanonical() -> u64 {
    let v: u64;
    // SAFETY: the read faults, so it never completes; the report panics and
    // powers off. It writes nothing. In asm, because the compiler may take such
    // an address for a mistake.
    unsafe { asm!("mov {}, [{}]", out(reg) v, in(reg) 0x0000_8000_0000_0000_u64, options(nostack, preserves_flags, readonly)) };
    v
}
