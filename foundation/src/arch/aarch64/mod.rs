// SPDX-License-Identifier: GPL-2.0-only
//! ARM64 (AArch64). Linux counterpart: `arch/arm64/`.

mod arch_timer;
mod boot;
mod entry;
mod head;
mod irqflags;
mod mmu;
mod paging;
mod psci;
mod traps;

use core::arch::asm;

pub(crate) use arch_timer::{
    read_cntfrq, read_cntkctl, read_cntv_ctl, read_cntvct, write_cntkctl, write_cntv_ctl, write_cntv_cval,
};
pub(crate) use entry::enter_user;
pub(crate) use irqflags::{
    irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save, wfi,
};
pub(crate) use mmu::mmu_enabled;
pub(crate) use paging::{enable_paging, image_layout};
pub(crate) use psci::system_off;

pub const NAME: &str = "aarch64";

/// The exception level the CPU is running at (0–3), from `CurrentEL[3:2]`.
pub(crate) fn current_el() -> u8 {
    let el: u64;
    // SAFETY: reading CurrentEL has no side effects and touches no memory.
    unsafe { asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack, preserves_flags)) };
    ((el >> 2) & 3) as u8
}

/// Stops this CPU for good: waits for events forever (Linux: `cpu_park_loop`).
pub(crate) fn halt() -> ! {
    loop {
        // SAFETY: `wfe` only waits for an event; it touches no memory.
        unsafe { asm!("wfe", options(nomem, nostack, preserves_flags)) };
    }
}

/// Makes code just written to `[start, start + len)` (through any alias)
/// visible to instruction fetch: clean each data-cache line to the point
/// of unification, then invalidate the instruction cache. Linux
/// `caches_clean_inval_pou` (`arch/arm64/mm/cache.S:28-43`, `:55-58`) does
/// the same but invalidates the instruction cache line by line (`ic ivau`);
/// we invalidate all of it once, as `icache_inval_all_pou` does
/// (`asm/cacheflush.h:134-141`), with `ic iallu` (this CPU only) instead of
/// its `ic ialluis`, because there is one CPU until M7.
///
/// QEMU models no caches, so no scenario can catch a missing step here.
pub(crate) fn sync_icache(start: u64, len: u64) {
    let ctr: u64;
    // SAFETY: reading CTR_EL0 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    // DminLine (bits 19:16): log2 of the smallest data-cache line, in words.
    let line = 4u64 << ((ctr >> 16) & 0xf);
    let end = start.saturating_add(len);
    let mut addr = start & !(line - 1);
    while addr < end {
        // SAFETY: `dc cvau` writes a dirty line back to the point of
        // unification; it changes no memory contents. The caller wrote the
        // range, so it is mapped.
        unsafe { asm!("dc cvau, {}", in(reg) addr, options(nostack, preserves_flags)) };
        addr += line;
    }
    // SAFETY: barriers and an instruction-cache invalidate change no memory;
    // the `dsb` orders the cleans before the invalidate, the second `dsb`
    // waits for it, and the `isb` drops instructions already fetched.
    unsafe { asm!("dsb ish", "ic iallu", "dsb ish", "isb", options(nostack, preserves_flags)) };
}

/// A breakpoint with immediate 0x123, for the `fault` scenario.
#[cfg(feature = "test-hooks")]
pub(crate) fn breakpoint() {
    // SAFETY: `brk` raises a synchronous exception, which
    // `el1h_64_sync_handler` reports as "Oops - BRK" before the panic powers
    // off; it touches no memory itself.
    unsafe { asm!("brk #0x123", options(nomem, nostack)) };
}
