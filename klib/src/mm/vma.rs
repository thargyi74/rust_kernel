// SPDX-License-Identifier: GPL-2.0-only
//! Virtual memory areas of a user address space, and what a fault in one
//! may do. Linux counterpart: `include/linux/mm_types.h` (`struct
//! vm_area_struct`), the VMA lookup in `mm/mmap.c` (`find_vma`), and the
//! access check of `do_page_fault` in `arch/arm64/mm/fault.c`.

use crate::mm::layout::TASK_SIZE;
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
}

const PAGE_MASK: u64 = 0xfff;

/// The areas of one address space, by start address (Linux keeps them in
/// a maple tree, `mm->mm_mt`).
#[derive(Debug, Clone, Default)]
pub struct VmaSet {
    areas: BTreeMap<u64, Vma>,
}

impl VmaSet {
    /// Add `v`, which must not overlap any area already in the set.
    pub fn insert(&mut self, v: Vma) -> Result<(), VmaError> {
        if (v.start | v.end) & PAGE_MASK != 0 {
            return Err(VmaError::Misaligned);
        }
        if v.end <= v.start {
            return Err(VmaError::Empty);
        }
        if v.end > TASK_SIZE {
            return Err(VmaError::OutOfRange);
        }
        // Areas do not overlap, so only the last one starting below `end`
        // can reach into `v`.
        if self.areas.range(..v.end).next_back().is_some_and(|(_, a)| a.end > v.start) {
            return Err(VmaError::Overlap);
        }
        self.areas.insert(v.start, v);
        Ok(())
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
}
