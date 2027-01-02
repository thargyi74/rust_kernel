// SPDX-License-Identifier: GPL-2.0-only
//! Exception entry and exit: the vector table, the register frame and the
//! stubs that call the Rust handlers in `traps.rs`. Linux counterpart:
//! `arch/arm64/kernel/entry.S` (`kernel_ventry`, `kernel_entry`,
//! `kernel_exit`, the `vectors` table at `entry.S:513-533` and
//! `entry_handler`) and `struct pt_regs` (`arch/arm64/include/asm/ptrace.h`).
//!
//! Every exception saves `x0`–`x30`, the interrupted `sp`, `pc` (ELR) and
//! `pstate` (SPSR) in a [`PtRegs`] frame on the current kernel stack, calls
//! a handler with a pointer to it, and returns through `kernel_exit`, which
//! reloads everything from the frame and runs `eret`. User mode is reached
//! only through `ret_to_user`: from an EL0 exception, or from
//! `ret_from_fork` with the frame that `start_thread` wrote.

use super::this_cpu;
use core::arch::{asm, global_asm};
use core::mem::{offset_of, size_of};
use klib::cpumask::NR_CPUS;

/// The saved registers (Linux `struct pt_regs`, `ptrace.h:154-170`, cut down
/// to what M3 uses). The assembly gets its offsets from `offset_of!`, as
/// Linux's assembly gets them from `asm-offsets.c:72-81`, so the two cannot
/// disagree.
#[repr(C)]
pub(crate) struct PtRegs {
    /// `x0`–`x30`; `regs[30]` is the link register.
    pub regs: [u64; 31],
    /// The `sp` of the interrupted code: `SP_EL0` from EL0, the kernel `sp`
    /// before the frame from EL1.
    pub sp: u64,
    /// Where `eret` returns to (`ELR_EL1`).
    pub pc: u64,
    /// The PSTATE `eret` restores (`SPSR_EL1`).
    pub pstate: u64,
    /// `x0` as the system call saw it; `regs[0]` gets the result.
    pub orig_x0: u64,
    /// The system-call number, or `NO_SYSCALL` (-1) (`ptrace.h:93`).
    pub syscallno: u64,
}

impl PtRegs {
    /// The first frame of a user program: every register 0, `pc` and `sp`
    /// as given, EL0t with all of DAIF clear, and no system call
    /// (`start_thread`, `processor.h:339-345`).
    pub(crate) fn user(pc: u64, sp: u64) -> Self {
        PtRegs { regs: [0; 31], sp, pc, pstate: PSR_MODE_EL0T, orig_x0: 0, syscallno: NO_SYSCALL }
    }

    /// The number of the system call (`x8` at the `svc`).
    pub(super) fn syscall_nr(&self) -> u64 {
        self.syscallno
    }

    /// The six arguments of the system call: `x0`–`x5`.
    pub(super) fn syscall_args(&self) -> [u64; 6] {
        core::array::from_fn(|i| self.regs[i])
    }

    /// The result of the system call goes to `x0`.
    pub(super) fn set_return(&mut self, v: i64) {
        self.regs[0] = v as u64;
    }
}

/// PSTATE for EL0 with `SP_EL0` and nothing masked (`uapi/asm/ptrace.h:32`).
const PSR_MODE_EL0T: u64 = 0;

/// `syscallno` when the frame is not a system call (`ptrace.h:93`).
pub(super) const NO_SYSCALL: u64 = u64::MAX;

/// Linux's `THREAD_SHIFT`: every kernel stack, the boot stack too, is
/// `THREAD_SIZE` long and aligned to twice that, so this bit of a valid
/// `sp` is 0.
const STACK_SHIFT: u32 = klib::mm::layout::THREAD_SHIFT;

/// The size of the stack that reports a stack overflow, as a power of two.
/// Each CPU has one.
const OVERFLOW_STACK_SHIFT: usize = 14;
const OVERFLOW_STACK_SIZE: usize = 1 << OVERFLOW_STACK_SHIFT;

