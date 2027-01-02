// SPDX-License-Identifier: GPL-2.0-only
//! Page tables for every architecture: the table builder and a software
//! walk. What an entry looks like is the architecture's own ([`PteFormat`]).
//! Linux counterpart: `__create_pgd_mapping` (`arch/arm64/mm/mmu.c`),
//! `__kernel_physical_mapping_init` (`arch/x86/mm/init_64.c`) and
//! `vunmap_range_noflush` (`mm/vmalloc.c`).

use crate::mm::addr::{MAX_PHYS, PAGE_SHIFT, PAGE_SIZE, PhysAddr, VirtAddr};
use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// Entries per table: one 4 KiB page of 8-byte entries.
pub const ENTRIES: usize = 512;
pub type Table = [u64; ENTRIES];

/// log2 of the size one entry covers at `level`: 39, 30, 21, 12.
pub(crate) const fn level_shift(level: u8) -> u32 {
    PAGE_SHIFT + 9 * (3 - level as u32)
}

fn index(va: VirtAddr, level: u8) -> usize {
    ((va.as_u64() >> level_shift(level)) as usize) & (ENTRIES - 1)
}

pub(crate) const BLOCK_LEVEL: u8 = 2;
pub(crate) const PAGE_LEVEL: u8 = 3;
pub(crate) const BLOCK_SIZE: u64 = 1 << level_shift(BLOCK_LEVEL);

/// Whether `last` is canonical and in the same half of the address space as
/// `va`, so that no address between the two is a bad one.
fn same_half(va: VirtAddr, last: u64) -> bool {
    VirtAddr::new(last).is_some_and(|last| last.as_u64() >> 63 == va.as_u64() >> 63)
}

/// Where the page tables live. The builder only knows tables by their
/// physical address; the implementation turns that into memory.
pub trait TableMemory {
    /// A new, all-zero table, or `None` if there is no memory left.
    fn alloc_table(&mut self) -> Option<PhysAddr>;
    fn table(&self, pa: PhysAddr) -> &Table;
    fn table_mut(&mut self, pa: PhysAddr) -> &mut Table;
}

/// The format of one architecture's table entries. The tables of every
/// architecture that we have look the same from above: 4 levels (0 to 3)
/// of 512 entries, pages of 4 KiB, and blocks of 2 MiB at level 2.
pub trait PteFormat {
    /// A level-2 block (2 MiB) or a level-3 page at `pa`. Any other level is
    /// `Misaligned`, since we place no block of that size.
    fn leaf(pa: PhysAddr, attrs: Attrs, level: u8) -> Result<u64, MapError>;
    /// An entry that points at the next-level table at `next`.
    fn table(next: PhysAddr) -> u64;
    /// The table that an entry of levels 0 to 2 points at, or `None` for a
    /// block or an entry that is not valid.
    fn table_addr(entry: u64) -> Option<PhysAddr>;
    /// The page that a level-3 entry maps, or `None` if it is not valid.
    fn page_addr(entry: u64) -> Option<PhysAddr>;
    /// A level-3 entry with its page changed to `pa` and all else kept.
    fn with_page_addr(entry: u64, pa: PhysAddr) -> u64;
    /// The start of the block that an entry of `level` maps, or `None` if it
    /// is not a valid block.
    fn block_addr(entry: u64, level: u8) -> Option<PhysAddr>;
    /// Whether the CPU would use the entry at all.
    fn is_valid(entry: u64) -> bool;
    /// Whether a user page's entry lets the program run code from it.
    fn user_executable(entry: u64) -> bool;
    /// Whether a live entry may change from `old` to `new` in one step.
    fn change_is_safe(old: u64, new: u64) -> bool;
}

