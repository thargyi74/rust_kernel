// SPDX-License-Identifier: GPL-2.0-only
//! The first instructions of the kernel. Linux counterpart:
//! `arch/arm64/kernel/head.S` (Image header and `primary_entry`).
//!
//! Entry state (`Documentation/arch/arm64/booting.rst` §4): MMU off,
//! interrupts masked, `x0` = physical address of the device tree.

use core::arch::global_asm;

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
    STACK_PAINT = const crate::mm::kstack::STACK_PAINT,
);