// `add sp, sp, #N, lsl #12` in `kernel_ventry` can add only whole 4 KiB.
const _: () = assert!(OVERFLOW_STACK_SIZE.is_multiple_of(1 << 12));

// `sp` must stay 16-byte aligned after `sub sp, sp, #PT_REGS_SIZE`
// (`ptrace.h:173`).
const _: () = assert!(size_of::<PtRegs>() == 288);
const _: () = assert!(size_of::<PtRegs>().is_multiple_of(16));

global_asm!(
    // `kernel_entry el` (`entry.S:197-333`, only what we need): save the
    // general registers in pairs; from EL0, zero them so user values cannot
    // steer the kernel's speculation (`clear_gp_regs`, `:221`); then save
    // lr, the interrupted sp, ELR and SPSR.
    ".macro kernel_entry el",
    "    stp     x0, x1, [sp, #16 * 0]",
    "    stp     x2, x3, [sp, #16 * 1]",
    "    stp     x4, x5, [sp, #16 * 2]",
    "    stp     x6, x7, [sp, #16 * 3]",
    "    stp     x8, x9, [sp, #16 * 4]",
    "    stp     x10, x11, [sp, #16 * 5]",
    "    stp     x12, x13, [sp, #16 * 6]",
    "    stp     x14, x15, [sp, #16 * 7]",
    "    stp     x16, x17, [sp, #16 * 8]",
    "    stp     x18, x19, [sp, #16 * 9]",
    "    stp     x20, x21, [sp, #16 * 10]",
    "    stp     x22, x23, [sp, #16 * 11]",
    "    stp     x24, x25, [sp, #16 * 12]",
    "    stp     x26, x27, [sp, #16 * 13]",
    "    stp     x28, x29, [sp, #16 * 14]",
    "    .if \\el == 0",
    "    .irp n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29",
    "    mov     x\\n, xzr",
    "    .endr",
    "    mrs     x21, sp_el0",
    "    .else",
    "    add     x21, sp, #{PT_REGS_SIZE}",
    "    .endif",
    "    mrs     x22, elr_el1",
    "    mrs     x23, spsr_el1",
    "    stp     x30, x21, [sp, #{S_LR}]",
    "    stp     x22, x23, [sp, #{S_PC}]",
    "    .if \\el == 0",
    // Only a real `svc` sets a number (`NO_SYSCALL`, `entry.S:308`).
    "    mov     x21, #-1",
    "    str     x21, [sp, #{S_SYSCALLNO}]",
    "    .endif",
    ".endm",
    //
    // `kernel_exit el` (`entry.S:335-457`): load ELR and SPSR (and, back to
    // EL0, the user sp) from the frame, reload x0–x30, free the frame, eret.
    // First mask all of DAIF, as Linux's `local_daif_mask` does before it
    // returns (`entry-common.c:58`, `:124`): a handler in safe code may have
    // unmasked, and an interrupt taken after the `msr elr_el1` below would
    // overwrite ELR and SPSR. `cargo xtask test` checks this instruction.
    // `dsb nsh; isb` after `eret` is Linux's `sb` fallback
    // (`assembler.h:100-108`): cortex-a72 has no FEAT_SB.
    ".macro kernel_exit el",
    "    msr     daifset, #0xf",
    "    ldp     x21, x22, [sp, #{S_PC}]",
    "    .if \\el == 0",
    "    ldr     x23, [sp, #{S_SP}]",
    "    msr     sp_el0, x23",
    "    .endif",
    "    msr     elr_el1, x21",
    "    msr     spsr_el1, x22",
    "    ldp     x0, x1, [sp, #16 * 0]",
    "    ldp     x2, x3, [sp, #16 * 1]",
    "    ldp     x4, x5, [sp, #16 * 2]",
    "    ldp     x6, x7, [sp, #16 * 3]",
    "    ldp     x8, x9, [sp, #16 * 4]",
    "    ldp     x10, x11, [sp, #16 * 5]",
    "    ldp     x12, x13, [sp, #16 * 6]",
    "    ldp     x14, x15, [sp, #16 * 7]",
    "    ldp     x16, x17, [sp, #16 * 8]",
    "    ldp     x18, x19, [sp, #16 * 9]",
    "    ldp     x20, x21, [sp, #16 * 10]",
    "    ldp     x22, x23, [sp, #16 * 11]",
    "    ldp     x24, x25, [sp, #16 * 12]",
    "    ldp     x26, x27, [sp, #16 * 13]",
    "    ldp     x28, x29, [sp, #16 * 14]",
    "    ldr     x30, [sp, #{S_LR}]",
    "    add     sp, sp, #{PT_REGS_SIZE}",
    "    eret",
    "    dsb     nsh",
    "    isb",
    ".endm",
    //
    // One 128-byte vector slot (`kernel_ventry`, `entry.S:39-101`, without
    // the trampoline part): reserve the frame and branch to the stub. The
    // `.org` makes the assembler fail if a slot grows past 128 bytes
    // (`entry.S:100`).
    //
    // Before that, Linux's overflow check (`entry.S:57-67`), which needs no
    // spare register: `x0` and `sp` briefly hold each other's sum. Bit
    // STACK_SHIFT of a valid kernel `sp` is 0 (kernel.ld aligns the stack to
    // twice its size). If it is 1, `sp` has run into the guard below the
    // stack: stash `sp` and `x0` in two EL0 registers (the program that
    // used them never runs again), switch to this CPU's overflow stack and
    // report. Only `x0` and `sp` are free, so `sp` does part of the sum:
    // the stack of CPU n ends at `overflow_stack + (n + 1) * SIZE`. Linux's
    // "already on the overflow stack" check is left out: `handle_bad_stack`
    // never returns, and `FATAL` bounds any re-entry.
    ".macro kernel_ventry el, ht, regsize, label",
    "    .balign 128",
    ".Lventry_start\\@:",
    "    sub     sp, sp, #{PT_REGS_SIZE}",
    "    add     sp, sp, x0",               // sp' = sp + x0
    "    sub     x0, sp, x0",               // x0' = sp' - x0 = sp
    "    tbnz    x0, #{STACK_SHIFT}, 0f",
    "    sub     x0, sp, x0",               // x0'' = sp' - x0' = x0
    "    sub     sp, sp, x0",               // sp'' = sp' - x0 = sp
    "    b       el\\el\\ht\\()_\\regsize\\()_\\label",
    "0:  msr     tpidr_el0, x0",            // the sp, minus the frame
    "    sub     x0, sp, x0",
    "    msr     tpidrro_el0, x0",          // the original x0
    "    adrp    x0, overflow_stack",
    "    add     x0, x0, :lo12:overflow_stack",
    "    mov     sp, x0",
    "    mrs     x0, tpidr_el1",
    "    lsl     x0, x0, #{OVERFLOW_STACK_SHIFT}",
    "    add     sp, sp, x0",
    "    add     sp, sp, #{OVERFLOW_STACK_PAGES}, lsl #12",
    "    b       __bad_stack",
    "    .org    .Lventry_start\\@ + 128",
    ".endm",
    //
    // A stub that calls its Rust handler (`entry_handler`, `entry.S:564-598`).
    ".macro entry_handler el, ht, regsize, label",
    "el\\el\\ht\\()_\\regsize\\()_\\label:",
    "    kernel_entry \\el",
    "    mov     x0, sp",
    "    bl      el\\el\\ht\\()_\\regsize\\()_\\label\\()_handler",
    "    .if \\el == 0",
    "    b       ret_to_user",
    "    .else",
    "    b       ret_to_kernel",
    "    .endif",
    ".endm",
    //
    // A stub for a vector M3 never expects. `unhandled_handler` gets the slot
    // index for its message and never returns.
    ".macro entry_unhandled el, ht, regsize, label, index",
    "el\\el\\ht\\()_\\regsize\\()_\\label:",
    "    kernel_entry \\el",
    "    mov     x0, sp",
    "    mov     x1, #\\index",
    "    bl      unhandled_handler",
    "    b       .",
    ".endm",
    //
    // The table: 16 slots in Linux's order (`entry.S:513-533`), 2 KiB
    // aligned as VBAR_EL1 requires.
    ".section .text.vectors, \"ax\"",
    ".balign 2048",
    ".global vectors",
    "vectors:",
    "    kernel_ventry 1, t, 64, sync",
    "    kernel_ventry 1, t, 64, irq",
    "    kernel_ventry 1, t, 64, fiq",
    "    kernel_ventry 1, t, 64, error",
    "    kernel_ventry 1, h, 64, sync",
    "    kernel_ventry 1, h, 64, irq",
    "    kernel_ventry 1, h, 64, fiq",
    "    kernel_ventry 1, h, 64, error",
    "    kernel_ventry 0, t, 64, sync",
    "    kernel_ventry 0, t, 64, irq",
    "    kernel_ventry 0, t, 64, fiq",
    "    kernel_ventry 0, t, 64, error",
    "    kernel_ventry 0, t, 32, sync",
    "    kernel_ventry 0, t, 32, irq",
    "    kernel_ventry 0, t, 32, fiq",
    "    kernel_ventry 0, t, 32, error",
    //
    ".text",
    "    entry_unhandled 1, t, 64, sync, 0",
    "    entry_unhandled 1, t, 64, irq, 1",
    "    entry_unhandled 1, t, 64, fiq, 2",
    "    entry_unhandled 1, t, 64, error, 3",
    "    entry_handler   1, h, 64, sync",
    "    entry_handler   1, h, 64, irq",
    "    entry_unhandled 1, h, 64, fiq, 6",
    "    entry_unhandled 1, h, 64, error, 7",
    "    entry_handler   0, t, 64, sync",
    "    entry_handler   0, t, 64, irq",
    "    entry_unhandled 0, t, 64, fiq, 10",
    "    entry_unhandled 0, t, 64, error, 11",
    "    entry_unhandled 0, t, 32, sync, 12",
    "    entry_unhandled 0, t, 32, irq, 13",
    "    entry_unhandled 0, t, 32, fiq, 14",
    "    entry_unhandled 0, t, 32, error, 15",
    //
    // The two ways back (`ret_to_kernel`, `ret_to_user`, `entry.S:600-611`).
    // `ret_from_fork` (process.rs) leaves through `ret_to_user` too.
    "ret_to_kernel:",
    "    kernel_exit 1",
    ".global ret_to_user",
    "ret_to_user:",
    "    kernel_exit 0",
    //
    // On the overflow stack (`__bad_stack`, `entry.S:535-561`): restore x0,
    // save the registers, put the real sp into the frame, and report.
    "__bad_stack:",
    "    mrs     x0, tpidrro_el0",
    "    sub     sp, sp, #{PT_REGS_SIZE}",
    "    kernel_entry 1",
    "    mrs     x0, tpidr_el0",
    "    add     x0, x0, #{PT_REGS_SIZE}",
    "    str     x0, [sp, #{S_SP}]",
    "    mov     x0, sp",
    "    bl      handle_bad_stack",
    "    b       .",
    //
    // `__call_on_irq_stack(arg, f, stack_top)` (`call_on_irq_stack`,
    // `entry.S:868-896`, without the shadow call stack and the DAIF steps:
    // our IRQ handlers run with all of DAIF masked). A frame record keeps
    // lr, and x29 (callee-saved) keeps the old sp across the call.
    ".global __call_on_irq_stack",
    "__call_on_irq_stack:",
    "    stp     x29, x30, [sp, #-16]!",
    "    mov     x29, sp",
    "    mov     sp, x2",
    "    blr     x1",
    "    mov     sp, x29",
    "    ldp     x29, x30, [sp], #16",
    "    ret",
    //
    // The overflow stacks, one after the other by CPU number, in .bss
    // (Linux: the per-CPU `overflow_stack`, 4 KiB, `memory.h:142`; our
    // debug-build panic path needs more).
    ".section .bss.overflow_stack, \"aw\", %nobits",
    ".balign 16",
    ".global overflow_stack",
    "overflow_stack:",
    "    .space {OVERFLOW_STACK_SIZE} * {NR_CPUS}",
    ".text",
    PT_REGS_SIZE = const size_of::<PtRegs>(),
    S_LR = const offset_of!(PtRegs, regs) + 30 * 8,
    S_SP = const offset_of!(PtRegs, sp),
    S_PC = const offset_of!(PtRegs, pc),
    S_SYSCALLNO = const offset_of!(PtRegs, syscallno),
    STACK_SHIFT = const STACK_SHIFT,
    OVERFLOW_STACK_SHIFT = const OVERFLOW_STACK_SHIFT,
    OVERFLOW_STACK_SIZE = const OVERFLOW_STACK_SIZE,
    OVERFLOW_STACK_PAGES = const OVERFLOW_STACK_SIZE >> 12,
    NR_CPUS = const NR_CPUS,
);

