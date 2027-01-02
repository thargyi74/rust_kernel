// SPDX-License-Identifier: GPL-2.0-only
//! Exception entry and exit: one small stub for each vector, the register
//! frame, and the way to the Rust handlers in `traps.rs`. Linux counterpart:
//! `arch/x86/entry/entry_64.S`, `arch/x86/entry/calling.h` and
//! `early_idt_handler_array` (`arch/x86/kernel/head_64.S:488-505`).
//!
//! The CPU pushes `ss`, `rsp`, `eflags`, `cs`, `rip` and, for some exceptions,
//! an error code. The stub pushes a 0 where there is no error code, and the
//! vector. Then all other registers follow, so a complete [`PtRegs`] is on the
//! stack.
//!
//! Each entry first clears the direction flag and `AC`: a program can set both,
//! and the second would let the kernel touch user memory. After saving, every
//! register is cleared, so that no value of a program is left for the kernel to
//! use by mistake or by speculation.
//!
//! `clac` is no valid instruction on a CPU without SMAP. `Platform::check`
//! refuses such a CPU. If an exception came there before the check, the machine
//! would reset without a report.

use super::cpu::MSR_GS_BASE;
use core::arch::{asm, global_asm};
use core::mem::{offset_of, size_of};
use klib::arch::x86_64::fault::{DOUBLE_FAULT, MACHINE_CHECK, NMI, NR_EXCEPTIONS, has_error_code};

