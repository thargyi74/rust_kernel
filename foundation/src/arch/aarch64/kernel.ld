/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Layout of the ARM64 kernel image.
 * Linux counterpart: arch/arm64/kernel/vmlinux.lds.S
 *
 * QEMU loads a Linux-format Image at RAM base (0x40000000) + text_offset
 * (0x80000, see head.rs). We link at exactly that address because the MMU is
 * off and nothing relocates us.
 *
 * Since M2 the image is identity-mapped with per-section permissions, so
 * .rodata, .data and the end of the image each start on a page boundary
 * (Linux: SEGMENT_ALIGN). The symbols below feed image_layout().
 *
 * Since M3 the boot stack has a guard: at least one unmapped page lies
 * between __data_end and __stack_bottom. Since M4 it is a kernel stack like
 * every other: THREAD_SIZE (64 KiB, see klib::mm::layout::THREAD_SHIFT) long
 * and aligned to THREAD_ALIGN, twice its size (Linux: memory.h, VMAP_STACK).
 * So bit THREAD_SHIFT (16) of every sp inside it is 0, and bit 16 of an sp
 * in the 64 KiB below it is 1. The vector slots in entry.rs test that bit,
 * as Linux's kernel_ventry does.
 * The three ASSERTs below must match klib::mm::layout::THREAD_*; paging_init
 * checks the stack again at boot.
 */
ENTRY(_start)

SECTIONS
{
    . = 0x40080000;
    __image_start = .;

    .text : {
        KEEP(*(.text.head))     /* Image header + primary_entry must come first */
        *(.text .text.*)
    }
    . = ALIGN(4096);
    __text_end = .;

    __rodata_start = .;
    .rodata : { *(.rodata .rodata.*) }
    /* The exception table (Linux: EXCEPTION_TABLE in vmlinux.lds.S): an
     * entry for each user-access instruction, read-only. */
    __ex_table : ALIGN(8) {
        __start___ex_table = .;
        KEEP(*(__ex_table))
        __stop___ex_table = .;
    }
    . = ALIGN(4096);
    __rodata_end = .;

    /* .data, .bss and the stack: read-write. */
    __data_start = .;
    .data : { *(.data .data.*) }

    .bss (NOLOAD) : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    }

    . = ALIGN(4096);
    __data_end = .;

    /* The guard: at least one page that nothing maps. */
    . += 4096;

    /* Boot stack: outside .bss so zeroing .bss cannot erase it. */
    .stack (NOLOAD) : ALIGN(0x20000) {
        __stack_bottom = .;
        . += 0x10000;           /* THREAD_SIZE, 64 KiB */
        __stack_top = .;
    }
    ASSERT(__stack_bottom - __data_end >= 4096, "no guard page below the boot stack")
    ASSERT(__stack_bottom % 0x20000 == 0, "the boot stack must be aligned to THREAD_ALIGN, twice its size")
    ASSERT(__stack_top - __stack_bottom == 0x10000, "the boot stack must be THREAD_SIZE long")

    . = ALIGN(4096);
    __image_end = .;
    /* Absolute symbol for the header's image_size (Linux: _kernel_size_le). */
    __image_size = __image_end - __image_start;

    /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note*) }
}
