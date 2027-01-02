// SPDX-License-Identifier: GPL-2.0-only
//! How another CPU gets from the firmware into Rust. Linux counterpart:
//! `struct secondary_data` (`arch/arm64/include/asm/smp.h:90`) and
//! `secondary_startup` with `__secondary_switched`
//! (`arch/arm64/kernel/head.S:361-406`). The CPU's first instructions are in
//! `head.rs`.

use super::{mmu, power};
use crate::mm::kernel_roots;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
pub use klib::firmware::psci::PsciCallError as StartError;

/// What a new CPU needs before it can use the page tables and a stack.
/// `secondary_entry` reads it with the MMU off, straight from memory. The
/// first five are values for the registers with these names.
#[repr(C, align(64))]
pub(super) struct SecondaryData {
    pub(super) sctlr: AtomicU64,
    pub(super) tcr: AtomicU64,
    pub(super) mair: AtomicU64,
    pub(super) ttbr0: AtomicU64,
    pub(super) ttbr1: AtomicU64,
    pub(super) stack_top: AtomicU64,
    /// A `fn() -> !`: the first safe code of the CPU.
    pub(super) entry: AtomicU64,
}

/// One for all: `foundation::smp::cpu_up` starts one CPU at a time, and none
/// any more after one that did not come.
pub(super) static SECONDARY_DATA: SecondaryData = SecondaryData {
    sctlr: AtomicU64::new(0),
    tcr: AtomicU64::new(0),
    mair: AtomicU64::new(0),
    ttbr0: AtomicU64::new(0),
    ttbr1: AtomicU64::new(0),
    stack_top: AtomicU64::new(0),
    entry: AtomicU64::new(0),
};

unsafe extern "C" {
    /// The first instruction of a new CPU (`head.rs`).
    static secondary_entry: u8;
}

/// Asks the firmware to start the CPU that the hardware calls `hwid`, as
/// number `cpu`. It gets this CPU's memory settings, so both see memory in
/// the same way, but the kernel's own low page table, because this CPU may
/// have a program's. It runs `entry` on the stack that ends at `stack_top`. Returns
/// before the CPU has arrived.
///
/// # Safety
///
/// - No other CPU is between this call and `entry`, or may still get there.
/// - `cpu` is a CPU number that no CPU has, and its IRQ stack is made.
/// - `stack_top` is the top of a kernel stack that nothing else uses, and
///   that is never freed.
pub(crate) unsafe fn start_secondary(
    cpu: usize,
    hwid: u64,
    stack_top: u64,
    entry: fn() -> !,
) -> Result<(), StartError> {
    let conduit = power::conduit().ok_or(StartError::NotSupported)?;
    let regs = mmu::registers();
    let data = &SECONDARY_DATA;
    data.sctlr.store(regs.sctlr, Relaxed);
    data.tcr.store(regs.tcr, Relaxed);
    data.mair.store(regs.mair, Relaxed);
    data.ttbr0.store(kernel_roots().low.as_u64(), Relaxed);
    data.ttbr1.store(regs.ttbr1, Relaxed);
    data.stack_top.store(stack_top, Relaxed);
    data.entry.store(entry as usize as u64, Relaxed);
    // The new CPU reads with its caches off. The `dsb` in here also comes
    // before the call, so all that this CPU wrote is there for the new one.
    super::clean_to_memory(&raw const SECONDARY_DATA as u64, size_of::<SecondaryData>() as u64);
    // The image is mapped at its physical address, which is what the firmware
    // wants. Taking the address of an extern static is safe.
    let start = (&raw const secondary_entry) as u64;
    // SAFETY: `secondary_entry` is code for a CPU in the state in which
    // `CPU_ON` starts it, and uses only its context (`cpu`) and
    // `SECONDARY_DATA`, which is complete and in memory. The caller vouches
    // for what is in there.
    unsafe { super::psci::cpu_on(conduit, hwid, start, cpu as u64) }
}

/// A new CPU's first Rust code, on the stack of its idle thread, with
/// interrupts masked (`__secondary_switched`, `head.S:382-406`).
///
/// # Safety
///
/// Only `secondary_entry` may call it, with [`SecondaryData::entry`].
#[unsafe(no_mangle)]
unsafe extern "C" fn __rust_secondary(entry: usize) -> ! {
    // First of all, so that any fault from here on is reported, not a hang.
    super::entry::install();
    super::write_user_tls(0);
    crate::irq::init_secondary();
    // SAFETY: `entry` is `entry as usize` of a `fn() -> !`, which
    // `start_secondary` stored and `secondary_entry` passed on unchanged. A
    // `fn` pointer and `usize` have the same size on this target.
    let entry = unsafe { core::mem::transmute::<usize, fn() -> !>(entry) };
    entry()
}
