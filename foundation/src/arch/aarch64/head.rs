// SPDX-License-Identifier: GPL-2.0-only
//! The first instructions of the kernel. Linux counterpart:
//! `arch/arm64/kernel/head.S` (Image header, `primary_entry`, and
//! `secondary_entry` at `:355`).
//!
//! Entry state (`Documentation/arch/arm64/booting.rst` §4): MMU off,
//! interrupts masked, `x0` = physical address of the device tree. The other
//! CPUs come in at `secondary_entry`, when the firmware starts them.

use super::smp::{SECONDARY_DATA, SecondaryData};
use core::arch::global_asm;
use core::mem::offset_of;

global_asm!(
    ".section .text.head, \"ax\"",
    ".global _start",
    "_start:",
    // The 64-byte Image header, booting.rst §4. QEMU recognises it by the
    // magic and then passes the device tree in x0, as for Linux.
    "    b       primary_entry", // code0: branch over the header
    "    .long   0",             // code1
    "    .quad   0x80000",       // text_offset: load at RAM base + 0x80000
    "    .quad   __image_size",  // image_size: from kernel.ld, includes .bss and stack
    "    .quad   0x2",           // flags: little-endian, 4 KiB pages
    "    .quad   0",             // res2
    "    .quad   0",             // res3
    "    .quad   0",             // res4
    "    .long   0x644d5241",    // magic: \"ARM\\x64\"
    "    .long   0",             // res5: no PE/COFF header
    "primary_entry:",
    // This is CPU 0 (`foundation::smp`). First of all, because an exception
    // or a panic asks for the number.
    "    msr     tpidr_el1, xzr",
    // Keep the DTB pointer in a callee-saved register until Rust runs.
    "    mov     x19, x0",
    // Let EL0 and EL1 use the FP/SIMD registers: `CPACR_EL1.FPEN = 0b11`
    // (`cpu_enable_fpsimd`, `fpsimd.c:2097-2102`). At EL2, first stop
    // trapping them there (`__init_el2_cptr`, `el2_setup.h:273-274`).
    "    mrs     x0, CurrentEL",
    "    cmp     x0, #(2 << 2)",
    "    b.ne    5f",
    "    mov     x0, #0x33ff",
    "    msr     cptr_el2, x0",
    "5:  mov     x0, #(3 << 20)",
    "    msr     cpacr_el1, x0",
    "    isb",
    "    adrp    x1, __stack_top",
    "    add     x1, x1, :lo12:__stack_top",
    "    mov     sp, x1",
    // Paint the boot stack, so `boot_stack_unused` can tell how deep it
    // got. Plain `stp` stores: the MMU is off, where `dc zva` faults.
    "    adrp    x1, __stack_bottom",
    "    add     x1, x1, :lo12:__stack_bottom",
    "    adrp    x2, __stack_top",
    "    add     x2, x2, :lo12:__stack_top",
    "    ldr     x3, ={STACK_PAINT}",
    "4:  stp     x3, x3, [x1], #16",
    "    cmp     x1, x2",
    "    b.lo    4b",
    // Zero .bss 8 bytes at a time (kernel.ld aligns both ends to 16).
    // The stack lives in its own section, so this does not erase it.
    "    adrp    x1, __bss_start",
    "    add     x1, x1, :lo12:__bss_start",
    "    adrp    x2, __bss_end",
    "    add     x2, x2, :lo12:__bss_end",
    "1:  cmp     x1, x2",
    "    b.hs    2f",
    "    str     xzr, [x1], #8",
    "    b       1b",
    // __rust_boot(dtb_addr, runtime address of _start, linked address of _start)
    "2:  mov     x0, x19",
    "    adr     x1, _start",
    "    ldr     x2, =_start",
    "    bl      __rust_boot",
    "3:  wfe",
    "    b       3b",
    ".ltorg",
    //
    // Another CPU, from PSCI's `CPU_ON`: MMU and caches off, `x0` = the
    // context, which is its number (`foundation::smp`). There is no stack
    // before the MMU is on: it is in the vmapped area.
    ".global secondary_entry",
    "secondary_entry:",
    "    msr     daifset, #0xf",
    // At another level than EL1 the settings below would be the wrong ones.
    // CPU 0 then says that this CPU did not come.
    "    mrs     x1, CurrentEL",
    "    cmp     x1, #(1 << 2)",
    "    b.ne    6f",
    "    msr     tpidr_el1, x0",
    // As in `primary_entry`: EL0 and EL1 may use the FP/SIMD registers.
    "    mov     x1, #(3 << 20)",
    "    msr     cpacr_el1, x1",
    "    isb",
    // All of the data at once, with the MMU off.
    "    adrp    x1, {SECONDARY_DATA}",
    "    add     x1, x1, :lo12:{SECONDARY_DATA}",
    "    ldr     x2, [x1, #{SCTLR}]",
    "    ldr     x3, [x1, #{TCR}]",
    "    ldr     x4, [x1, #{MAIR}]",
    "    ldr     x5, [x1, #{TTBR0}]",
    "    ldr     x6, [x1, #{TTBR1}]",
    "    ldr     x7, [x1, #{STACK_TOP}]",
    "    ldr     x0, [x1, #{ENTRY}]",
    // As `mmu::enable` does it on CPU 0. The image is mapped where it is,
    // so the instruction after the switch is found through the new tables.
    "    msr     mair_el1, x4",
    "    msr     tcr_el1, x3",
    "    msr     ttbr0_el1, x5",
    "    msr     ttbr1_el1, x6",
    "    isb",
    "    tlbi    vmalle1",
    "    dsb     nsh",
    "    isb",
    "    msr     sctlr_el1, x2",
    "    isb",
    "    ic      iallu",
    "    dsb     nsh",
    "    isb",
    "    mov     sp, x7",
    // The chain of stack frames ends here.
    "    mov     x29, xzr",
    "    mov     x30, xzr",
    // __rust_secondary(entry)
    "    bl      __rust_secondary",
    "6:  wfe",
    "    b       6b",
    STACK_PAINT = const crate::mm::kstack::STACK_PAINT,
    SECONDARY_DATA = sym SECONDARY_DATA,
    SCTLR = const offset_of!(SecondaryData, sctlr),
    TCR = const offset_of!(SecondaryData, tcr),
    MAIR = const offset_of!(SecondaryData, mair),
    TTBR0 = const offset_of!(SecondaryData, ttbr0),
    TTBR1 = const offset_of!(SecondaryData, ttbr1),
    STACK_TOP = const offset_of!(SecondaryData, stack_top),
    ENTRY = const offset_of!(SecondaryData, entry),
);
