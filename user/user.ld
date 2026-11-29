/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Linker script for the user programs (M3 plan, Decision 2). Each program
 * is a flat binary copied to the start of the user window, so `_start`
 * must be its first byte. The window's code pages are read-execute for
 * EL0, so a program may have no writable statics in M3.
 */

ENTRY(_start)

SECTIONS
{
    . = 0x400000;

    .text : { KEEP(*(.text._start)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : {
        __user_data_start = .;
        *(.data .data.*) *(.bss .bss.*) *(COMMON)
        __user_data_end = .;
    }

    ASSERT(_start == 0x400000, "_start must be the first byte of the user window")
    ASSERT(__user_data_end == __user_data_start, "user programs may not have writable statics in M3")
    ASSERT(. <= 0x410000, "larger than the 64 KiB user window")

    /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note*) }
}
