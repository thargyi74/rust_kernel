// SPDX-License-Identifier: GPL-2.0-only
//! The user-copy routines and the exception table. Linux counterpart:
//! `arch/arm64/lib/copy_from_user.S`, `copy_to_user.S` (`ldtrb`/`sttrb`,
//! `copy_from_user.S:24`, `:64-81`), `_asm_extable` and `fixup_exception`
//! (`arch/arm64/mm/extable.c:95`).
//!
//! `LDTR`/`STTR` load and store with EL0's rights, even at EL1: a kernel
//! address faults, because its pages have no `PTE_USER`. Each of these
//! instructions has an `__ex_table` entry, so a fault on it resumes at a
//! fix-up that returns the bytes not copied, and the copy fails cleanly.

use core::arch::global_asm;
use klib::arch::aarch64::extable::{ExEntry, search};

global_asm!(
    // `__arch_copy_from_user(to, from, n)`: x0 = kernel destination, x1 =
    // user source, x2 = bytes. Returns the bytes not copied: 0, or, after a
    // fault, the count left from the faulting byte on. A byte loop: our
    // copies are short, and Linux's word loop is an optimisation.
    ".text",
    ".global __arch_copy_from_user",
    "__arch_copy_from_user:",
    "    cbz     x2, .Lcfu_done",
    ".Lcfu_loop:",
    ".Lcfu_user:",
    "    ldtrb   w3, [x1]",
    "    strb    w3, [x0], #1",
    "    add     x1, x1, #1",
    "    subs    x2, x2, #1",
    "    b.ne    .Lcfu_loop",
    ".Lcfu_done:",
    "    mov     x0, x2",
    "    ret",
    // Each offset is relative to its own field (`.` moves on between the
    // two `.long`s), as Linux's `__ASM_EXTABLE_RAW` (`asm-extable.h`).
    ".pushsection __ex_table, \"a\"",
    ".balign 4",
    ".long   .Lcfu_user - .",
    ".long   .Lcfu_done - .",
    ".popsection",
    //
    // `__arch_copy_to_user(to, from, n)`: x0 = user destination, x1 =
    // kernel source, x2 = bytes. Same return value.
    ".global __arch_copy_to_user",
    "__arch_copy_to_user:",
    "    cbz     x2, .Lctu_done",
    ".Lctu_loop:",
    "    ldrb    w3, [x1], #1",
    ".Lctu_user:",
    "    sttrb   w3, [x0]",
    "    add     x0, x0, #1",
    "    subs    x2, x2, #1",
    "    b.ne    .Lctu_loop",
    ".Lctu_done:",
    "    mov     x0, x2",
    "    ret",
    ".pushsection __ex_table, \"a\"",
    ".balign 4",
    ".long   .Lctu_user - .",
    ".long   .Lctu_done - .",
    ".popsection",
);

unsafe extern "C" {
    fn __arch_copy_from_user(to: *mut u8, from: u64, n: u64) -> u64;
    fn __arch_copy_to_user(to: u64, from: *const u8, n: u64) -> u64;
    /// The table's bounds, from kernel.ld.
    static __start___ex_table: ExEntry;
    static __stop___ex_table: ExEntry;
}

/// Copies `n` bytes from user address `from` to `to` with `LDTRB`, and
/// returns the bytes not copied.
///
/// # Safety
///
/// - `to` is valid for `n` bytes of writes, and nothing else reads or
///   writes them meanwhile.
/// - `[from, from + n)` lies below `TASK_SIZE` (`access_ok`), so a fault
///   there is a user fault, which the fault handler fixes up; any other
///   fault would be a kernel oops.
pub(crate) unsafe fn copy_from_user(to: *mut u8, from: u64, n: u64) -> u64 {
    // SAFETY: the caller vouches for `to` and for `from`'s range. The loads
    // use EL0's rights, so they read only memory a user program may read.
    // The routine follows the C ABI and clobbers only x0–x3; a fault
    // resumes at its fix-up, which returns like the normal end.
    unsafe { __arch_copy_from_user(to, from, n) }
}

/// Copies `n` bytes from `from` to user address `to` with `STTRB`, and
/// returns the bytes not copied.
///
/// # Safety
///
/// - `from` is valid for `n` bytes of reads.
/// - `[to, to + n)` lies below `TASK_SIZE` (`access_ok`), as for
///   [`copy_from_user`].
pub(crate) unsafe fn copy_to_user(to: u64, from: *const u8, n: u64) -> u64 {
    // SAFETY: the caller vouches for `from` and for `to`'s range. The
    // stores use EL0's rights, so they write only pages a user program may
    // write, which hold no kernel data. As in `copy_from_user`.
    unsafe { __arch_copy_to_user(to, from, n) }
}

/// The fix-up for a fault at `pc`, if the exception table has one (Linux
/// `fixup_exception`, `arch/arm64/mm/extable.c:95`, from
/// `__do_kernel_fault`, `fault.c:418`).
pub(crate) fn search_exception_tables(pc: u64) -> Option<u64> {
    // Taking the address of an extern static is safe; we never read through it.
    let start = (&raw const __start___ex_table) as u64;
    let stop = (&raw const __stop___ex_table) as u64;
    let n = (stop.saturating_sub(start) / size_of::<ExEntry>() as u64) as usize;
    // SAFETY: kernel.ld puts every `__ex_table` entry, and nothing else,
    // between the two symbols, 8-byte aligned, inside the read-only part
    // of the image, which nothing writes. Each entry is two `.long`s, the
    // layout of the `#[repr(C)]` `ExEntry`.
    let table = unsafe { core::slice::from_raw_parts(start as usize as *const ExEntry, n) };
    search(table, start, pc)
}
