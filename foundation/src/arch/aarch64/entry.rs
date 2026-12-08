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
//! reloads everything from the frame and runs `eret`.
//!
//! [`enter_user`] runs a user program: `__run_user` saves the kernel's
//! callee-saved registers in [`KERNEL_CONTEXT`] (as `cpu_switch_to` does,
//! `entry.S:817-844`) and leaves through `ret_to_user`. When the EL0
//! handler ends the run, the EL0 sync stub reloads that context and returns
//! to `enter_user`'s caller.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::mem::{offset_of, size_of};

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
    /// `x0` as the system call saw it; `regs[0]` gets the result (Part 3).
    #[allow(dead_code)] // first read by the system-call path in Part 3
    pub orig_x0: u64,
    /// The system-call number, or `NO_SYSCALL` (-1) (`ptrace.h:93`).
    #[allow(dead_code)] // first read by the system-call path in Part 3
    pub syscallno: u64,
}

impl PtRegs {
    /// The first frame of a user program: every register 0, `pc` and `sp`
    /// as given, EL0t with all of DAIF clear, and no system call
    /// (`start_thread`, `processor.h:339-344`).
    fn user(pc: u64, sp: u64) -> Self {
        PtRegs { regs: [0; 31], sp, pc, pstate: PSR_MODE_EL0T, orig_x0: 0, syscallno: NO_SYSCALL }
    }
}

/// PSTATE for EL0 with `SP_EL0` and nothing masked (`uapi/asm/ptrace.h:32`).
const PSR_MODE_EL0T: u64 = 0;

/// `syscallno` when the frame is not a system call (`ptrace.h:93`).
const NO_SYSCALL: u64 = u64::MAX;

/// The callee-saved registers of the kernel code that started a user
/// program (Linux `struct cpu_context`, `processor.h:136-150`).
#[repr(C)]
struct CpuContext {
    /// `x19`–`x28`.
    regs: [u64; 10],
    fp: u64,
    sp: u64,
    pc: u64,
}

/// Where `__run_user` keeps the kernel's context while a user program
/// runs. Only the assembly reads and writes it. One CPU until M7.
#[repr(transparent)]
struct KernelContext(UnsafeCell<CpuContext>);

// SAFETY: only `__run_user` (writing, with IRQ and FIQ masked) and
// `.Lend_user_run` (reading, with all of DAIF masked) touch the context, on
// the only CPU. They run one after the other, because `enter_user` requires
// that no other run is in progress (`run_user` checks this with its
// `RUNNING` flag). No Rust code makes a reference into it.
unsafe impl Sync for KernelContext {}

static KERNEL_CONTEXT: KernelContext =
    KernelContext(UnsafeCell::new(CpuContext { regs: [0; 10], fp: 0, sp: 0, pc: 0 }));

/// Linux's `THREAD_SHIFT`: every kernel stack, the boot stack too, is
/// `THREAD_SIZE` long and aligned to twice that, so this bit of a valid
/// `sp` is 0.
const STACK_SHIFT: u32 = klib::mm::layout::THREAD_SHIFT;

