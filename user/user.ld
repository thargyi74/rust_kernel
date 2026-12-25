/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Linker script for the user programs, which the kernel loads as ELF
 * files, each into its own address space. Each output section group
 * starts on its own page, so that no two PT_LOAD segments share a page
 * (the kernel refuses that) and the text is the only executable one.
 * .bss starts on a page of its own too: exec writes only the file bytes,
 * so the .bss pages are demand-zero, mapped by the first fault on them.
 * __user_end is the page-aligned end of the program's memory.
 */

ENTRY(_start)

SECTIONS
{
    . = 0x400000;

    .text : { KEEP(*(.text._start)) *(.text .text.*) }
    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.*) }
    /* No relocations: these programs run where they are linked. */
    __rela_start = .;
    __rela_end = .;
    . = ALIGN(4096);
    .data : { *(.data .data.*) }
    . = ALIGN(4096);
    .bss : { *(.bss .bss.*) *(COMMON) }
    . = ALIGN(4096);
    __user_end = .;

    ASSERT(_start == 0x400000, "_start must be the first byte of the text, at 0x400000")

    /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note*) }
}
