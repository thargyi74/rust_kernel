// SPDX-License-Identifier: GPL-2.0-only
//! A process's address space: its page table and its areas. Linux
//! counterpart: `struct mm_struct` (`include/linux/mm_types.h:1175`), with
//! the VMA insertion of `mm/mmap.c` and, for exec, the page-by-page filling
//! that `get_arg_page` and `elf_load` do (M4 plan, Decision 9: exec writes
//! the new program through the linear map, never with `STTR`).

use foundation::mm::user_pt::{UserMapError, UserPageTable};
use klib::mm::addr::PAGE_SIZE;
use klib::mm::layout::TASK_SIZE;
use klib::mm::vma::{Vma, VmaSet, page_access};
use klib::uapi::errno::{EFAULT, EINVAL, ENOMEM};

/// One process's memory: the table the MMU walks, and the areas that say
/// what may be mapped where.
pub struct AddressSpace {
    pt: UserPageTable,
    vmas: VmaSet,
}

/// The errno for a table error: only a lack of memory is `-ENOMEM`.
fn map_errno(e: UserMapError) -> i64 {
    match e {
        UserMapError::NoMemory => -ENOMEM,
        _ => -EFAULT,
    }
}

impl AddressSpace {
    /// An empty address space: no areas, nothing mapped (Linux `mm_alloc`).
    pub fn new() -> Result<Self, i64> {
        Ok(AddressSpace { pt: UserPageTable::new().map_err(map_errno)?, vmas: VmaSet::default() })
    }

    /// Adds an area; `-EINVAL` if it is misaligned, empty, past
    /// `TASK_SIZE` or overlaps one already there.
    pub fn add_vma(&mut self, v: Vma) -> Result<(), i64> {
        self.vmas.insert(v).map_err(|_| -EINVAL)
    }

    /// The area that holds `addr` (Linux `find_vma` with its callers'
    /// `vm_start` check).
    pub fn find_vma(&self, addr: u64) -> Option<Vma> {
        self.vmas.find(addr).copied()
    }

    /// Maps a zeroed page at `page` (page-aligned) with its area's rights,
    /// unless one is mapped there already. `-EFAULT` if no area holds it,
    /// or the area allows no mapping (W+X, or no rights).
    pub fn map_page(&mut self, page: u64) -> Result<(), i64> {
        let prot = self.vmas.find(page).ok_or(-EFAULT)?.prot;
        let access = page_access(prot).ok_or(-EFAULT)?;
        match self.pt.map_zeroed(page, access) {
            Ok(()) | Err(UserMapError::AlreadyMapped) => Ok(()),
            Err(e) => Err(map_errno(e)),
        }
    }

    /// Maps every page of `[start, end)` that lies in an area.
    pub fn populate(&mut self, start: u64, end: u64) -> Result<(), i64> {
        let end = end.min(TASK_SIZE);
        let mut page = start & !(PAGE_SIZE - 1);
        while page < end {
            if self.vmas.find(page).is_some() {
                self.map_page(page)?;
            }
            page += PAGE_SIZE;
        }
        Ok(())
    }

    /// Writes `bytes` at user address `va`, first mapping the pages it
    /// touches that are not mapped yet. Every page must lie in an area.
    pub fn write(&mut self, va: u64, bytes: &[u8]) -> Result<(), i64> {
        let end = va.checked_add(bytes.len() as u64).filter(|&e| e <= TASK_SIZE).ok_or(-EFAULT)?;
        let mut page = va & !(PAGE_SIZE - 1);
        while page < end {
            self.map_page(page)?;
            page += PAGE_SIZE;
        }
        self.pt.write(va, bytes).map_err(map_errno)
    }

    /// A copy for `fork`: the same areas, and a copy of every mapped page
    /// (Linux `dup_mm`; no copy-on-write, M4 plan, answer 3). Pages not
    /// mapped yet stay demand-zero in the copy too.
    pub fn duplicate(&self) -> Result<AddressSpace, i64> {
        Ok(AddressSpace { pt: self.pt.duplicate().map_err(map_errno)?, vmas: self.vmas.clone() })
    }

    /// Loads this space's table into `TTBR0` (Linux `switch_mm`).
    pub fn activate(&self) {
        self.pt.activate()
    }
}
