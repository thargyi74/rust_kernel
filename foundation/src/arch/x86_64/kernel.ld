/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Layout of the x86-64 kernel image.
 * Linux counterpart: arch/x86/kernel/vmlinux.lds.S
 *
 * QEMU loads the ELF file itself: each segment goes to its physical address
 * (AT(...) below), from 16 MiB on, Linux's usual place. The code is linked to
 * run KERNEL_OFFSET higher, in the top 2 GiB (Linux: __START_KERNEL_map).
 * head.rs starts at the physical address and jumps up.
 *
 * As on ARM64: .rodata, .data and the end of the image each start on a page
 * boundary, and the symbols below feed image_layout(). The boot stack has an
 * unmapped guard page below it, is THREAD_SIZE long and aligned to
 * THREAD_ALIGN. The three ASSERTs must match klib::mm::layout::THREAD_*.
 * KERNEL_OFFSET must match klib::arch::x86_64::layout::IMAGE_OFFSET.
 */
ENTRY(pvh_start)

KERNEL_OFFSET = 0xffffffff80000000;

PHDRS
{
    text PT_LOAD FLAGS(5);      /* read, execute */
    rodata PT_LOAD FLAGS(4);    /* read */
    data PT_LOAD FLAGS(6);      /* read, write */
    note PT_NOTE FLAGS(4);      /* where the bootloader finds the entry */
}

SECTIONS
{
    . = KERNEL_OFFSET + 0x1000000;
    __image_start = .;

    .text : AT(ADDR(.text) - KERNEL_OFFSET) {
        KEEP(*(.text.head))
        *(.text .text.*)
    } :text
    . = ALIGN(4096);
    __text_end = .;

    __rodata_start = .;
    .rodata : AT(ADDR(.rodata) - KERNEL_OFFSET) { *(.rodata .rodata.*) } :rodata
    /* Addresses that the compiled libraries look up. Nothing writes here. */
    .got : AT(ADDR(.got) - KERNEL_OFFSET) { *(.got .got.plt) } :rodata
    /* The exception table: an entry for each user-access instruction. */
    __ex_table : AT(ADDR(__ex_table) - KERNEL_OFFSET) ALIGN(8) {
        __start___ex_table = .;
        KEEP(*(__ex_table))
        __stop___ex_table = .;
    } :rodata
    /* Its alignment must stay 4: QEMU finds the address in the note with it. */
    .note.Xen : AT(ADDR(.note.Xen) - KERNEL_OFFSET) ALIGN(4) { KEEP(*(.note.Xen)) } :rodata :note
    . = ALIGN(4096);
    __rodata_end = .;

    /* .data, .bss and the stack: read-write. */
    __data_start = .;
    .data : AT(ADDR(.data) - KERNEL_OFFSET) { *(.data .data.*) } :data

    .bss (NOLOAD) : AT(ADDR(.bss) - KERNEL_OFFSET) ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } :data

    . = ALIGN(4096);
    __data_end = .;

    /* The guard: at least one page that nothing maps. */
    . += 4096;

    /* Boot stack: outside .bss so zeroing .bss cannot erase it. */
    .stack (NOLOAD) : AT(ADDR(.stack) - KERNEL_OFFSET) ALIGN(0x20000) {
        __stack_bottom = .;
        . += 0x10000;           /* THREAD_SIZE, 64 KiB */
        __stack_top = .;
    } :data
    ASSERT(__stack_bottom - __data_end >= 4096, "no guard page below the boot stack")
    ASSERT(__stack_bottom % 0x20000 == 0, "the boot stack must be aligned to THREAD_ALIGN, twice its size")
    ASSERT(__stack_top - __stack_bottom == 0x10000, "the boot stack must be THREAD_SIZE long")

    . = ALIGN(4096);
    __image_end = .;

    /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note.GNU-stack) *(.note.gnu*) }
}
