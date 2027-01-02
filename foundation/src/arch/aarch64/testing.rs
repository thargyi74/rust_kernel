// SPDX-License-Identifier: GPL-2.0-only
//! ARM64's part of the faults on purpose (feature `test-hooks`). Linux
//! counterpart: the crash tests of `drivers/misc/lkdtm/bugs.c`.

use core::arch::asm;

/// A console address whose next write takes a synchronous external abort:
/// 4 GiB, where QEMU `virt` with 512 MiB of RAM has nothing. The write
/// first reads a register there; it never writes memory.
pub(crate) const BROKEN_CONSOLE: usize = 0x1_0000_0000;

/// A breakpoint with immediate 0x123, for the `fault` scenario.
pub(crate) fn breakpoint() {
    // SAFETY: `brk` raises a synchronous exception, which
    // `el1h_64_sync_handler` reports as "Oops - BRK" before the panic powers
    // off; it touches no memory itself.
    unsafe { asm!("brk #0x123", options(nomem, nostack)) };
}

/// Reads physical address 4 GiB with the MMU off. QEMU `virt` with 512 MiB
/// of RAM has nothing there, so the read takes a synchronous external abort.
pub fn read_bus_error() -> u64 {
    // SAFETY: the read faults, so it never completes and never returns a
    // value; the report panics and powers off. It writes nothing.
    unsafe { (0x1_0000_0000_usize as *const u64).read_volatile() }
}
