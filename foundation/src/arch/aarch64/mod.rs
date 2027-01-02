// SPDX-License-Identifier: GPL-2.0-only
//! ARM64 (AArch64). Linux counterpart: `arch/arm64/`.

mod boot;
mod entry;
mod fpsimd;
mod gic;
mod head;
pub(crate) mod irqchip;
mod irqflags;
mod mmu;
mod paging;
pub(crate) mod platform;
pub(crate) mod power;
mod process;
mod psci;
pub(crate) mod rtc;
mod signal;
mod smp;
#[cfg(feature = "test-hooks")]
pub(crate) mod testing;
pub(crate) mod timer;
mod traps;
mod uaccess;
pub(crate) mod uart;

use core::arch::asm;
use klib::arch::aarch64::smp::MPIDR_HWID_BITMASK;

pub use boot::BootInfo;
pub(crate) use entry::{call_on_irq_stack, current_sp};
pub(crate) use fpsimd::{fpsimd_load_state, fpsimd_save_state};
pub(crate) use irqflags::{
    irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save, wait_for_interrupt,
};
use mmu::mmu_enabled;
pub(crate) use paging::{
    MAX_DEVICES, TOP_LEVEL_IS_COPIED, device_ranges, devices_mapped, enable_paging, image_layout, image_to_phys,
    image_to_virt, init_user_root, load_kernel_table, load_user_table,
};
pub(crate) use entry::PtRegs;
pub(crate) use process::{CpuContext, cpu_switch_to, kernel_thread_context, read_user_tls, tls_thread_switch, write_user_tls};
pub(crate) use process::{fork_thread_context, start_thread, task_pt_regs};
pub use signal::UserRegs;
pub use smp::StartError;
pub(crate) use smp::start_secondary;
pub(crate) use timer::{counter_rate, read_counter};
pub(crate) use traps::{FaultDetail, show_user_fault};
pub(crate) use uaccess::{copy_from_user, copy_to_user};

pub const NAME: &str = "aarch64";

/// The exception level the CPU is running at (0–3), from `CurrentEL[3:2]`.
pub(crate) fn current_el() -> u8 {
    let el: u64;
    // SAFETY: reading CurrentEL has no side effects and touches no memory.
    unsafe { asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack, preserves_flags)) };
    ((el >> 2) & 3) as u8
}