// `stp x30, x21, [sp, #S_LR]` stores `sp` right after `regs[30]`, and
// `stp x22, x23, [sp, #S_PC]` stores `pstate` right after `pc`.
const _: () = assert!(offset_of!(PtRegs, sp) == offset_of!(PtRegs, regs) + 31 * 8);
const _: () = assert!(offset_of!(PtRegs, pstate) == offset_of!(PtRegs, pc) + 8);

unsafe extern "C" {
    /// The assembly above: runs `f(arg)` with `sp = stack_top`.
    fn __call_on_irq_stack(arg: u64, f: extern "C" fn(u64), stack_top: u64);
    /// The table above.
    static vectors: u8;
    /// The overflow stacks above: the lowest byte of CPU 0's.
    static overflow_stack: u8;
}

/// Where this CPU's overflow stack lies, for the bad-stack report.
pub(crate) fn overflow_stack_range() -> (u64, u64) {
    // Taking the address of an extern static is safe; we never read through it.
    let bottom = (&raw const overflow_stack) as u64 + (this_cpu() * OVERFLOW_STACK_SIZE) as u64;
    (bottom, bottom + OVERFLOW_STACK_SIZE as u64)
}

/// Runs `f(arg)` on the stack whose top is `stack_top`, then returns to
/// the current stack (Linux `call_on_irq_stack`, `entry.S:868-896`).
///
/// # Safety
///
/// - `stack_top` is the 16-byte aligned top of a mapped kernel stack
///   (`THREAD_SIZE` long and `THREAD_ALIGN` aligned, so the entry code's
///   overflow check works on it) that nothing else uses while `f` runs.
/// - Interrupts are masked, and stay so until this returns, so no second
///   interrupt can start on the same stack.
pub(crate) unsafe fn call_on_irq_stack(arg: u64, f: extern "C" fn(u64), stack_top: u64) {
    // SAFETY: the caller vouches for the stack and the masked interrupts.
    // The call follows the C ABI: `__call_on_irq_stack` saves fp and lr in
    // a frame record on this stack, keeps the old sp in x29 (callee-saved,
    // so `f` preserves it) and restores both before it returns.
    unsafe { __call_on_irq_stack(arg, f, stack_top) }
}

/// The current stack pointer.
pub(crate) fn current_sp() -> u64 {
    let sp: u64;
    // SAFETY: reading sp has no side effects and touches no memory.
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    sp
}

/// Points `VBAR_EL1` at the table (Linux: `msr vbar_el1` in `head.S:225`).
pub(crate) fn install() {
    // Taking the address of an extern static is safe; we never read through it.
    let table = (&raw const vectors) as u64;
    // SAFETY: `vectors` is a complete, 2 KiB-aligned vector table in the
    // kernel image whose stubs save and restore every register they use.
    // Writing VBAR_EL1 only changes where later exceptions go; the `isb`
    // makes that take effect before the next instruction. At EL2 it is
    // harmless: EL2 exceptions use VBAR_EL2.
    unsafe { asm!("msr vbar_el1, {}", "isb", in(reg) table, options(nostack, preserves_flags)) };
}