/// The size of the stack that reports a stack overflow.
const OVERFLOW_STACK_SIZE: usize = 16 * 1024;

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
    // stack: stash `sp` and `x0` in two EL0 registers we do not use yet,
    // switch to the overflow stack and report. Linux's "already on the
    // overflow stack" check is left out: `handle_bad_stack` never returns,
    // and `FATAL` bounds any re-entry.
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
    "    adrp    x0, overflow_stack_top",
    "    add     x0, x0, :lo12:overflow_stack_top",
    "    mov     sp, x0",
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
    //
    // The EL0 sync stub. Its handler returns 0 to go back to EL0 and
    // nonzero when the program has ended (exit, or a fatal fault): then
    // reload the kernel context that `__run_user` saved and return to its
    // caller, with DAIF still masked. The frame left on the stack is
    // dropped with the rest of the program's state.
    "el0t_64_sync:",
    "    kernel_entry 0",
    "    mov     x0, sp",
    "    bl      el0t_64_sync_handler",
    "    cbnz    x0, .Lend_user_run",
    "    b       ret_to_user",
    ".Lend_user_run:",
    "    adrp    x8, {KERNEL_CONTEXT}",
    "    add     x8, x8, :lo12:{KERNEL_CONTEXT}",
    "    ldp     x19, x20, [x8], #16",
    "    ldp     x21, x22, [x8], #16",
    "    ldp     x23, x24, [x8], #16",
    "    ldp     x25, x26, [x8], #16",
    "    ldp     x27, x28, [x8], #16",
    "    ldp     x29, x9, [x8], #16",
    "    ldr     lr, [x8]",
    "    mov     sp, x9",
    "    ret",
    "    entry_handler   0, t, 64, irq",
    "    entry_unhandled 0, t, 64, fiq, 10",
    "    entry_unhandled 0, t, 64, error, 11",
    "    entry_unhandled 0, t, 32, sync, 12",
    "    entry_unhandled 0, t, 32, irq, 13",
    "    entry_unhandled 0, t, 32, fiq, 14",
    "    entry_unhandled 0, t, 32, error, 15",
    //
    // The two ways back (`ret_to_kernel`, `ret_to_user`, `entry.S:600-611`).
    "ret_to_kernel:",
    "    kernel_exit 1",
    "ret_to_user:",
    "    kernel_exit 0",
    //
    // `__run_user(frame)`, called with IRQ and FIQ masked (`kernel_exit`
    // masks the rest before it loads ELR and SPSR): save the callee-saved
    // registers, sp and lr in KERNEL_CONTEXT (as `cpu_switch_to` does,
    // `entry.S:817-844`), copy the first user frame (x0) onto this stack
    // and leave through `ret_to_user`. After the `eret`, SP_EL1 is the sp
    // saved here, so every EL0 exception builds its frame just below it,
    // where the kernel keeps nothing.
    ".global __run_user",
    "__run_user:",
    "    adrp    x8, {KERNEL_CONTEXT}",
    "    add     x8, x8, :lo12:{KERNEL_CONTEXT}",
    "    mov     x9, sp",
    "    stp     x19, x20, [x8], #16",
    "    stp     x21, x22, [x8], #16",
    "    stp     x23, x24, [x8], #16",
    "    stp     x25, x26, [x8], #16",
    "    stp     x27, x28, [x8], #16",
    "    stp     x29, x9, [x8], #16",
    "    str     lr, [x8]",
    "    sub     sp, sp, #{PT_REGS_SIZE}",
    "    mov     x9, sp",
    "    mov     x10, #({PT_REGS_SIZE} / 16)",
    "1:  ldp     x11, x12, [x0], #16",
    "    stp     x11, x12, [x9], #16",
    "    subs    x10, x10, #1",
    "    b.ne    1b",
    "    b       ret_to_user",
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
    // The overflow stack, in .bss (Linux: `overflow_stack`, 4 KiB,
    // `memory.h:142`; our debug-build panic path needs more).
    ".section .bss.overflow_stack, \"aw\", %nobits",
    ".balign 16",
    ".global overflow_stack",
    "overflow_stack:",
    "    .space {OVERFLOW_STACK_SIZE}",
    ".global overflow_stack_top",
    "overflow_stack_top:",
    ".text",
    PT_REGS_SIZE = const size_of::<PtRegs>(),
    S_LR = const offset_of!(PtRegs, regs) + 30 * 8,
    S_SP = const offset_of!(PtRegs, sp),
    S_PC = const offset_of!(PtRegs, pc),
    S_SYSCALLNO = const offset_of!(PtRegs, syscallno),
    STACK_SHIFT = const STACK_SHIFT,
    OVERFLOW_STACK_SIZE = const OVERFLOW_STACK_SIZE,
    KERNEL_CONTEXT = sym KERNEL_CONTEXT,
);

