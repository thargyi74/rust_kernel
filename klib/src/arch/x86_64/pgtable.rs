// SPDX-License-Identifier: GPL-2.0-only
//! x86-64 page tables: the bits of an entry, for the walker in
//! `klib::mm::pgtable`. Linux counterpart:
//! `arch/x86/include/asm/pgtable_types.h`.
//!
//! The format is 4 KiB pages, 48-bit virtual addresses and 4 levels (Linux:
//! `pgd`, `pud`, `pmd`, `pte`). Entries of level 2 can be 2 MiB pages.

use crate::mm::addr::{MAX_PHYS, PAGE_SIZE, PhysAddr};
use crate::mm::map::{Access, Attrs, MapError, MemType};
use crate::mm::pgtable::{BLOCK_LEVEL, BLOCK_SIZE, PAGE_LEVEL, PteFormat, level_shift};

// The bits (`pgtable_types.h:10-30`).
const PRESENT: u64 = 1 << 0;
const RW: u64 = 1 << 1;
/// User mode may use the page. It counts only if all levels have it.
const USER: u64 = 1 << 2;
/// With [`PCD`], the memory type "uncached" (`_PAGE_CACHE_MODE_UC`): the CPU
/// has its power-on PAT, whose entry 3 that is.
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
/// The CPU would set these two itself. Set from the start, it never writes to
/// the tables, as on ARM64.
const ACCESSED: u64 = 1 << 5;
const DIRTY: u64 = 1 << 6;
/// A 2 MiB page at level 2, a 1 GiB page at level 1. At level 3 the bit is a
/// part of the memory type, which we leave 0.
const PSE: u64 = 1 << 7;
/// The translation stays in the TLB when `CR3` changes.
const GLOBAL: u64 = 1 << 8;
const NX: u64 = 1 << 63;
/// Address bits 47:12. The bits above, up to 51, must be 0.
const ADDR_MASK: u64 = (MAX_PHYS - 1) & !(PAGE_SIZE - 1);

/// The format of x86-64's table entries.
pub struct Pte;

