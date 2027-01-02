// SPDX-License-Identifier: GPL-2.0-only
//! ARM64 page tables: MAIR/TCR values and descriptor bits, for the walker in
//! `klib::mm::pgtable`. Linux counterpart: `arch/arm64/include/asm/
//! pgtable-hwdef.h`, `pgtable-prot.h`, `arch/arm64/mm/mmu.c` and the
//! MAIR/TCR setup in `arch/arm64/mm/proc.S`.
//!
//! The format is 4 KiB pages, 48-bit virtual addresses and 4 levels
//! (0 to 3). Level 2 entries can be 2 MiB blocks, level 3 entries are
//! pages.

use crate::mm::addr::{MAX_PHYS, PAGE_SIZE, PhysAddr};
use crate::mm::map::{Access, Attrs, MapError, MemType};
use crate::mm::pgtable::{BLOCK_LEVEL, BLOCK_SIZE, PAGE_LEVEL, PteFormat, level_shift};

/// MAIR_EL1 attribute indices (`arch/arm64/include/asm/memory.h:171-175`).
pub const MT_NORMAL: u64 = 0;
pub const MT_DEVICE_NGNRE: u64 = 4;

/// Attr0 = Normal write-back (`MAIR_ATTR_NORMAL`, 0xff), Attr4 =
/// Device-nGnRE (0x04), placed as `MAIR_ATTRIDX` does
/// (`arch/arm64/include/asm/sysreg.h:874-881`).
pub const MAIR_EL1_VALUE: u64 = (0xff << (8 * MT_NORMAL)) | (0x04 << (8 * MT_DEVICE_NGNRE));

/// TCR_EL1 without IPS (`arch/arm64/mm/proc.S:508-509`, fields from
/// `arch/arm64/tools/sysreg`):
/// - T0SZ = T1SZ = 16: 48-bit virtual addresses in both halves;
/// - IRGN/ORGN = 0b01, write-back write-allocate; SH = 0b11, inner shareable;
/// - TG0 = 0b00 is 4 KiB, but TG1 = 0b10 is 4 KiB (the encodings differ).
const TCR_BASE: u64 = {
    // TG0 (bits 15:14) = 0b00 adds no bits.
    let t0 = 16 | (0b01 << 8) | (0b01 << 10) | (0b11 << 12);
    let t1 = (16 << 16) | (0b01 << 24) | (0b01 << 26) | (0b11 << 28) | (0b10 << 30);
    t0 | t1
};

/// PARange/IPS value for 48 bits. Without LPA2, Linux narrows a larger
/// PARange to this (`tcr_compute_pa_size`, `assembler.h:342-355`).
const PARANGE_48: u8 = 0b101;

/// The TCR_EL1 value for a CPU whose `ID_AA64MMFR0_EL1.PARange` is
/// `pa_range` (bits 3:0). IPS is capped at 48 bits.
pub const fn tcr_el1(pa_range: u8) -> u64 {
    let mut ips = pa_range & 7;
    if ips > PARANGE_48 {
        ips = PARANGE_48;
    }
    TCR_BASE | ((ips as u64) << 32)
}

// Descriptor bits (`arch/arm64/include/asm/pgtable-hwdef.h:137-196`).
const PTE_VALID: u64 = 1 << 0;
const PTE_TYPE_MASK: u64 = 0b11;
/// A table entry (levels 0-2) and a page entry (level 3) look the same.
const PTE_TYPE_TABLE_OR_PAGE: u64 = 0b11;
const PMD_TYPE_SECT: u64 = 0b01;
/// AP[1]: EL0 may use the page (`pgtable-hwdef.h:167`).
const PTE_USER: u64 = 1 << 6;
const PTE_RDONLY: u64 = 1 << 7;
const PTE_SHARED: u64 = 3 << 8;
const PTE_AF: u64 = 1 << 10;
const PTE_NG: u64 = 1 << 11;
/// `PTE_WRITE` is `PTE_DBM` (`pgtable-prot.h:16`). We never set it, but
/// `change_is_safe` ignores it as Linux does.
const PTE_DBM: u64 = 1 << 51;
const PTE_PXN: u64 = 1 << 53;
const PTE_UXN: u64 = 1 << 54;
const PTE_SWBITS_MASK: u64 = (1 << 63) | (0xf << 55);
/// Output address bits 47:12.
const PTE_ADDR_MASK: u64 = (MAX_PHYS - 1) & !(PAGE_SIZE - 1);

const fn pte_attrindx(t: u64) -> u64 {
    t << 2
}

/// The format of ARM64's table entries ("descriptors").
pub struct Pte;

