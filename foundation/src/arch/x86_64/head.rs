// SPDX-License-Identifier: GPL-2.0-only
//! The first instructions: from the bootloader's 32-bit mode to Rust. Linux
//! counterpart: `pvh_start_xen` (`arch/x86/platform/pvh/head.S:29-175`) and
//! `startup_64` (`arch/x86/kernel/head_64.S`).
//!
//! The bootloader finds the entry through a note in the ELF file. It enters in
//! 32-bit protected mode with flat segments, paging and interrupts off, and
//! the address of the start info in `ebx`. There is no stack.
//!
//! The early tables map the first 4 GiB three times: at 0, because this code
//! runs there until it jumps up; in the linear map, so that physical addresses
//! can be used from the first line of Rust on; and, for the image, its first
//! 2 GiB at the top of the address space (M8 plan, Decision 4). `paging_init`
//! replaces them.

use super::cpu::{CPU_LOCAL, EFER_LME, EFER_NX, MSR_EFER, MSR_GS_BASE, MSR_KERNEL_GS_BASE};
use super::uart::COM1;
use core::arch::global_asm;
use klib::arch::x86_64::desc::{GDT_ENTRIES, KERNEL_CS, KERNEL_DS, code_segment, data_segment};
use klib::arch::x86_64::layout::{IMAGE_OFFSET, PAGE_OFFSET};
use klib::mm::layout::THREAD_SIZE;

/// The first GDT: the kernel's two segments. Each CPU gets its own, with the
/// same two in it, in `desc.rs`.
static EARLY_GDT: [u64; GDT_ENTRIES] = {
    let mut gdt = [0; GDT_ENTRIES];
    gdt[KERNEL_CS as usize / 8] = code_segment(false);
    gdt[KERNEL_DS as usize / 8] = data_segment(false);
    gdt
};

/// An entry for another table, or with [`LARGE_PAGE`] for 2 MiB of memory:
/// present and writable. Code runs from these pages, so they are executable.
const TABLE: u32 = 0x003;
const LARGE_PAGE: u32 = 0x083;
/// The entry of the top-level table where the linear map starts.
const LINEAR_SLOT: u64 = (PAGE_OFFSET >> 39) & 511;