/// The saved registers, in Linux's order (`struct pt_regs`,
/// `arch/x86/include/asm/ptrace.h:103-172`).
#[repr(C)]
pub(crate) struct PtRegs {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rax: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    /// The error code of an exception, or the number of a system call.
    pub orig_rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub eflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

const _: () = assert!(size_of::<PtRegs>() == 168 && offset_of!(PtRegs, orig_rax) == 120);

impl PtRegs {
    /// Whether the CPU was in user mode (`user_mode`, `ptrace.h`).
    pub(crate) fn user_mode(&self) -> bool {
        self.cs & 3 == 3
    }
}

/// One bit for each vector for which the CPU pushes an error code.
const ERROR_CODES: u32 = {
    let mut bits = 0;
    let mut vector = 0;
    while vector < NR_EXCEPTIONS {
        if has_error_code(vector as u8) {
            bits |= 1 << vector;
        }
        vector += 1;
    }
    bits
};

/// The exceptions that can come at any moment, even between the entry from user
/// mode and its `swapgs`. For them the saved `cs` does not say whose `GS` base
/// is loaded.
const ANY_MOMENT: u32 = (1 << NMI) | (1 << DOUBLE_FAULT) | (1 << MACHINE_CHECK);

/// The distance between two stubs.
const STUB_SIZE: u64 = 16;

global_asm!(
    // Makes the frame complete and clears the registers (`PUSH_REGS` and
    // `CLEAR_REGS`, `calling.h:68-125`). The vector is where `rdi` belongs; it
    // moves to `rsi`, the second argument of the handler.
    ".macro save_and_clear_registers",
    "    pushq   %rsi",
    "    movq    8(%rsp), %rsi",
    "    movq    %rdi, 8(%rsp)",
    "    pushq   %rdx",
    "    pushq   %rcx",
    "    pushq   %rax",
    "    pushq   %r8",
    "    pushq   %r9",
    "    pushq   %r10",
    "    pushq   %r11",
    "    pushq   %rbx",
    "    pushq   %rbp",
    "    pushq   %r12",
    "    pushq   %r13",
    "    pushq   %r14",
    "    pushq   %r15",
    "    xorl    %edx, %edx",
    "    xorl    %ecx, %ecx",
    "    xorl    %eax, %eax",
    "    xorl    %r8d, %r8d",
    "    xorl    %r9d, %r9d",
    "    xorl    %r10d, %r10d",
    "    xorl    %r11d, %r11d",
    "    xorl    %ebx, %ebx",
    "    xorl    %ebp, %ebp",
    "    xorl    %r12d, %r12d",
    "    xorl    %r13d, %r13d",
    "    xorl    %r14d, %r14d",
    "    xorl    %r15d, %r15d",
    ".endm",
    //
    ".text",
    ".balign {STUB_SIZE}",
    ".global exception_entries",
    "exception_entries:",
    ".set exception_vector, 0",
    ".rept {NR_EXCEPTIONS}",
    "    .balign {STUB_SIZE}, 0xcc",
    "    .if (({ERROR_CODES} >> exception_vector) & 1) == 0",
    "    pushq   $0",
    "    .endif",
    "    pushq   $exception_vector",
    "    .if (({ANY_MOMENT} >> exception_vector) & 1) == 0",
    "    jmp     exception_common",
    "    .else",
    "    jmp     any_moment_common",
    "    .endif",
    "    .set exception_vector, exception_vector + 1",
    ".endr",
    //
    // Every other exception (`error_entry`, `entry_64.S`). The handler gets the
    // frame and the vector. The call wants a stack aligned to 16 bytes, and the
    // frame has 168, so `rbx` keeps the frame's address.
    "exception_common:",
    "    cld",
    "    clac",
    "    save_and_clear_registers",
    "    testb   $3, {CS}(%rsp)",
    "    jz      2f",
    "    swapgs",
    "2:  movq    %rsp, %rdi",
    "    movq    %rsp, %rbx",
    "    andq    $-16, %rsp",
    "    call    exception_handler",
    "    movq    %rbx, %rsp",
    // Back to the kernel code that the exception came from. The handler does
    // not return for one from user mode; that way out comes with Task 13.
    "    popq    %r15",
    "    popq    %r14",
    "    popq    %r13",
    "    popq    %r12",
    "    popq    %rbp",
    "    popq    %rbx",
    "    popq    %r11",
    "    popq    %r10",
    "    popq    %r9",
    "    popq    %r8",
    "    popq    %rax",
    "    popq    %rcx",
    "    popq    %rdx",
    "    popq    %rsi",
    "    popq    %rdi",
    "    addq    $8, %rsp",
    "    iretq",
    //
    // NMI, double fault and machine check (`paranoid_entry`,
    // `entry_64.S:868`): the kernel's `GS` base is a high address, so its top
    // bit says whether it is the one in use. They never return.
    "any_moment_common:",
    "    cld",
    "    clac",
    "    save_and_clear_registers",
    "    movl    ${MSR_GS_BASE}, %ecx",
    "    rdmsr",
    "    testl   %edx, %edx",
    "    js      2f",
    "    swapgs",
    "2:  movq    %rsp, %rdi",
    "    andq    $-16, %rsp",
    "    call    any_moment_handler",
    "    ud2",
    ".purgem save_and_clear_registers",
    STUB_SIZE = const STUB_SIZE,
    NR_EXCEPTIONS = const NR_EXCEPTIONS,
    ERROR_CODES = const ERROR_CODES,
    ANY_MOMENT = const ANY_MOMENT,
    CS = const offset_of!(PtRegs, cs),
    MSR_GS_BASE = const MSR_GS_BASE,
    options(att_syntax),
);

unsafe extern "C" {
    /// The first stub: only its address is used.
    static exception_entries: u8;
}

/// Where the CPU must go for the exception `vector`, which is below
/// [`NR_EXCEPTIONS`].
pub(super) fn exception_entry(vector: u8) -> u64 {
    // Taking the address of an extern static is safe; we never read through it.
    (&raw const exception_entries) as u64 + u64::from(vector) * STUB_SIZE
}

/// The stack pointer.
pub(crate) fn current_sp() -> u64 {
    let sp: u64;
    // SAFETY: reading `rsp` has no side effects and touches no memory.
    unsafe { asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    sp
}