/// `ID_AA64MMFR1_EL1`: PAN in bits 23:20, HAFDBS (hardware access and
/// dirty flags) in bits 3:0 (`arch/arm64/tools/sysreg`).
fn read_id_aa64mmfr1() -> u64 {
    let v: u64;
    // SAFETY: reading an ID register has no side effects and touches no memory.
    unsafe { asm!("mrs {}, id_aa64mmfr1_el1", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// This CPU's name in the hardware: `MPIDR_EL1` without the other bits
/// (Linux `read_cpuid_mpidr`, `asm/cputype.h`).
pub(crate) fn hw_cpu_id() -> u64 {
    let v: u64;
    // SAFETY: reading an ID register has no side effects and touches no memory.
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v & MPIDR_HWID_BITMASK
}

/// What kind of CPU this is: `MIDR_EL1` (Linux `read_cpuid_id`).
pub(crate) fn cpu_model() -> u64 {
    let v: u64;
    // SAFETY: reading an ID register has no side effects and touches no memory.
    unsafe { asm!("mrs {}, midr_el1", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v & 0xffff_ffff
}

/// This CPU's number, from `TPIDR_EL1`: `primary_entry` put 0 there, and
/// `secondary_entry` the number that the firmware passed on. User mode can
/// neither read nor write the register.
pub(crate) fn this_cpu() -> usize {
    let cpu: usize;
    // SAFETY: reading TPIDR_EL1 has no side effects and touches no memory.
    // The asm is not `pure`, so the compiler reads the register again each
    // time: after a thread switch the answer may be another one.
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) cpu, options(nomem, nostack, preserves_flags)) };
    cpu
}

/// Whether read-modify-write atomics can be trusted. With the MMU off all
/// memory is Device memory, where they are unreliable on real hardware.
pub(crate) fn atomics_ready() -> bool {
    mmu_enabled()
}

/// Whether `paging_init` has loaded the kernel's tables. Before that the MMU
/// is off.
pub(crate) fn kernel_tables_loaded() -> bool {
    mmu_enabled()
}

/// Stops this CPU for good: waits for events forever (Linux: `cpu_park_loop`).
pub(crate) fn halt() -> ! {
    loop {
        // SAFETY: `wfe` only waits for an event; it touches no memory.
        unsafe { asm!("wfe", options(nomem, nostack, preserves_flags)) };
    }
}

/// The size of the smallest data-cache line, in bytes: `CTR_EL0.DminLine`
/// (bits 19:16) is the log2 of its words.
fn dcache_line_size() -> u64 {
    let ctr: u64;
    // SAFETY: reading CTR_EL0 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    4 << ((ctr >> 16) & 0xf)
}

/// Writes `[start, start + len)` back from the data cache to memory, and
/// drops it from the cache, for a CPU that reads it with its caches off
/// (Linux `dcache_clean_inval_poc`, `arch/arm64/mm/cache.S`). When this
/// returns, that and all earlier writes are done. The range must be mapped.
///
/// QEMU models no caches, so no scenario can catch a missing step here.
fn clean_to_memory(start: u64, len: u64) {
    let line = dcache_line_size();
    let end = start.saturating_add(len);
    let mut addr = start & !(line - 1);
    while addr < end {
        // SAFETY: `dc civac` changes no memory contents: it writes a dirty
        // line back before it drops it.
        unsafe { asm!("dc civac, {}", in(reg) addr, options(nostack, preserves_flags)) };
        addr += line;
    }
    // SAFETY: a barrier only; it changes no memory and no register.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// Makes code just written to `[start, start + len)` (through any alias)
/// visible to instruction fetch: clean each data-cache line to the point
/// of unification, then invalidate the instruction cache. Linux
/// `caches_clean_inval_pou` (`arch/arm64/mm/cache.S:28-43`, `:55-58`) does
/// the same but invalidates the instruction cache line by line (`ic ivau`);
/// we invalidate all of it once, on every CPU (`ic ialluis`), as
/// `icache_inval_all_pou` does (`asm/cacheflush.h:135-142`): the program may
/// run on another CPU next.
///
/// QEMU models no caches, so no scenario can catch a missing step here.
pub(crate) fn sync_icache(start: u64, len: u64) {
    let line = dcache_line_size();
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
    unsafe { asm!("dsb ish", "ic ialluis", "dsb ish", "isb", options(nostack, preserves_flags)) };
}

/// Makes a new valid table entry visible to the table walker before the
/// next access (Linux `emit_pte_barriers`, `asm/pgtable.h:43-60`): the
/// `dsb` orders the store before later walks, the `isb` drops any
/// "invalid" translation already in the pipeline.
pub(crate) fn pte_barrier() {
    // SAFETY: barriers only; they change no memory and no register.
    unsafe { asm!("dsb ishst", "isb", options(nostack, preserves_flags)) };
}

/// Every write before it comes before every write after it, for the other
/// CPUs and for devices (Linux `smp_wmb`).
pub(crate) fn smp_wmb() {
    // SAFETY: a barrier only; it changes no memory and no register.
    unsafe { asm!("dmb ishst", options(nostack, preserves_flags)) };
}

/// Every read before it comes before everything after it (Linux `smp_rmb`).
pub(crate) fn smp_rmb() {
    // SAFETY: a barrier only; it changes no memory and no register.
    unsafe { asm!("dmb ishld", options(nostack, preserves_flags)) };
}

/// Orders the zeroing of a new page table before the store of the
/// descriptor that links it in, so that a table walk never sees old bytes
/// through the new descriptor (Linux `smp_wmb()` in `__pte_alloc_kernel`,
/// `mm/memory.c:470`, and `pmd_install`).
pub(crate) fn table_publish_barrier() {
    // SAFETY: a barrier only; it changes no memory and no register.
    unsafe { asm!("dmb ishst", options(nostack, preserves_flags)) };
}

/// Flushes the TLB for every page of `[start, start + size)` of the
/// kernel's `TTBR1` half, after their entries were cleared (Linux
/// `flush_tlb_kernel_range`, `asm/tlbflush.h:651-670`). Linux uses
/// `vaale1is`, last level only; `vaae1is` also drops walk-cache entries,
/// so it is never weaker. The operand is `VA[55:12]` in bits 43:0, as
/// `__TLBI_VADDR` builds it (`tlbflush.h:50-56`).
pub(crate) fn flush_tlb_kernel_range(start: u64, size: u64) {
    // SAFETY: a barrier; it changes no memory.
    unsafe { asm!("dsb ishst", options(nostack, preserves_flags)) };
    let mut va = start & !(klib::mm::addr::PAGE_SIZE - 1);
    let end = start.saturating_add(size);
    while va < end {
        let op = (va >> 12) & ((1 << 44) - 1);
        // SAFETY: a TLB invalidate by address drops cached translations
        // only; the next access walks the tables again.
        unsafe { asm!("tlbi vaae1is, {}", in(reg) op, options(nostack, preserves_flags)) };
        va += klib::mm::addr::PAGE_SIZE;
    }
    // SAFETY: barriers: wait for the invalidates, then refetch.
    unsafe { asm!("dsb ish", "isb", options(nostack, preserves_flags)) };
}

/// Drops the cached translations of the user pages in `[start, end)`, both
/// page-aligned, after their entries were cleared, on every CPU (Linux
/// `flush_tlb_range`, `asm/tlbflush.h`): after `vfork`, the parent's CPU may
/// still know a page that the child unmaps. `vale1is` drops the last level
/// only, so the pages' tables must stay. The ASID in bits 63:48 is 0, the only
/// one we use. When this returns, no access of any CPU goes through the old
/// entries any more, and the pages may be freed.
pub(crate) fn flush_tlb_user_range(start: u64, end: u64) {
    // SAFETY: a barrier; it changes no memory. It makes the cleared entries
    // visible to the walkers.
    unsafe { asm!("dsb ishst", options(nostack, preserves_flags)) };
    let mut va = start;
    while va < end {
        let op = (va >> 12) & ((1 << 44) - 1);
        // SAFETY: a TLB invalidate by address changes no memory; the next
        // access walks the tables again.
        unsafe { asm!("tlbi vale1is, {}", in(reg) op, options(nostack, preserves_flags)) };
        va += klib::mm::addr::PAGE_SIZE;
    }
    // SAFETY: barriers: the `dsb` waits until every CPU has done the
    // invalidates, and the `isb` drops what is already in this CPU's pipeline.
    unsafe { asm!("dsb ish", "isb", options(nostack, preserves_flags)) };
}
