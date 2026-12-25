/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Linker script for `pie`, a static position-independent program: linked at
 * address 0, and loaded wherever the kernel likes. Linux counterpart: the
 * relocation part of arch/arm64/kernel/vmlinux.lds.S (:182-187, :297-301).
 *
 * The first segment holds the file's headers too, so that AT_PHDR points at
 * mapped memory. The start code writes the relocated pointers, and constants
 * hold pointers as well: so .rodata is in the writable segment here, and the
 * text segment has no relocations. `-z notext` allows them in .rodata.
 */

ENTRY(_start)

PHDRS
{
    text PT_LOAD FILEHDR PHDRS FLAGS(5);
    data PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = SIZEOF_HEADERS;
    .text : { KEEP(*(.text._start)) *(.text .text.*) } :text

    . = ALIGN(4096);
    .data : { *(.rodata .rodata.*) *(.data .data.*) *(.got .got.plt) } :data
    /* The symbols are inside the section, so they move with the program. */
    .rela.dyn : ALIGN(8) { __rela_start = .; *(.rela .rela*) __rela_end = .; } :data
    .bss : ALIGN(4096) { *(.bss .bss.*) *(COMMON) . = ALIGN(4096); __user_end = .; } :data

    ASSERT(_start < 4096, "_start must be in the first page")

    /DISCARD/ : {
        *(.interp .dynamic .dynsym .dynstr .hash .gnu.hash)
        *(.comment) *(.eh_frame*) *(.note*)
    }
}
