// SPDX-License-Identifier: GPL-2.0-only
//! Segment and gate descriptors, as the CPU reads them from the GDT and the
//! IDT. Linux counterpart: `arch/x86/include/asm/desc_defs.h` and
//! `arch/x86/include/asm/segment.h`.

/// The selectors (`segment.h:170-217`). `syscall` and `sysret` want this
/// order: kernel code, kernel data, 32-bit user code, user data, user code.
pub const KERNEL_CS: u16 = 2 * 8;
pub const KERNEL_DS: u16 = 3 * 8;
pub const USER_DS: u16 = 5 * 8 + 3;
pub const USER_CS: u16 = 6 * 8 + 3;
pub const TSS_SELECTOR: u16 = 8 * 8;

/// How many 8-byte entries our GDT has: up to the two of the TSS.
pub const GDT_ENTRIES: usize = 10;

// The flags (`desc_defs.h:16-30`): the low byte is the descriptor's access
// byte, bits 12 to 15 are AVL, L, D and G.
const ACCESSED: u64 = 0x01;
/// Writable for data, readable for code.
const WRITABLE: u64 = 0x02;
const EXECUTABLE: u64 = 0x08;
/// A code or data segment, not a system one.
const NON_SYSTEM: u64 = 0x10;
const DPL_USER: u64 = 3 << 5;
const PRESENT: u64 = 0x80;
const LONG_CODE: u64 = 0x2000;
const DB: u64 = 0x4000;
const GRANULARITY_4K: u64 = 0x8000;
/// A TSS that no CPU has loaded yet (`DESC_TSS`, `desc_defs.h:98`).
const TYPE_TSS: u64 = 0x09;
/// A gate that masks interrupts (`GATE_INTERRUPT`, `desc_defs.h:91`).
const TYPE_INTERRUPT_GATE: u64 = 0x0e;

/// A descriptor of 8 bytes (`GDT_ENTRY_INIT`, `desc_defs.h:73-88`).
const fn descriptor(flags: u64, base: u32, limit: u32) -> u64 {
    let (base, limit) = (base as u64, limit as u64);
    (limit & 0xffff)
        | ((base & 0xff_ffff) << 16)
        | ((flags & 0xff) << 40)
        | (((limit >> 16) & 0xf) << 48)
        | (((flags >> 12) & 0xf) << 52)
        | ((base >> 24) << 56)
}

const fn privilege(user: bool) -> u64 {
    if user { DPL_USER } else { 0 }
}

/// A 64-bit code segment over all memory (`DESC_CODE64`).
pub const fn code_segment(user: bool) -> u64 {
    let flags = NON_SYSTEM | PRESENT | ACCESSED | WRITABLE | EXECUTABLE | GRANULARITY_4K | LONG_CODE;
    descriptor(flags | privilege(user), 0, 0xf_ffff)
}

/// A data segment over all memory (`DESC_DATA64`).
pub const fn data_segment(user: bool) -> u64 {
    let flags = NON_SYSTEM | PRESENT | ACCESSED | WRITABLE | GRANULARITY_4K | DB;
    descriptor(flags | privilege(user), 0, 0xf_ffff)
}

/// A task-state segment at `base`, whose last byte is at `base + limit`
/// (`struct ldttss_desc`, `desc_defs.h:104-114`). It takes two entries.
pub const fn tss_segment(base: u64, limit: u32) -> [u64; 2] {
    [descriptor(TYPE_TSS | PRESENT, base as u32, limit), base >> 32]
}

/// An entry of the IDT: an interrupt gate, so the handler starts with
/// interrupts masked (`struct gate_struct`, `desc_defs.h:134-143`). `ist` is
/// the number of the stack to switch to, 1 to 7, or 0 for none. With `user`, a
/// program may raise the vector with an `int` instruction.
pub const fn gate(handler: u64, ist: u8, user: bool) -> [u64; 2] {
    let bits = (ist as u64 & 7) | ((TYPE_INTERRUPT_GATE | PRESENT | privilege(user)) << 8);
    let low = (handler & 0xffff) | ((KERNEL_CS as u64) << 16) | (bits << 32) | (((handler >> 16) & 0xffff) << 48);
    [low, handler >> 32]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        assert_eq!(code_segment(false), 0x00af_9b00_0000_ffff);
        assert_eq!(code_segment(true), 0x00af_fb00_0000_ffff);
        assert_eq!(data_segment(false), 0x00cf_9300_0000_ffff);
        assert_eq!(data_segment(true), 0x00cf_f300_0000_ffff);
    }

    #[test]
    fn selectors() {
        assert_eq!((KERNEL_CS, KERNEL_DS, USER_DS, USER_CS, TSS_SELECTOR), (0x10, 0x18, 0x2b, 0x33, 0x40));
        assert_eq!(GDT_ENTRIES, TSS_SELECTOR as usize / 8 + 2);
    }

    #[test]
    fn tss_of_104_bytes() {
        assert_eq!(tss_segment(0xffff_ffff_8123_4567, 103), [0x8100_8923_4567_0067, 0xffff_ffff]);
    }

    #[test]
    fn gates() {
        assert_eq!(gate(0xffff_ffff_8123_4567, 1, false), [0x8123_8e01_0010_4567, 0x0000_0000_ffff_ffff]);
        assert_eq!(gate(0xffff_ffff_8123_4567, 0, true)[0], 0x8123_ee00_0010_4567);
    }
}