/// Maps `m` into the tables under `root`, with 2 MiB blocks where `va`,
/// `pa` and the remaining size allow (`mmu.c:264`) and 4 KiB pages
/// elsewhere. Linux counterpart: `__create_pgd_mapping`.
///
/// `va`, `pa` and `size` must be page-aligned (Linux rounds them; we refuse,
/// `mmu.c:495`). The virtual range must stay in its half of the address
/// space and the physical range below 2^48. A live entry is only changed
/// when [`PteFormat::change_is_safe`] allows it; a page inside a block or a
/// block over a table is `BreakBeforeMake`. On `OutOfTables` or `BreakBeforeMake` the
/// part before the failing address stays mapped.
pub fn map<F: PteFormat>(mem: &mut impl TableMemory, root: PhysAddr, m: &Mapping) -> Result<(), MapError> {
    if !(m.va.as_u64() | m.pa.as_u64() | m.size).is_multiple_of(PAGE_SIZE) {
        return Err(MapError::Misaligned);
    }
    if m.attrs.mem == MemType::Device && m.attrs.access == Access::ReadExecute {
        return Err(MapError::ExecutableDevice);
    }
    if m.size == 0 {
        return Ok(());
    }
    let va_last = m.va.as_u64().checked_add(m.size - 1).ok_or(MapError::OutOfRange)?;
    let pa_end = m.pa.as_u64().checked_add(m.size).ok_or(MapError::OutOfRange)?;
    if !same_half(m.va, va_last) || pa_end > MAX_PHYS {
        return Err(MapError::OutOfRange);
    }

    let mut done = 0;
    while done < m.size {
        let (va, pa) = (m.va.as_u64() + done, m.pa.as_u64() + done);
        let block = (va | pa).is_multiple_of(BLOCK_SIZE) && m.size - done >= BLOCK_SIZE;
        let level = if block { BLOCK_LEVEL } else { PAGE_LEVEL };
        let desc = F::leaf(PhysAddr::new(pa), m.attrs, level)?;
        // `va` is canonical: it is in the same half as `m.va`.
        set_leaf::<F>(mem, root, VirtAddr::new(va).ok_or(MapError::OutOfRange)?, level, desc)?;
        done += if block { BLOCK_SIZE } else { PAGE_SIZE };
    }
    Ok(())
}

/// Walks from `root` to `level` for `va`, making missing tables, and
/// writes `desc` there.
fn set_leaf<F: PteFormat>(
    mem: &mut impl TableMemory,
    root: PhysAddr,
    va: VirtAddr,
    level: u8,
    desc: u64,
) -> Result<(), MapError> {
    let bbm = MapError::BreakBeforeMake { va: va.as_u64() };
    let mut table = root;
    for l in 0..level {
        let i = index(va, l);
        let entry = mem.table(table)[i];
        table = if !F::is_valid(entry) {
            let next = mem.alloc_table().ok_or(MapError::OutOfTables)?;
            if !next.is_aligned(PAGE_SIZE) {
                return Err(MapError::Misaligned);
            }
            if next.as_u64() >= MAX_PHYS {
                return Err(MapError::OutOfRange);
            }
            mem.table_mut(table)[i] = F::table(next);
            next
        } else if let Some(next) = F::table_addr(entry) {
            next
        } else {
            // A block already covers `va`.
            return Err(bbm);
        };
    }
    let i = index(va, level);
    // A block over a table also fails here: the two differ in more than the
    // rights.
    if !F::change_is_safe(mem.table(table)[i], desc) {
        return Err(bbm);
    }
    mem.table_mut(table)[i] = desc;
    Ok(())
}

/// Takes the pages `[va, va + size)` out of the tables under `root`: clears
/// their level-3 entries (Linux: `vunmap_range_noflush`, `mm/vmalloc.c`).
///
/// Every page must be mapped by a level-3 entry: a block gives
/// `BreakBeforeMake`, and an unmapped page gives `NotMapped`, each at the
/// first such page. On an error nothing is cleared: all pages are checked
/// first. No table is freed, so the area's tables stay for the next
/// mapping. The caller flushes the TLB for the range, then frees the pages.
pub fn unmap<F: PteFormat>(
    mem: &mut impl TableMemory,
    root: PhysAddr,
    va: VirtAddr,
    size: u64,
) -> Result<(), MapError> {
    if !(va.as_u64() | size).is_multiple_of(PAGE_SIZE) {
        return Err(MapError::Misaligned);
    }
    if size == 0 {
        return Ok(());
    }
    let last = va.as_u64().checked_add(size - 1).ok_or(MapError::OutOfRange)?;
    if !same_half(va, last) {
        return Err(MapError::OutOfRange);
    }
    let page = |i: u64| VirtAddr::new(va.as_u64() + i * PAGE_SIZE).ok_or(MapError::OutOfRange);
    let pages = size / PAGE_SIZE;
    for i in 0..pages {
        page_slot::<F>(mem, root, page(i)?)?;
    }
    for i in 0..pages {
        let (table, index) = page_slot::<F>(mem, root, page(i)?)?;
        mem.table_mut(table)[index] = 0;
    }
    Ok(())
}

