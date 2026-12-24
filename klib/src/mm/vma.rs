// SPDX-License-Identifier: GPL-2.0-only
//! Virtual memory areas of a user address space, and what a fault in one
//! may do. Linux counterpart: `include/linux/mm_types.h` (`struct
//! vm_area_struct`), the VMA lookup in `mm/mmap.c` (`find_vma`), and the
//! access check of `do_page_fault` in `arch/arm64/mm/fault.c`.

use crate::mm::layout::{TASK_SIZE, VMA_MAX};
use crate::mm::map::Access;
use alloc::collections::BTreeMap;

/// What a user mapping allows (Linux `VM_READ`, `VM_WRITE`, `VM_EXEC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Prot {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
}

/// One area: `[start, end)`, page-aligned, with one protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vma {
    pub start: u64,
    pub end: u64,
    pub prot: Prot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmaError {
    /// `end <= start`.
    Empty,
    /// `start` or `end` is not a multiple of the page size.
    Misaligned,
    /// The area passes `TASK_SIZE`.
    OutOfRange,
    /// The area shares a page with one already in the set.
    Overlap,
    /// The set would hold more than `VMA_MAX` areas.
    TooMany,
}

const PAGE_MASK: u64 = 0xfff;

/// The areas of one address space, by start address (Linux keeps them in
/// a maple tree, `mm->mm_mt`).
#[derive(Debug, Clone, Default)]
pub struct VmaSet {
    areas: BTreeMap<u64, Vma>,
}

/// Whether `[start, end)` is a range of whole user pages.
fn check_range(start: u64, end: u64) -> Result<(), VmaError> {
    if (start | end) & PAGE_MASK != 0 {
        return Err(VmaError::Misaligned);
    }
    if end <= start {
        return Err(VmaError::Empty);
    }
    if end > TASK_SIZE {
        return Err(VmaError::OutOfRange);
    }
    Ok(())
}

impl VmaSet {
    /// Add `v`, which must not overlap any area already in the set.
    pub fn insert(&mut self, v: Vma) -> Result<(), VmaError> {
        check_range(v.start, v.end)?;
        if !self.is_free(v.start, v.end) {
            return Err(VmaError::Overlap);
        }
        if self.areas.len() >= VMA_MAX {
            return Err(VmaError::TooMany);
        }
        self.areas.insert(v.start, v);
        Ok(())
    }

    /// Add `v`, as one area with the neighbors that touch it and have the
    /// same protection (Linux `vma_merge_new_range`). So a heap that grows
    /// page by page stays one area.
    pub fn insert_merged(&mut self, mut v: Vma) -> Result<(), VmaError> {
        check_range(v.start, v.end)?;
        if !self.is_free(v.start, v.end) {
            return Err(VmaError::Overlap);
        }
        let below = self.areas.range(..v.start).next_back().map(|(_, a)| *a);
        let below = below.filter(|a| a.end == v.start && a.prot == v.prot);
        let above = self.areas.get(&v.end).copied().filter(|a| a.prot == v.prot);
        if below.is_none() && above.is_none() && self.areas.len() >= VMA_MAX {
            return Err(VmaError::TooMany);
        }
        if let Some(a) = above {
            self.areas.remove(&a.start);
            v.end = a.end;
        }
        // An area below keeps its key, and this replaces it.
        v.start = below.map_or(v.start, |a| a.start);
        self.areas.insert(v.start, v);
        Ok(())
    }

    /// Take `[start, end)` out of every area, cutting the ones at its ends
    /// (`vms_gather_munmap_vmas`, `mm/vma.c`). Pages that no area holds are
    /// fine. A cut in the middle of one area makes two: `TooMany` if there
    /// is no room for that, and then nothing changes.
    pub fn remove(&mut self, start: u64, end: u64) -> Result<(), VmaError> {
        check_range(start, end)?;
        // The area that reaches into the range from below.
        if let Some(a) = self.areas.range(..start).next_back().map(|(_, a)| *a).filter(|a| a.end > start) {
            if a.end > end {
                if self.areas.len() >= VMA_MAX {
                    return Err(VmaError::TooMany);
                }
                self.areas.insert(end, Vma { start: end, ..a });
            }
            self.areas.insert(a.start, Vma { end: start, ..a });
        }
        while let Some(a) = self.areas.range(start..end).next().map(|(_, a)| *a) {
            self.areas.remove(&a.start);
            if a.end > end {
                self.areas.insert(end, Vma { start: end, ..a });
            }
        }
        Ok(())
    }