// The assembly walks `CpuContext` in this order with 16-byte steps.
const _: () = assert!(offset_of!(CpuContext, fp) == 10 * 8);
const _: () = assert!(offset_of!(CpuContext, sp) == offset_of!(CpuContext, fp) + 8);
const _: () = assert!(offset_of!(CpuContext, pc) == offset_of!(CpuContext, sp) + 8);

// `stp x30, x21, [sp, #S_LR]` stores `sp` right after `regs[30]`, and
// `stp x22, x23, [sp, #S_PC]` stores `pstate` right after `pc`.
const _: () = assert!(offset_of!(PtRegs, sp) == offset_of!(PtRegs, regs) + 31 * 8);
const _: () = assert!(offset_of!(PtRegs, pstate) == offset_of!(PtRegs, pc) + 8);

unsafe extern "C" {
    /// The assembly above: starts the user program whose first frame is
    /// `frame`, and returns when the EL0 sync handler ends the run.
    fn __run_user(frame: *const PtRegs);
    /// The assembly above: runs `f(arg)` with `sp = stack_top`.
    fn __call_on_irq_stack(arg: u64, f: extern "C" fn(u64), stack_top: u64);
    /// The table above.
    static vectors: u8;
    /// The overflow stack above: its lowest byte and one past its top.
    static overflow_stack: u8;
    static overflow_stack_top: u8;
}

/// Where the overflow stack lies, for the bad-stack report.
pub(crate) fn overflow_stack_range() -> (u64, u64) {
    // Taking the address of an extern static is safe; we never read through it.
    ((&raw const overflow_stack) as u64, (&raw const overflow_stack_top) as u64)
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

/// Runs a user program from `pc` with its stack at `sp`, at EL0, and
/// returns when the EL0 sync handler ends the run (`exit`, or a fault that
/// kills the program). Linux reaches EL0 through `start_thread` and
/// `ret_to_user`; it has a task to come back to, and we save one context.
///
/// The thread registers are cleared first, as `tls_thread_flush` does for
/// a new program (`process.c:253-257`, from `flush_thread`); the overflow
/// check also uses them as scratch, only on its way to a fatal report.
///
/// # Safety
///
/// - No other run is in progress: there is one `KERNEL_CONTEXT`, and a
///   second `__run_user` would overwrite the first one's saved context.
/// - IRQ and FIQ are masked, and stay so until this returns.
/// - `pc` and `sp` lie in the user window, which is mapped for EL0.
///
/// `time::init` should have closed the timers to EL0 (`CNTKCTL_EL1`)
/// first; that is not a memory-safety rule, only a working tick.
pub(crate) unsafe fn enter_user(pc: u64, sp: u64) {
    let frame = PtRegs::user(pc, sp);
    // SAFETY: TPIDR_EL0 and TPIDRRO_EL0 hold nothing the kernel needs (the
    // overflow check writes them only on its way to a fatal report).
    unsafe { asm!("msr tpidr_el0, xzr", "msr tpidrro_el0, xzr", options(nomem, nostack, preserves_flags)) };
    // SAFETY: `frame` is a complete first frame: EL0t, so the `eret` drops
    // to EL0 and cannot resume kernel code at a made-up address; `pc` and
    // `sp` lie in the user window (caller). IRQ and FIQ are masked (caller),
    // so nothing runs between saving the context and the `eret`, and no
    // other run is in progress (caller), so `KERNEL_CONTEXT` is ours. The
    // call follows the C ABI: `__run_user` saves the callee-saved registers,
    // sp and lr, and `.Lend_user_run` restores them before returning here,
    // so the call clobbers only caller-saved registers. The user program
    // cannot reach this stack: EL0 exceptions build their frames below the
    // saved sp, and the user mappings hold no kernel memory.
    unsafe { __run_user(&frame) };
}