/// The table and index of the level-3 entry that maps `va` under `root`.
/// `NotMapped` if any entry on the way, or the page entry, is not valid;
/// `BreakBeforeMake` if a block maps `va`.
fn page_slot<F: PteFormat>(
    mem: &impl TableMemory,
    root: PhysAddr,
    va: VirtAddr,
) -> Result<(PhysAddr, usize), MapError> {
    let not_mapped = MapError::NotMapped { va: va.as_u64() };
    let mut table = root;
    for level in 0..PAGE_LEVEL {
        let entry = mem.table(table)[index(va, level)];
        if !F::is_valid(entry) {
            return Err(not_mapped);
        }
        table = F::table_addr(entry).ok_or(MapError::BreakBeforeMake { va: va.as_u64() })?;
    }
    let i = index(va, PAGE_LEVEL);
    F::page_addr(mem.table(table)[i]).map(|_| (table, i)).ok_or(not_mapped)
}

/// The physical address `va` maps to under `root`, and the leaf descriptor
/// that maps it. `None` if `va` is not mapped. Only VA bits 47:12 choose
/// the entries; where each half has its own root, the caller picks it.
pub fn translate<F: PteFormat>(mem: &impl TableMemory, root: PhysAddr, va: VirtAddr) -> Option<(PhysAddr, u64)> {
    let mut table = root;
    for level in 0..=PAGE_LEVEL {
        let entry = mem.table(table)[index(va, level)];
        let leaf = if level == PAGE_LEVEL { Some(F::page_addr(entry)?) } else { F::block_addr(entry, level) };
        if let Some(base) = leaf {
            let offset = va.as_u64() & ((1u64 << level_shift(level)) - 1);
            return Some((PhysAddr::new(base.as_u64() | offset), entry));
        }
        table = F::table_addr(entry)?;
    }
    None
}

#[cfg(test)]
pub(crate) mod testing {
    use super::{ENTRIES, Table, TableMemory};
    use crate::mm::addr::{PAGE_SIZE, PhysAddr};

    /// The first fake table address.
    const BASE: u64 = 0x1000_0000;

    /// Tables in host memory, at fake physical addresses
    /// `0x1000_0000 + i * 4096`, with an optional limit on how many it
    /// hands out.
    pub(crate) struct VecTables {
        tables: Vec<Box<Table>>,
        limit: Option<usize>,
    }

    impl VecTables {
        pub(crate) fn new(limit: Option<usize>) -> Self {
            VecTables { tables: Vec::new(), limit }
        }

        pub(crate) fn tables_used(&self) -> usize {
            self.tables.len()
        }

        fn index(pa: PhysAddr) -> usize {
            ((pa.as_u64() - BASE) / PAGE_SIZE) as usize
        }
    }

    impl TableMemory for VecTables {
        fn alloc_table(&mut self) -> Option<PhysAddr> {
            if self.limit.is_some_and(|l| self.tables.len() >= l) {
                return None;
            }
            self.tables.push(Box::new([0; ENTRIES]));
            Some(PhysAddr::new(BASE + (self.tables.len() as u64 - 1) * PAGE_SIZE))
        }

        fn table(&self, pa: PhysAddr) -> &Table {
            &self.tables[Self::index(pa)]
        }

        fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
            &mut self.tables[Self::index(pa)]
        }
    }
}