    /// Whether no area has a page in `[start, end)`.
    pub fn is_free(&self, start: u64, end: u64) -> bool {
        // Areas do not overlap, so only the last one starting below `end`
        // can reach into the range.
        self.areas.range(..end).next_back().is_none_or(|(_, a)| a.end <= start)
    }

    /// The highest place in `[low, high)` for `len` bytes, all page-aligned
    /// (`vm_unmapped_area`, top-down). `None` if no gap is large enough.
    pub fn find_gap(&self, len: u64, low: u64, high: u64) -> Option<u64> {
        if len == 0 {
            return None;
        }
        let fits = |bottom: u64, top: u64| top.checked_sub(len).filter(|&at| at >= bottom);
        let mut top = high;
        for a in self.areas.range(..high).rev().map(|(_, a)| a) {
            if let Some(at) = fits(low.max(a.end), top) {
                return Some(at);
            }
            top = a.start;
        }
        fits(low, top)
    }

    /// The area that holds `addr`: Linux's `find_vma` together with its
    /// callers' `vm_start <= addr` check.
    pub fn find(&self, addr: u64) -> Option<&Vma> {
        self.areas.range(..=addr).next_back().map(|(_, a)| a).filter(|a| addr < a.end)
    }

    /// The areas, lowest first.
    pub fn iter(&self) -> impl Iterator<Item = &Vma> {
        self.areas.values()
    }

    pub fn len(&self) -> usize {
        self.areas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }
}

/// What a faulting access tried to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultAccess {
    Read,
    Write,
    Exec,
}

/// Whether an area with `prot` allows the access (`fault.c:637-661`): an
/// exec needs X, a write needs W, and a read is allowed by any of R, W and
/// X (write implies read, and without EPAN exec implies read too).
pub fn access_allowed(prot: Prot, a: FaultAccess) -> bool {
    match a {
        FaultAccess::Read => prot.read || prot.write || prot.exec,
        FaultAccess::Write => prot.write,
        FaultAccess::Exec => prot.exec,
    }
}