impl PteFormat for Pte {
    /// A page (Linux: `PAGE_KERNEL*` and `PAGE_SHARED`, `PAGE_READONLY*`,
    /// `pgtable_types.h:206-230`). Kernel pages are global and user pages are
    /// not (M8 plan, Decision 10). A page without `RW` is read-only for the
    /// kernel too, because `CR0.WP` is set.
    fn leaf(pa: PhysAddr, attrs: Attrs, level: u8) -> Result<u64, MapError> {
        let (size, kind) = match level {
            BLOCK_LEVEL => (BLOCK_SIZE, PSE),
            PAGE_LEVEL => (PAGE_SIZE, 0),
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
        let cache = match attrs.mem {
            MemType::Normal => 0,
            MemType::Device => PWT | PCD,
        };
        let access = match attrs.access {
            Access::ReadOnly => GLOBAL | NX,
            Access::ReadWrite => GLOBAL | NX | RW | DIRTY,
            Access::ReadExecute => GLOBAL,
            Access::UserReadOnly => USER | NX,
            Access::UserReadExecute => USER,
            Access::UserReadWrite => USER | NX | RW | DIRTY,
        };
        Ok(pa.as_u64() | PRESENT | ACCESSED | kind | cache | access)
    }

    /// The entry of a table allows everything: the pages under it say what is
    /// allowed (Linux `_PAGE_TABLE`, `pgtable_types.h`).
    fn table(next: PhysAddr) -> u64 {
        next.as_u64() | PRESENT | RW | USER | ACCESSED | DIRTY
    }

    fn table_addr(entry: u64) -> Option<PhysAddr> {
        (entry & (PRESENT | PSE) == PRESENT).then(|| PhysAddr::new(entry & ADDR_MASK))
    }

    fn page_addr(entry: u64) -> Option<PhysAddr> {
        (entry & PRESENT != 0).then(|| PhysAddr::new(entry & ADDR_MASK))
    }

    fn with_page_addr(entry: u64, pa: PhysAddr) -> u64 {
        (entry & !ADDR_MASK) | (pa.as_u64() & ADDR_MASK)
    }

    /// Levels 1 and 2 may hold large pages (1 GiB, 2 MiB); level 0 may not.
    fn block_addr(entry: u64, level: u8) -> Option<PhysAddr> {
        let is_block = matches!(level, 1 | 2) && entry & (PRESENT | PSE) == (PRESENT | PSE);
        is_block.then(|| PhysAddr::new(entry & ADDR_MASK & !((1u64 << level_shift(level)) - 1)))
    }

    fn is_valid(entry: u64) -> bool {
        entry & PRESENT != 0
    }

    fn user_executable(entry: u64) -> bool {
        entry & NX == 0
    }

    /// The CPU allows any change, but the TLB may keep the old entry. That is
    /// harmless if only the rights differ (a stale one gives a fault, or the
    /// caller flushes); with another page, size or memory type it is not. So
    /// the rule is ARM64's.
    fn change_is_safe(old: u64, new: u64) -> bool {
        if old & PRESENT == 0 || new & PRESENT == 0 {
            return true;
        }
        (old ^ new) & !(RW | NX | ACCESSED | DIRTY) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCESSES: [Access; 6] = [
        Access::ReadOnly,
        Access::ReadWrite,
        Access::ReadExecute,
        Access::UserReadOnly,
        Access::UserReadExecute,
        Access::UserReadWrite,
    ];

    fn leaf(access: Access, mem: MemType, level: u8) -> Result<u64, MapError> {
        Pte::leaf(PhysAddr::new(0), Attrs { access, mem }, level)
    }

    #[test]
    fn entry_bits() {
        let page = |access| leaf(access, MemType::Normal, 3);
        assert_eq!(page(Access::ReadExecute), Ok(0x121));
        assert_eq!(page(Access::ReadOnly), Ok(0x8000_0000_0000_0121));
        assert_eq!(page(Access::ReadWrite), Ok(0x8000_0000_0000_0163));
        assert_eq!(leaf(Access::ReadWrite, MemType::Device, 3), Ok(0x8000_0000_0000_017b));
        assert_eq!(page(Access::UserReadExecute), Ok(0x25));
        assert_eq!(page(Access::UserReadOnly), Ok(0x8000_0000_0000_0025));
        assert_eq!(page(Access::UserReadWrite), Ok(0x8000_0000_0000_0067));
        assert_eq!(Pte::table(PhysAddr::new(0x1000_0000)), 0x1000_0067);
        for access in ACCESSES {
            let large = page(access).map(|entry| entry | 0x80);
            assert_eq!(leaf(access, MemType::Normal, 2), large, "{access:?}, 2 MiB");
        }
        let attrs = Attrs { access: Access::ReadExecute, mem: MemType::Normal };
        assert_eq!(Pte::leaf(PhysAddr::new(0x100_0000), attrs, 2), Ok(0x100_01a1));
    }

    #[test]
    fn no_writable_and_executable() {
        for access in ACCESSES {
            for mem in [MemType::Normal, MemType::Device] {
                for level in [2, 3] {
                    let Ok(entry) = leaf(access, mem, level) else { continue };
                    assert!(entry & RW == 0 || entry & NX != 0, "{access:?} {mem:?}");
                    assert_eq!(entry & USER != 0, access.is_user(), "{access:?} {mem:?}");
                    assert_eq!(entry & GLOBAL == 0, access.is_user(), "{access:?} {mem:?}");
                    assert_eq!(Pte::user_executable(entry), entry & NX == 0);
                }
            }
        }
        assert_eq!(leaf(Access::ReadExecute, MemType::Device, 3), Err(MapError::ExecutableDevice));
        for access in ACCESSES.into_iter().filter(|a| a.is_user()) {
            assert_eq!(leaf(access, MemType::Device, 3), Err(MapError::UserDevice));
        }
    }

    #[test]
    fn leaf_rejects_bad_alignment_level_and_address() {
        let attrs = Attrs { access: Access::ReadWrite, mem: MemType::Normal };
        assert_eq!(Pte::leaf(PhysAddr::new(0x4000_1000), attrs, 2), Err(MapError::Misaligned));
        assert_eq!(Pte::leaf(PhysAddr::new(0x4000_0800), attrs, 3), Err(MapError::Misaligned));
        for level in [0, 1, 4] {
            assert_eq!(leaf(Access::ReadWrite, MemType::Normal, level), Err(MapError::Misaligned));
        }
        assert_eq!(Pte::leaf(PhysAddr::new(1 << 48), attrs, 3), Err(MapError::OutOfRange));
    }

    #[test]
    fn what_an_entry_points_at() {
        let pa = PhysAddr::new(0x4020_0000);
        let attrs = Attrs { access: Access::UserReadWrite, mem: MemType::Normal };
        let (table, large, page) =
            (Pte::table(pa), Pte::leaf(pa, attrs, 2).unwrap(), Pte::leaf(pa, attrs, 3).unwrap());
        assert_eq!((Pte::table_addr(table), Pte::table_addr(large), Pte::table_addr(0)), (Some(pa), None, None));
        assert_eq!((Pte::page_addr(page), Pte::page_addr(0)), (Some(pa), None));
        assert_eq!((Pte::block_addr(large, 2), Pte::block_addr(table, 2)), (Some(pa), None));
        assert_eq!(Pte::block_addr(large, 1), Some(PhysAddr::new(0x4000_0000)), "1 GiB");
        assert_eq!((Pte::block_addr(large, 0), Pte::block_addr(large, 3)), (None, None));
        for entry in [table, large, page] {
            let gone = entry & !PRESENT;
            assert!(Pte::is_valid(entry) && !Pte::is_valid(gone));
            assert_eq!((Pte::table_addr(gone), Pte::page_addr(gone), Pte::block_addr(gone, 2)), (None, None, None));
        }
        let moved = Pte::with_page_addr(page, PhysAddr::new(0x5234_5000));
        assert_eq!(moved, Pte::leaf(PhysAddr::new(0x5234_5000), attrs, 3).unwrap());
    }

    #[test]
    fn safe_changes() {
        let at = |pa, access, mem, level| Pte::leaf(PhysAddr::new(pa), Attrs { access, mem }, level).unwrap();
        let rw = at(0x4020_0000, Access::ReadWrite, MemType::Normal, 3);
        assert!(Pte::change_is_safe(0, rw) && Pte::change_is_safe(rw, 0));
        let ro = at(0x4020_0000, Access::ReadOnly, MemType::Normal, 3);
        assert!(Pte::change_is_safe(rw, ro) && Pte::change_is_safe(ro, rw), "only the rights");
        for other in [
            at(0x4020_1000, Access::ReadWrite, MemType::Normal, 3),
            at(0x4020_0000, Access::ReadWrite, MemType::Device, 3),
            at(0x4020_0000, Access::ReadWrite, MemType::Normal, 2),
            at(0x4020_0000, Access::UserReadWrite, MemType::Normal, 3),
        ] {
            assert!(!Pte::change_is_safe(rw, other), "{other:#x}");
        }
    }
}