impl PteFormat for Pte {
    /// A level-2 block (2 MiB) or level-3 page descriptor for `pa`, built from
    /// `PROT_NORMAL`/`PROT_DEVICE_nGnRE` (`pgtable-prot.h:38-50`): AF and inner
    /// shareable always.
    /// - Kernel mappings: UXN always, PXN unless `ReadExecute`, RDONLY unless
    ///   `ReadWrite`, no nG and no software bits.
    /// - User mappings (`pgtable-prot.h:61-64`): `PTE_USER`, nG and PXN always.
    ///   `UserReadOnly` adds UXN and RDONLY; `UserReadExecute` adds RDONLY and
    ///   leaves UXN clear; `UserReadWrite`
    ///   adds UXN and leaves RDONLY clear. Linux's `PAGE_SHARED` sets RDONLY too
    ///   and clears it on the first write (DBM or a software fault); we have
    ///   neither, so we start writable (M3 plan, Decision 9).
    ///
    /// Any other level is `Misaligned`, since we place no block of that size.
    fn leaf(pa: PhysAddr, attrs: Attrs, level: u8) -> Result<u64, MapError> {
        let (size, kind) = match level {
            BLOCK_LEVEL => (BLOCK_SIZE, PMD_TYPE_SECT),
            PAGE_LEVEL => (PAGE_SIZE, PTE_TYPE_TABLE_OR_PAGE),
            _ => return Err(MapError::Misaligned),
        };
        if attrs.mem == MemType::Device && attrs.access == Access::ReadExecute {
            return Err(MapError::ExecutableDevice);
        }
        if attrs.mem == MemType::Device && attrs.access.is_user() {
            return Err(MapError::UserDevice);
        }
        if !pa.is_aligned(size) {
            return Err(MapError::Misaligned);
        }
        if pa.as_u64() >= MAX_PHYS {
            return Err(MapError::OutOfRange);
        }
        let attrindx = match attrs.mem {
            MemType::Normal => pte_attrindx(MT_NORMAL),
            MemType::Device => pte_attrindx(MT_DEVICE_NGNRE),
        };
        let access = match attrs.access {
            Access::ReadWrite => PTE_UXN | PTE_PXN,
            Access::ReadOnly => PTE_UXN | PTE_PXN | PTE_RDONLY,
            Access::ReadExecute => PTE_UXN | PTE_RDONLY,
            Access::UserReadOnly => PTE_USER | PTE_NG | PTE_PXN | PTE_UXN | PTE_RDONLY,
            Access::UserReadExecute => PTE_USER | PTE_NG | PTE_PXN | PTE_RDONLY,
            Access::UserReadWrite => PTE_USER | PTE_NG | PTE_PXN | PTE_UXN,
        };
        Ok(pa.as_u64() | kind | attrindx | PTE_SHARED | PTE_AF | access)
    }

    /// A table descriptor pointing at the next-level table at `next`.
    fn table(next: PhysAddr) -> u64 {
        next.as_u64() | PTE_TYPE_TABLE_OR_PAGE
    }

    /// The next-level table a valid table descriptor (levels 0-2) points at,
    /// or `None` for an invalid entry or a block (Linux `pmd_page_paddr` and
    /// friends, after `pmd_table`).
    fn table_addr(desc: u64) -> Option<PhysAddr> {
        (desc & PTE_TYPE_MASK == PTE_TYPE_TABLE_OR_PAGE).then(|| PhysAddr::new(desc & PTE_ADDR_MASK))
    }

    /// The page a valid level-3 page descriptor maps, or `None` (Linux
    /// `pte_pfn` after `pte_present`).
    fn page_addr(desc: u64) -> Option<PhysAddr> {
        // At level 3, a table descriptor and a page descriptor have the same
        // type bits.
        Self::table_addr(desc)
    }

    /// `desc` with its output address changed to `pa`, all other bits kept
    /// (Linux `pfn_pte(pfn, pte_pgprot(pte))`). Bits of `pa` outside the
    /// address field are dropped.
    fn with_page_addr(desc: u64, pa: PhysAddr) -> u64 {
        (desc & !PTE_ADDR_MASK) | (pa.as_u64() & PTE_ADDR_MASK)
    }

    /// Levels 1 and 2 may hold blocks (1 GiB, 2 MiB); level 0 may not.
    fn block_addr(desc: u64, level: u8) -> Option<PhysAddr> {
        let is_block = matches!(level, 1 | 2) && desc & PTE_TYPE_MASK == PMD_TYPE_SECT;
        is_block.then(|| PhysAddr::new(desc & PTE_ADDR_MASK & !((1u64 << level_shift(level)) - 1)))
    }

    fn is_valid(desc: u64) -> bool {
        desc & PTE_VALID != 0
    }

    /// Whether a user page descriptor lets EL0 run code (UXN clear).
    fn user_executable(desc: u64) -> bool {
        desc & PTE_UXN == 0
    }