/// The page mapping for an area with `prot`, or `None` for W+X (refused,
/// M4 plan, Decision 12) and for no rights at all. As in Linux's
/// `protection_map`, write implies read and exec implies read.
pub fn page_access(prot: Prot) -> Option<Access> {
    match (prot.write, prot.exec) {
        (true, true) => None,
        (true, false) => Some(Access::UserReadWrite),
        (false, true) => Some(Access::UserReadExecute),
        (false, false) if prot.read => Some(Access::UserReadOnly),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mm::layout::TASK_SIZE;
    use crate::mm::map::Access;
    use crate::prandom::XorShift64;
    use alloc::vec::Vec;

    const R: Prot = Prot { read: true, write: false, exec: false };
    const RW: Prot = Prot { read: true, write: true, exec: false };
    const RX: Prot = Prot { read: true, write: false, exec: true };
    const X: Prot = Prot { read: false, write: false, exec: true };
    const W: Prot = Prot { read: false, write: true, exec: false };

    fn vma(start: u64, end: u64, prot: Prot) -> Vma {
        Vma { start, end, prot }
    }

    #[test]
    fn insert_and_find() {
        let mut s = VmaSet::default();
        s.insert(vma(0x40_0000, 0x40_2000, RX)).unwrap();
        s.insert(vma(0x50_0000, 0x50_1000, RW)).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s.find(0x40_1fff), Some(&vma(0x40_0000, 0x40_2000, RX)));
        assert_eq!(s.find(0x50_0000).map(|v| v.prot), Some(RW));
        let starts: alloc::vec::Vec<u64> = s.iter().map(|v| v.start).collect();
        assert_eq!(starts, [0x40_0000, 0x50_0000]);
    }

    #[test]
    fn find_misses_gaps_and_ends() {
        let mut s = VmaSet::default();
        s.insert(vma(0x40_0000, 0x40_2000, RX)).unwrap();
        s.insert(vma(0x50_0000, 0x50_1000, RW)).unwrap();
        assert_eq!(s.find(0x3f_ffff), None);
        assert_eq!(s.find(0x40_2000), None);
        assert_eq!(s.find(0x48_0000), None);
        assert_eq!(s.find(0x50_1000), None);
        assert_eq!(s.find(0), None);
        assert_eq!(VmaSet::default().find(0x40_0000), None);
    }

    #[test]
    fn overlap_is_refused() {
        let mut s = VmaSet::default();
        s.insert(vma(0x40_0000, 0x40_2000, RX)).unwrap();
        assert_eq!(s.insert(vma(0x40_1000, 0x40_3000, RW)), Err(VmaError::Overlap));
        assert_eq!(s.insert(vma(0x3f_f000, 0x40_1000, RW)), Err(VmaError::Overlap));
        assert_eq!(s.insert(vma(0x3f_f000, 0x40_3000, RW)), Err(VmaError::Overlap));
        assert_eq!(s.insert(vma(0x40_0000, 0x40_2000, RW)), Err(VmaError::Overlap));
        // Touching at either end is fine.
        s.insert(vma(0x40_2000, 0x40_3000, RW)).unwrap();
        s.insert(vma(0x3f_f000, 0x40_0000, R)).unwrap();
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn misaligned_and_empty_are_refused() {
        let mut s = VmaSet::default();
        assert_eq!(s.insert(vma(0x40_0010, 0x40_1000, R)), Err(VmaError::Misaligned));
        assert_eq!(s.insert(vma(0x40_0000, 0x40_0fff, R)), Err(VmaError::Misaligned));
        assert_eq!(s.insert(vma(0x40_0000, 0x40_0000, R)), Err(VmaError::Empty));
        assert_eq!(s.insert(vma(0x40_1000, 0x40_0000, R)), Err(VmaError::Empty));
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn past_task_size_is_refused() {
        let mut s = VmaSet::default();
        assert_eq!(s.insert(vma(TASK_SIZE - 0x1000, TASK_SIZE + 0x1000, RW)), Err(VmaError::OutOfRange));
        s.insert(vma(TASK_SIZE - 0x1000, TASK_SIZE, RW)).unwrap();
    }

    #[test]
    fn access_rules_match_linux() {
        use FaultAccess::*;
        // (prot, read, write, exec)
        for (prot, r, w, x) in [(R, true, false, false), (RW, true, true, false), (RX, true, false, true)] {
            assert_eq!(access_allowed(prot, Read), r, "{prot:?}");
            assert_eq!(access_allowed(prot, Write), w, "{prot:?}");
            assert_eq!(access_allowed(prot, Exec), x, "{prot:?}");
        }
        // Without EPAN, exec implies read (`fault.c:656-657`); write implies read.
        assert!(access_allowed(X, Read));
        assert!(access_allowed(W, Read));
        assert!(!access_allowed(Prot::default(), Read));
    }

    #[test]
    fn page_access_cases() {
        assert_eq!(page_access(R), Some(Access::UserReadOnly));
        assert_eq!(page_access(RW), Some(Access::UserReadWrite));
        assert_eq!(page_access(W), Some(Access::UserReadWrite));
        assert_eq!(page_access(RX), Some(Access::UserReadExecute));
        assert_eq!(page_access(X), Some(Access::UserReadExecute));
        assert_eq!(page_access(Prot { read: true, write: true, exec: true }), None);
        assert_eq!(page_access(Prot { read: false, write: true, exec: true }), None);
        assert_eq!(page_access(Prot::default()), None);
    }

    /// The areas as `(start, end, prot)`, in units of 0x1000 for the addresses.
    fn areas(s: &VmaSet) -> Vec<(u64, u64, Prot)> {
        s.iter().map(|v| (v.start >> 12, v.end >> 12, v.prot)).collect()
    }

    fn set(areas: &[(u64, u64, Prot)]) -> VmaSet {
        let mut s = VmaSet::default();
        for &(start, end, prot) in areas {
            s.insert(vma(start << 12, end << 12, prot)).unwrap();
        }
        s
    }

    #[test]
    fn remove_start_middle_end_all() {
        let cases: [(u64, u64, &[(u64, u64, Prot)]); 7] = [
            (0x10, 0x12, &[(0x12, 0x15, RW)]),
            (0x12, 0x13, &[(0x10, 0x12, RW), (0x13, 0x15, RW)]),
            (0x14, 0x15, &[(0x10, 0x14, RW)]),
            (0x10, 0x15, &[]),
            // Past the area on one side or on both.
            (0x0f, 0x11, &[(0x11, 0x15, RW)]),
            (0x14, 0x20, &[(0x10, 0x14, RW)]),
            (0x0f, 0x20, &[]),
        ];
        for (start, end, left) in cases {
            let mut s = set(&[(0x10, 0x15, RW)]);
            s.remove(start << 12, end << 12).unwrap();
            assert_eq!(areas(&s), left, "{start:#x} to {end:#x}");
        }
    }

    #[test]
    fn remove_spans_areas_and_holes() {
        let mut s = set(&[(0x10, 0x14, R), (0x16, 0x18, RW), (0x20, 0x24, RX)]);
        s.remove(0x12_000, 0x22_000).unwrap();
        assert_eq!(areas(&s), [(0x10, 0x12, R), (0x22, 0x24, RX)]);
    }

    #[test]
    fn remove_nothing_is_ok() {
        let before = [(0x10, 0x14, R), (0x16, 0x18, RW)];
        let mut s = set(&before);
        for (start, end) in [(0x01, 0x10), (0x14, 0x16), (0x18, 0x99)] {
            s.remove(start << 12, end << 12).unwrap();
        }
        assert_eq!(s.remove(0x10_001, 0x12_000), Err(VmaError::Misaligned));
        assert_eq!(s.remove(0x10_000, 0x12_001), Err(VmaError::Misaligned));
        assert_eq!(s.remove(0x12_000, 0x10_000), Err(VmaError::Empty));
        assert_eq!(s.remove(0x12_000, 0x12_000), Err(VmaError::Empty));
        assert_eq!(areas(&s), before);
        VmaSet::default().remove(0, TASK_SIZE).unwrap();
    }

    /// `VMA_MAX` areas of 3 pages with 1 page between them.
    fn full() -> VmaSet {
        let areas: Vec<_> = (0..VMA_MAX as u64).map(|i| (0x100 + 4 * i, 0x103 + 4 * i, RW)).collect();
        set(&areas)
    }

    #[test]
    fn a_split_past_vma_max_changes_nothing() {
        let mut s = full();
        assert_eq!(s.remove(0x101_000, 0x102_000), Err(VmaError::TooMany));
        assert_eq!(areas(&s), areas(&full()));
        // Everything that needs no new area still works.
        s.remove(0x100_000, 0x101_000).unwrap();
        s.remove(0x102_000, 0x105_000).unwrap();
        assert_eq!(s.len(), VMA_MAX);
        s.remove(0x101_000, 0x102_000).unwrap();
        s.remove(0x109_000, 0x10a_000).unwrap();
        assert_eq!(s.len(), VMA_MAX);
    }

    #[test]
    fn inserts_stop_at_vma_max() {
        let mut s = full();
        assert_eq!(s.insert(vma(0x10_000, 0x11_000, RW)), Err(VmaError::TooMany));
        assert_eq!(s.insert_merged(vma(0x10_000, 0x11_000, RW)), Err(VmaError::TooMany));
        assert_eq!(s.insert_merged(vma(0x103_000, 0x104_000, R)), Err(VmaError::TooMany));
        assert_eq!(areas(&s), areas(&full()));
        s.insert_merged(vma(0x103_000, 0x104_000, RW)).unwrap();
        assert_eq!(s.len(), VMA_MAX - 1, "one area in place of two");
    }

    #[test]
    fn insert_merged_joins_both_sides_only_for_equal_prot() {
        let sides = [(0x10, 0x12, RW), (0x13, 0x15, RW)];
        let mut s = set(&sides);
        s.insert_merged(vma(0x12_000, 0x13_000, RW)).unwrap();
        assert_eq!(areas(&s), [(0x10, 0x15, RW)]);
        assert_eq!(s.find(0x12_fff), Some(&vma(0x10_000, 0x15_000, RW)));

        let mut s = set(&sides);
        s.insert_merged(vma(0x12_000, 0x13_000, R)).unwrap();
        assert_eq!(areas(&s), [(0x10, 0x12, RW), (0x12, 0x13, R), (0x13, 0x15, RW)]);

        let mut s = set(&[(0x10, 0x12, RX), (0x13, 0x15, RW)]);
        s.insert_merged(vma(0x12_000, 0x13_000, RW)).unwrap();
        assert_eq!(areas(&s), [(0x10, 0x12, RX), (0x12, 0x15, RW)]);

        // A hole keeps them apart, and an overlap is refused.
        let mut s = set(&sides);
        s.insert_merged(vma(0x16_000, 0x17_000, RW)).unwrap();
        s.insert_merged(vma(0x0e_000, 0x0f_000, RW)).unwrap();
        assert_eq!(s.len(), 4);
        assert_eq!(s.insert_merged(vma(0x11_000, 0x13_000, RW)), Err(VmaError::Overlap));
        assert_eq!(s.insert_merged(vma(0x12_000, 0x12_000, RW)), Err(VmaError::Empty));
        assert_eq!(s.len(), 4);
    }

    #[test]
    fn find_gap_is_top_down() {
        let gap = |s: &VmaSet, len: u64, low: u64, high: u64| s.find_gap(len << 12, low << 12, high << 12).map(|a| a >> 12);
        let empty = VmaSet::default();
        assert_eq!(gap(&empty, 3, 0x10, 0x100), Some(0xfd));
        assert_eq!(gap(&empty, 0xf0, 0x10, 0x100), Some(0x10), "exactly everything");
        assert_eq!(gap(&empty, 0xf1, 0x10, 0x100), None);
        assert_eq!(gap(&empty, 0, 0x10, 0x100), None);
        assert_eq!(gap(&empty, 1, 0x100, 0x10), None);

        let s = set(&[(0x20, 0x30, RW), (0x34, 0x40, RW), (0xf0, 0x110, RW)]);
        assert_eq!(gap(&s, 1, 0x10, 0x100), Some(0xef), "an area reaches past `high`");
        assert_eq!(gap(&s, 0xb0, 0x10, 0x100), Some(0x40), "an exact fit");
        assert_eq!(gap(&s, 4, 0x10, 0x40), Some(0x30), "between two areas");
        assert_eq!(gap(&s, 5, 0x10, 0x40), Some(0x1b), "below them");
        assert_eq!(gap(&s, 0x11, 0x10, 0x40), None);
        assert_eq!(gap(&s, 0x10, 0x11, 0x40), None, "`low` cuts the last gap");
        assert_eq!(gap(&s, 1, 0x20, 0x30), None);
        assert_eq!(s.find_gap(u64::MAX & !0xfff, 0x10_000, 0x100_000), None);
    }

    #[test]
    fn is_free_sees_every_overlap() {
        let s = set(&[(0x20, 0x30, RW)]);
        for (start, end, free) in [
            (0x10, 0x20, true),
            (0x30, 0x40, true),
            (0x10, 0x21, false),
            (0x2f, 0x40, false),
            (0x24, 0x25, false),
            (0x10, 0x40, false),
        ] {
            assert_eq!(s.is_free(start << 12, end << 12), free, "{start:#x} to {end:#x}");
        }
    }

    #[test]
    fn random_edits_match_a_page_array() {
        const PAGES: u64 = 256;
        let mut rng = XorShift64::new(4);
        let mut s = VmaSet::default();
        let mut model = [None::<Prot>; PAGES as usize];
        for _ in 0..5_000 {
            let start = rng.below(PAGES);
            let end = start + 1 + rng.below((PAGES - start).min(24));
            let pages = start as usize..end as usize;
            let free = model[pages.clone()].iter().all(Option::is_none);
            assert_eq!(s.is_free(start << 12, end << 12), free);
            if rng.below(2) == 0 {
                let prot = [R, RW, RX][rng.below(3) as usize];
                let got = s.insert_merged(vma(start << 12, end << 12, prot));
                assert_eq!(got, if free { Ok(()) } else { Err(VmaError::Overlap) });
                if free {
                    model[pages].fill(Some(prot));
                }
            } else {
                s.remove(start << 12, end << 12).unwrap();
                model[pages].fill(None);
            }

            let mut seen = [None; PAGES as usize];
            for v in s.iter() {
                seen[(v.start >> 12) as usize..(v.end >> 12) as usize].fill(Some(v.prot));
            }
            assert_eq!(seen, model);
            let list = areas(&s);
            assert!(list.windows(2).all(|w| w[0].1 < w[1].0 || (w[0].1 == w[1].0 && w[0].2 != w[1].2)), "{list:?}");

            let (len, low, high) = (1 + rng.below(12), rng.below(PAGES), rng.below(PAGES + 1));
            let fits = |at: &u64| model[*at as usize..(at + len) as usize].iter().all(Option::is_none);
            let want = (low..(high + 1).saturating_sub(len)).rev().find(fits);
            assert_eq!(s.find_gap(len << 12, low << 12, high << 12), want.map(|at| at << 12));
        }
    }
}
