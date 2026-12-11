/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Linker script for the user programs, which the kernel loads as ELF
 * files (M4). Each output section group starts on its own page, so that
 * no two PT_LOAD segments share a page (the kernel refuses that) and the
 * text is the only executable one. Until M4 Task 13 the kernel still runs
 * them in the M3 user window, whose code part is 64 KiB at 0x400000, so
 * everything must stay below 0x410000 and a program may have no writable
 * statics.
 */

ENTRY(_start)

SECTIONS
{
    . = 0x400000;

    .text : { KEEP(*(.text._start)) *(.text .text.*) }
    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.*) }
    . = ALIGN(4096);
    .data : {
        __user_data_start = .;
        *(.data .data.*) *(.bss .bss.*) *(COMMON)
        __user_data_end = .;
    }

    ASSERT(_start == 0x400000, "_start must be the first byte of the user window")
    ASSERT(__user_data_end == __user_data_start, "user programs may not have writable statics until M4 Task 13")
    ASSERT(. <= 0x410000, "larger than the 64 KiB user window")

    /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note*) }
}