    /// Whether a live entry may change from `old` to `new` without
    /// break-before-make: `pgattr_change_is_safe` (`arch/arm64/mm/mmu.c:119-152`).
    /// We have no Normal-Tagged type, so its Normal <-> Tagged rule is left out.
    fn change_is_safe(old: u64, new: u64) -> bool {
        let mask = PTE_PXN | PTE_RDONLY | PTE_DBM | PTE_NG | PTE_SWBITS_MASK;
        // Creating or taking down a mapping is always safe.
        if old & PTE_VALID == 0 || new & PTE_VALID == 0 {
            return true;
        }
        // A live entry's pfn must not change.
        if old & PTE_ADDR_MASK != new & PTE_ADDR_MASK {
            return false;
        }
        // Non-global to global is unsafe.
        if old & !new & PTE_NG != 0 {
            return false;
        }
        (old ^ new) & !mask == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RW: Attrs = Attrs { access: Access::ReadWrite, mem: MemType::Normal };

    #[test]
    fn mair_matches_linux_indices() {
        assert_eq!(MAIR_EL1_VALUE, 0x0000_0004_0000_00ff);
        assert_eq!((MT_NORMAL, MT_DEVICE_NGNRE), (0, 4));
    }

    #[test]
    fn tcr_is_48_bit_4k_inner_shareable_wbwa() {
        let t = tcr_el1(0b010);
        assert_eq!(t, 0x0000_0002_b510_3510);
        assert_eq!((t >> 14) & 3, 0b00, "TG0 4K");
        assert_eq!((t >> 30) & 3, 0b10, "TG1 4K");
    }

    #[test]
    fn tcr_caps_the_physical_address_size_at_48_bits() {
        assert_eq!((tcr_el1(0b101) >> 32) & 7, 0b101);
        assert_eq!((tcr_el1(0b110) >> 32) & 7, 0b101, "52-bit PA needs LPA2");
        assert_eq!((tcr_el1(0xff) >> 32) & 7, 0b101);
        assert_eq!(tcr_el1(0b110) & !(7 << 32), 0x0000_0000_b510_3510);
    }

    #[test]
    fn kernel_page_descriptors() {
        let pa = PhysAddr::new(0x4008_0000);
        assert_eq!(Pte::leaf(pa, RW, 3), Ok(0x0060_0000_4008_0703));
        assert_eq!(
            Pte::leaf(pa, Attrs { access: Access::ReadExecute, ..RW }, 3),
            Ok(0x0040_0000_4008_0783)
        );
        assert_eq!(
            Pte::leaf(pa, Attrs { access: Access::ReadOnly, ..RW }, 3),
            Ok(0x0060_0000_4008_0783)
        );
        assert_eq!(
            Pte::leaf(PhysAddr::new(0x0900_0000), Attrs { mem: MemType::Device, ..RW }, 3),
            Ok(0x0060_0000_0900_0713)
        );
        assert_eq!(Pte::leaf(PhysAddr::new(0x4000_0000), RW, 2), Ok(0x0060_0000_4000_0701));
    }

    #[test]
    fn user_page_descriptors() {
        let pa = PhysAddr::new(0x4100_0000);
        let user = |access| Attrs { access, mem: MemType::Normal };
        assert_eq!(Pte::leaf(pa, user(Access::UserReadExecute), 3), Ok(0x0020_0000_4100_0fc3));
        assert_eq!(Pte::leaf(pa, user(Access::UserReadWrite), 3), Ok(0x0060_0000_4100_0f43));
        assert_eq!(
            Pte::leaf(pa, Attrs { access: Access::UserReadWrite, mem: MemType::Device }, 3),
            Err(MapError::UserDevice)
        );
        assert_eq!(
            Pte::leaf(pa, Attrs { access: Access::UserReadExecute, mem: MemType::Device }, 3),
            Err(MapError::UserDevice)
        );
    }

    #[test]
    fn user_read_only_descriptor() {
        let attrs = Attrs { access: Access::UserReadOnly, mem: MemType::Normal };
        assert_eq!(Pte::leaf(PhysAddr::new(0x4100_0000), attrs, 3), Ok(0x0060_0000_4100_0fc3));
    }

    #[test]
    fn kernel_descriptors_are_closed_to_el0() {
        // EL0 must not reach the image, the DTB or the devices (the GIC, the
        // UART): every kernel descriptor has AP[1] (PTE_USER) clear and UXN set.
        for access in [Access::ReadOnly, Access::ReadWrite, Access::ReadExecute] {
            for mem in [MemType::Normal, MemType::Device] {
                for (pa, level) in [(0x4000_0000, 2), (0x0900_0000, 3)] {
                    if let Ok(d) = Pte::leaf(PhysAddr::new(pa), Attrs { access, mem }, level) {
                        assert_eq!(d & PTE_USER, 0, "{access:?} {mem:?}");
                        assert_ne!(d & PTE_UXN, 0, "{access:?} {mem:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn table_and_page_addr_decode() {
        let pa = PhysAddr::new(0x4100_0000);
        let table = Pte::table(pa);
        assert_eq!(Pte::table_addr(table), Some(pa));
        assert_eq!(Pte::table_addr(0), None);
        assert_eq!(Pte::table_addr(table & !PTE_VALID), None);
        // A level 1 or 2 block is not a table.
        let block = Pte::leaf(PhysAddr::new(0x4000_0000), RW, 2).unwrap();
        assert_eq!(Pte::table_addr(block), None);
        let page = Pte::leaf(pa, Attrs { access: Access::UserReadWrite, mem: MemType::Normal }, 3).unwrap();
        assert_eq!(Pte::page_addr(page), Some(pa));
        assert_eq!(Pte::page_addr(0), None);
        assert_eq!(Pte::page_addr(page & !PTE_VALID), None);
        assert_eq!(Pte::page_addr(page & !0b10), None);
    }

    #[test]
    fn with_page_addr_keeps_bits() {
        let attrs = Attrs { access: Access::UserReadExecute, mem: MemType::Normal };
        let old = Pte::leaf(PhysAddr::new(0x4100_0000), attrs, 3).unwrap();
        let new = Pte::with_page_addr(old, PhysAddr::new(0x5234_5000));
        assert_eq!(new, Pte::leaf(PhysAddr::new(0x5234_5000), attrs, 3).unwrap());
        assert_eq!(new & !PTE_ADDR_MASK, old & !PTE_ADDR_MASK);
    }

    #[test]
    fn table_descriptor_is_the_address_with_type_bits() {
        assert_eq!(Pte::table(PhysAddr::new(0x1000_0000)), 0x1000_0003);
    }

    #[test]
    fn leaf_descriptor_rejects_bad_alignment_level_and_address() {
        assert_eq!(Pte::leaf(PhysAddr::new(0x4000_1000), RW, 2), Err(MapError::Misaligned));
        assert_eq!(Pte::leaf(PhysAddr::new(0x4000_0800), RW, 3), Err(MapError::Misaligned));
        for level in [0, 1, 4] {
            assert_eq!(Pte::leaf(PhysAddr::new(0), RW, level), Err(MapError::Misaligned));
        }
        assert_eq!(Pte::leaf(PhysAddr::new(1 << 48), RW, 3), Err(MapError::OutOfRange));
    }

    #[test]
    fn change_is_safe_matches_linux() {
        let pa = PhysAddr::new(0x4008_0000);
        let rw = Pte::leaf(pa, RW, 3).unwrap();
        let ro = Pte::leaf(pa, Attrs { access: Access::ReadOnly, ..RW }, 3).unwrap();
        let other = Pte::leaf(PhysAddr::new(0x4008_1000), RW, 3).unwrap();
        let dev = Pte::leaf(pa, Attrs { mem: MemType::Device, ..RW }, 3).unwrap();
        const NG: u64 = 1 << 11;
        assert!(Pte::change_is_safe(0, rw), "invalid -> valid");
        assert!(Pte::change_is_safe(rw, 0), "valid -> invalid");
        assert!(Pte::change_is_safe(rw, ro), "RW -> RO, same pfn");
        assert!(Pte::change_is_safe(ro, rw), "RO -> RW, same pfn");
        assert!(!Pte::change_is_safe(rw, other), "pfn change");
        assert!(!Pte::change_is_safe(rw, dev), "Normal -> Device");
        assert!(!Pte::change_is_safe(rw | NG, rw), "nG -> global");
        assert!(Pte::change_is_safe(rw, rw | NG), "global -> nG");
    }

    #[test]
    fn blocks_are_at_levels_1_and_2_only() {
        let block = Pte::leaf(PhysAddr::new(0x4020_0000), RW, 2).unwrap();
        assert_eq!(Pte::block_addr(block, 2), Some(PhysAddr::new(0x4020_0000)));
        assert_eq!(Pte::block_addr(block, 1), Some(PhysAddr::new(0x4000_0000)), "1 GiB");
        assert_eq!((Pte::block_addr(block, 0), Pte::block_addr(block, 3)), (None, None));
        assert_eq!(Pte::block_addr(Pte::table(PhysAddr::new(0x4020_0000)), 2), None);
        assert_eq!(Pte::block_addr(block & !PTE_VALID, 2), None);
        assert!(Pte::is_valid(block) && !Pte::is_valid(block & !PTE_VALID) && !Pte::is_valid(0));
    }
}