global_asm!(
    // The note: the sizes of name and value, the type
    // `XEN_ELFNOTE_PHYS32_ENTRY` (`include/xen/interface/elfnote.h:197`), the
    // name, and the physical address of the entry.
    ".pushsection .note.Xen, \"a\", @note",
    "    .balign 4",
    "    .long   4",
    "    .long   8",
    "    .long   18",
    "    .asciz  \"Xen\"",
    "    .quad   pvh_start - {IMAGE_OFFSET}",
    ".popsection",
    //
    // The seven tables, in this order: the top level, the level below it for
    // low addresses and the linear map, the same for the image, and the four
    // with the 2 MiB entries.
    ".pushsection .bss.early_tables, \"aw\", @nobits",
    "    .balign 4096",
    "early_tables:",
    "    .skip   7 * 4096",
    ".popsection",
    //
    ".pushsection .rodata.early_gdt, \"a\", @progbits",
    "    .balign 8",
    "early_gdt_low:",
    "    .word   {GDT_ENTRIES} * 8 - 1",
    "    .long   {EARLY_GDT} - {IMAGE_OFFSET}",
    "    .balign 8",
    "early_gdt_high:",
    "    .word   {GDT_ENTRIES} * 8 - 1",
    "    .quad   {EARLY_GDT}",
    ".popsection",
    //
    ".pushsection .text.head, \"ax\", @progbits",
    ".code32",
    ".global pvh_start",
    "pvh_start:",
    "    cld",
    // `cpuid` overwrites ebx, so the start info goes to ebp.
    "    movl    %ebx, %ebp",
    // Can the CPU run 64-bit code?
    "    movl    $0x80000000, %eax",
    "    cpuid",
    "    cmpl    $0x80000001, %eax",
    "    jb      9f",
    "    movl    $0x80000001, %eax",
    "    cpuid",
    "    btl     $29, %edx",
    "    jnc     9f",
    // Bit 20 says whether there is NX.
    "    movl    %edx, %esi",
    //
    // Clear .bss. The early tables are in it.
    "    movl    $(__bss_start - {IMAGE_OFFSET}), %edi",
    "    movl    $(__bss_end - {IMAGE_OFFSET}), %ecx",
    "    subl    %edi, %ecx",
    "    shrl    $2, %ecx",
    "    xorl    %eax, %eax",
    "    rep stosl",
    //
    // The early tables. The upper half of every entry stays 0.
    "    movl    $(early_tables - {IMAGE_OFFSET}), %ebx",
    "    leal    3 * 4096(%ebx), %edi",
    "    movl    ${LARGE_PAGE}, %eax",
    "    movl    $(4 * 512), %ecx",
    "2:  movl    %eax, (%edi)",
    "    addl    $0x200000, %eax",
    "    addl    $8, %edi",
    "    decl    %ecx",
    "    jnz     2b",
    // The first 4 GiB, one entry for each GiB.
    "    leal    (3 * 4096 + {TABLE})(%ebx), %eax",
    "    leal    4096(%ebx), %edi",
    "    movl    $4, %ecx",
    "3:  movl    %eax, (%edi)",
    "    addl    $4096, %eax",
    "    addl    $8, %edi",
    "    decl    %ecx",
    "    jnz     3b",
    // The top 2 GiB of the address space are entries 510 and 511.
    "    leal    (3 * 4096 + {TABLE})(%ebx), %eax",
    "    movl    %eax, (2 * 4096 + 510 * 8)(%ebx)",
    "    addl    $4096, %eax",
    "    movl    %eax, (2 * 4096 + 511 * 8)(%ebx)",
    // The top level.
    "    leal    (4096 + {TABLE})(%ebx), %eax",
    "    movl    %eax, (%ebx)",
    "    movl    %eax, ({LINEAR_SLOT} * 8)(%ebx)",
    "    leal    (2 * 4096 + {TABLE})(%ebx), %eax",
    "    movl    %eax, (511 * 8)(%ebx)",
    //
    // 64-bit mode: CR4.PAE, the tables, EFER.LME (and NX, if the CPU has it),
    // then paging. `Platform::check` sets the rest.
    "    movl    $0x20, %eax",
    "    movl    %eax, %cr4",
    "    movl    %ebx, %cr3",
    "    movl    ${MSR_EFER}, %ecx",
    "    rdmsr",
    "    orl     ${EFER_LME}, %eax",
    "    btl     $20, %esi",
    "    jnc     4f",
    "    orl     ${EFER_NX}, %eax",
    "4:  wrmsr",
    "    movl    $0x80000001, %eax",
    "    movl    %eax, %cr0",
    "    movl    $(early_gdt_low - {IMAGE_OFFSET}), %eax",
    "    lgdtl   (%eax)",
    "    ljmpl   ${KERNEL_CS}, $(early_64 - {IMAGE_OFFSET})",
    //
    // No 64-bit mode: say `L` on the serial port, as it is, and stop.
    "9:  movw    ${COM1}, %dx",
    "    movb    $76, %al",
    "    outb    %al, %dx",
    "8:  hlt",
    "    jmp     8b",
    //
    ".code64",
    "early_64:",
    "    movabsq $early_high, %rax",
    "    jmpq    *%rax",
    // Now at the address where the image was linked.
    "early_high:",
    "    lgdtq   early_gdt_high(%rip)",
    "    movl    ${KERNEL_DS}, %eax",
    "    movl    %eax, %ss",
    "    xorl    %eax, %eax",
    "    movl    %eax, %ds",
    "    movl    %eax, %es",
    "    movl    %eax, %fs",
    "    movl    %eax, %gs",
    // GS points at CPU 0's block. The other GS base belongs to user mode.
    "    movl    ${MSR_GS_BASE}, %ecx",
    "    leaq    {CPU_LOCAL}(%rip), %rax",
    "    movq    %rax, %rdx",
    "    shrq    $32, %rdx",
    "    wrmsr",
    "    movl    ${MSR_KERNEL_GS_BASE}, %ecx",
    "    xorl    %eax, %eax",
    "    xorl    %edx, %edx",
    "    wrmsr",
    // Paint the boot stack, so that its use can be measured later.
    "    leaq    __stack_bottom(%rip), %rdi",
    "    movl    ${STACK_WORDS}, %ecx",
    "    movabsq ${STACK_PAINT}, %rax",
    "    rep stosq",
    "    leaq    __stack_top(%rip), %rsp",
    // The start info is the first argument. A 0 in rbp ends the call chain.
    "    movl    %ebp, %edi",
    "    xorl    %ebp, %ebp",
    "    call    __rust_boot",
    "    ud2",
    ".popsection",
    IMAGE_OFFSET = const IMAGE_OFFSET,
    EARLY_GDT = sym EARLY_GDT,
    GDT_ENTRIES = const GDT_ENTRIES,
    TABLE = const TABLE,
    LARGE_PAGE = const LARGE_PAGE,
    LINEAR_SLOT = const LINEAR_SLOT,
    MSR_EFER = const MSR_EFER,
    EFER_LME = const EFER_LME,
    EFER_NX = const EFER_NX,
    KERNEL_CS = const KERNEL_CS,
    KERNEL_DS = const KERNEL_DS,
    COM1 = const COM1,
    MSR_GS_BASE = const MSR_GS_BASE,
    MSR_KERNEL_GS_BASE = const MSR_KERNEL_GS_BASE,
    CPU_LOCAL = sym CPU_LOCAL,
    STACK_WORDS = const THREAD_SIZE / 8,
    STACK_PAINT = const crate::mm::kstack::STACK_PAINT,
    options(att_syntax),
);