/// The walker's tests. They hold for every format, so each one runs them all.
#[cfg(test)]
macro_rules! walker_tests {
    ($name:ident, $format:ty) => {
        mod $name {
            use super::testing::VecTables;
            use super::*;

            type Pte = $format;
            /// Where a linear map may start. On a host only ARM64's rule for canonical
            /// addresses holds, and this one is good for both.
            const PAGE_OFFSET: u64 = 0xffff_0000_0000_0000;

            const RW: Attrs = Attrs { access: Access::ReadWrite, mem: MemType::Normal };
            const SZ_2M: u64 = 2 << 20;

            fn identity(pa: u64, size: u64, attrs: Attrs) -> Mapping {
                Mapping { va: VirtAddr::new(pa).unwrap(), pa: PhysAddr::new(pa), size, attrs }
            }

            fn va(addr: u64) -> VirtAddr {
                VirtAddr::new(addr).unwrap()
            }

            #[test]
            fn executable_device_memory_is_rejected() {
                let rx_dev = Attrs { access: Access::ReadExecute, mem: MemType::Device };
                assert_eq!(
                    Pte::leaf(PhysAddr::new(0x0900_0000), rx_dev, 3),
                    Err(MapError::ExecutableDevice)
                );
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                assert_eq!(map::<Pte>(&mut t, root, &identity(0x0900_0000, 0x1000, rx_dev)), Err(MapError::ExecutableDevice));
                assert_eq!(t.tables_used(), 1, "nothing was mapped");
            }

            #[test]
            fn linear_map_in_ttbr1_translates_back() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                let m = Mapping { va: va(PAGE_OFFSET), pa: PhysAddr::new(0x4000_0000), size: 0x2000_0000, attrs: RW };
                map::<Pte>(&mut t, root, &m).unwrap();
                assert_eq!(
                    translate::<Pte>(&t, root, va(0xffff_0000_1234_5678)).map(|x| x.0),
                    Some(PhysAddr::new(0x5234_5678))
                );
                assert_eq!(t.tables_used(), 3); // root + L1 + L2, with 256 blocks
                let (_, desc) = translate::<Pte>(&t, root, va(PAGE_OFFSET)).unwrap();
                assert_eq!(desc, Pte::leaf(PhysAddr::new(0x4000_0000), RW, 2).unwrap(), "a 2 MiB block");
                assert_eq!(translate::<Pte>(&t, root, va(PAGE_OFFSET + 0x2000_0000)), None);
            }

            #[test]
            fn unaligned_range_uses_pages() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map::<Pte>(&mut t, root, &identity(0x4008_0000, 0x3000, RW)).unwrap();
                let (pa, desc) = translate::<Pte>(&t, root, va(0x4008_2fff)).unwrap();
                assert_eq!(pa, PhysAddr::new(0x4008_2fff));
                assert_eq!(desc, Pte::leaf(PhysAddr::new(0x4008_2000), RW, 3).unwrap(), "a 4 KiB page");
                assert_eq!(translate::<Pte>(&t, root, va(0x4008_3000)), None);
                assert_eq!(translate::<Pte>(&t, root, va(0x4007_f000)), None);
                assert_eq!(t.tables_used(), 4); // root + L1 + L2 + L3
            }

            #[test]
            fn misaligned_mapping_is_rejected() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                let m = Mapping { va: va(0x4008_0000), pa: PhysAddr::new(0x4008_0800), size: 0x1000, attrs: RW };
                assert_eq!(map::<Pte>(&mut t, root, &m), Err(MapError::Misaligned));
                let m = Mapping { va: va(0x4008_0800), pa: PhysAddr::new(0x4008_0000), ..m };
                assert_eq!(map::<Pte>(&mut t, root, &m), Err(MapError::Misaligned));
                assert_eq!(map::<Pte>(&mut t, root, &identity(0x4008_0000, 0x800, RW)), Err(MapError::Misaligned));
                assert_eq!(t.tables_used(), 1, "nothing was mapped");
            }

            #[test]
            fn remapping_same_entry_is_ok_but_new_pa_is_break_before_make() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                let m = identity(0x4008_0000, 0x1000, RW);
                map::<Pte>(&mut t, root, &m).unwrap();
                assert_eq!(map::<Pte>(&mut t, root, &m), Ok(()));
                let ro = Mapping { attrs: Attrs { access: Access::ReadOnly, ..RW }, ..m };
                assert_eq!(map::<Pte>(&mut t, root, &ro), Ok(()), "a permission change is safe");
                let want = Pte::leaf(ro.pa, ro.attrs, 3).unwrap();
                assert_eq!(translate::<Pte>(&t, root, va(0x4008_0000)).unwrap().1, want, "now read-only");
                let moved = Mapping { pa: PhysAddr::new(0x4009_0000), ..m };
                assert_eq!(map::<Pte>(&mut t, root, &moved), Err(MapError::BreakBeforeMake { va: 0x4008_0000 }));
                assert_eq!(translate::<Pte>(&t, root, va(0x4008_0000)).map(|x| x.0), Some(PhysAddr::new(0x4008_0000)));
            }

            #[test]
            fn page_inside_existing_block_is_rejected() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map::<Pte>(&mut t, root, &identity(0x4000_0000, SZ_2M, RW)).unwrap();
                assert_eq!(
                    map::<Pte>(&mut t, root, &identity(0x4000_3000, 0x1000, RW)),
                    Err(MapError::BreakBeforeMake { va: 0x4000_3000 })
                );
            }

            #[test]
            fn block_over_existing_table_is_rejected() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map::<Pte>(&mut t, root, &identity(0x4000_0000, 0x1000, RW)).unwrap();
                assert_eq!(
                    map::<Pte>(&mut t, root, &identity(0x4000_0000, SZ_2M, RW)),
                    Err(MapError::BreakBeforeMake { va: 0x4000_0000 })
                );
                assert_eq!(translate::<Pte>(&t, root, va(0x4000_1000)), None, "the page table is still there");
            }

            #[test]
            fn running_out_of_tables_is_an_error() {
                let mut t = VecTables::new(Some(1));
                let root = t.alloc_table().unwrap();
                assert_eq!(map::<Pte>(&mut t, root, &identity(0x4000_0000, 0x1000, RW)), Err(MapError::OutOfTables));
            }

            #[test]
            fn range_leaving_its_canonical_half_is_rejected() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                // Low half: the second page would be at 2^48, which wraps to index 0.
                let m = Mapping { va: va(0x0000_ffff_ffff_f000), pa: PhysAddr::new(0x4000_0000), size: 0x2000, attrs: RW };
                assert_eq!(map::<Pte>(&mut t, root, &m), Err(MapError::OutOfRange));
                // High half: the end passes u64::MAX.
                let m = Mapping { va: va(0xffff_ffff_ffff_f000), ..m };
                assert_eq!(map::<Pte>(&mut t, root, &m), Err(MapError::OutOfRange));
                // Physical end past 2^48.
                let m = Mapping { va: va(0x4000_0000), pa: PhysAddr::new((1 << 48) - 0x1000), ..m };
                assert_eq!(map::<Pte>(&mut t, root, &m), Err(MapError::OutOfRange));
                assert_eq!(t.tables_used(), 1, "nothing was mapped");
                assert_eq!(translate::<Pte>(&t, root, va(0)), None);
            }

            /// Hands out one fixed table address, good or bad.
            struct FixedTables {
                inner: VecTables,
                next: u64,
            }

            impl TableMemory for FixedTables {
                fn alloc_table(&mut self) -> Option<PhysAddr> {
                    Some(PhysAddr::new(self.next))
                }
                fn table(&self, pa: PhysAddr) -> &Table {
                    self.inner.table(pa)
                }
                fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
                    self.inner.table_mut(pa)
                }
            }

            #[test]
            fn unusable_table_address_is_rejected() {
                for (next, err) in [(0x1000_0800, MapError::Misaligned), (1 << 48, MapError::OutOfRange)] {
                    let mut inner = VecTables::new(None);
                    let root = inner.alloc_table().unwrap();
                    let mut t = FixedTables { inner, next };
                    assert_eq!(map::<Pte>(&mut t, root, &identity(0x4000_0000, 0x1000, RW)), Err(err));
                    assert_eq!(t.inner.table(root)[0], 0, "no descriptor was written");
                }
            }

            #[test]
            fn indices_ignore_the_top_16_bits() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map::<Pte>(&mut t, root, &identity(0x4000_0000, 0x1000, RW)).unwrap();
                assert_eq!(
                    translate::<Pte>(&t, root, va(0xffff_0000_4000_0010)).map(|x| x.0),
                    Some(PhysAddr::new(0x4000_0010))
                );
            }

            /// Maps `n` pages at `va`, one page apart, read-write, from `pa`.
            fn map_pages(t: &mut VecTables, root: PhysAddr, va_: u64, pa: u64, n: u64) {
                let m = Mapping { va: va(va_), pa: PhysAddr::new(pa), size: n * PAGE_SIZE, attrs: RW };
                map::<Pte>(t, root, &m).unwrap();
            }

            #[test]
            fn unmap_clears_pages_and_keeps_tables() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                let base = 0xffff_8000_0000_0000;
                map_pages(&mut t, root, base, 0x4000_0000, 4);
                let used = t.tables_used();
                assert_eq!(unmap::<Pte>(&mut t, root, va(base), 4 * PAGE_SIZE), Ok(()));
                for i in 0..4 {
                    assert_eq!(translate::<Pte>(&t, root, va(base + i * PAGE_SIZE)), None, "page {i}");
                }
                assert_eq!(t.tables_used(), used, "no table is freed or made");
                // The tables stay, so the pages can be mapped again.
                map_pages(&mut t, root, base, 0x4001_0000, 4);
                assert_eq!(t.tables_used(), used);
                assert_eq!(translate::<Pte>(&t, root, va(base)).map(|x| x.0), Some(PhysAddr::new(0x4001_0000)));
            }

            #[test]
            fn unmap_of_a_hole_changes_nothing() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                let base = 0xffff_8000_0000_0000;
                map_pages(&mut t, root, base, 0x4000_0000, 1);
                map_pages(&mut t, root, base + 2 * PAGE_SIZE, 0x4000_2000, 1);
                assert_eq!(
                    unmap::<Pte>(&mut t, root, va(base), 3 * PAGE_SIZE),
                    Err(MapError::NotMapped { va: base + PAGE_SIZE })
                );
                assert_eq!(translate::<Pte>(&t, root, va(base)).map(|x| x.0), Some(PhysAddr::new(0x4000_0000)));
                assert!(translate::<Pte>(&t, root, va(base + 2 * PAGE_SIZE)).is_some());
                // No table at all for the range is the same error.
                assert_eq!(unmap::<Pte>(&mut t, root, va(0x1000), PAGE_SIZE), Err(MapError::NotMapped { va: 0x1000 }));
            }

            #[test]
            fn unmap_inside_a_block_is_refused() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map::<Pte>(&mut t, root, &identity(0x4000_0000, SZ_2M, RW)).unwrap();
                assert_eq!(
                    unmap::<Pte>(&mut t, root, va(0x4000_1000), PAGE_SIZE),
                    Err(MapError::BreakBeforeMake { va: 0x4000_1000 })
                );
                assert!(translate::<Pte>(&t, root, va(0x4000_1000)).is_some());
            }

            #[test]
            fn unmap_checks_its_arguments() {
                let mut t = VecTables::new(None);
                let root = t.alloc_table().unwrap();
                map_pages(&mut t, root, 0x4000_0000, 0x4000_0000, 1);
                assert_eq!(unmap::<Pte>(&mut t, root, va(0x4000_0800), PAGE_SIZE), Err(MapError::Misaligned));
                assert_eq!(unmap::<Pte>(&mut t, root, va(0x4000_0000), 0x800), Err(MapError::Misaligned));
                assert_eq!(unmap::<Pte>(&mut t, root, va(0x4000_0000), 0), Ok(()));
                assert_eq!(unmap::<Pte>(&mut t, root, va(0x0000_ffff_ffff_f000), 2 * PAGE_SIZE), Err(MapError::OutOfRange));
                assert!(translate::<Pte>(&t, root, va(0x4000_0000)).is_some());
            }
        }
    };
}

#[cfg(test)]
walker_tests!(aarch64_tests, crate::arch::aarch64::Pte);
#[cfg(test)]
walker_tests!(x86_64_tests, crate::arch::x86_64::Pte);
