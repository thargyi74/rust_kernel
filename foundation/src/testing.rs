// SPDX-License-Identifier: GPL-2.0-only
//! Faults on purpose, for the QEMU scenarios (feature `test-hooks`).
//! Linux counterpart: the crash tests of `drivers/misc/lkdtm/bugs.c`.

use crate::arch;

/// The faults that only this architecture has.
pub use crate::arch::testing::*;

/// Runs a breakpoint instruction in the kernel.
pub fn breakpoint() {
    arch::testing::breakpoint()
}

/// Aims the console at an address where nothing is, so the next console write
/// faults, and so does the report of that fault.
pub fn break_console() {
    crate::console::set_base_unchecked(arch::testing::BROKEN_CONSOLE)
}

/// Reads the virtual address `0xffff_ff00_0000_0000`. No table maps it: it
/// is a kernel address, but in none of the kernel's areas. So the read takes a
/// translation fault, which the kernel fault report turns into an oops and
/// a panic.
pub fn read_unmapped() -> u64 {
    // SAFETY: the read faults, so it never completes and never returns
    // a value; the fault report panics and powers off. It writes nothing.
    unsafe { (0xffff_ff00_0000_0000_usize as *const u64).read_volatile() }
}
