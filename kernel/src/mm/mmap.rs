// SPDX-License-Identifier: GPL-2.0-only
//! A process's address space: its page table and its areas. Linux
//! counterpart: `struct mm_struct` (`include/linux/mm_types.h:1175`), with
//! `mmap`, `munmap` and `brk` of `mm/mmap.c` and, for exec, the page-by-page
//! filling that `get_arg_page` and `elf_load` do (M4 plan, Decision 9: exec
//! writes the new program through the linear map, never with `STTR`).
//!
//! The rules for the arguments of the calls are in `klib::mm::mmap`.

use crate::kernel::sched::core::current;
use alloc::sync::Arc;
use foundation::mm::user_pt::{UserMapError, UserPageTable};
use foundation::mm::{nr_free_pages, user_floor};
use foundation::sync::SpinLock;
use klib::mm::addr::PAGE_SIZE;
use klib::mm::layout::{MMAP_MIN_ADDR, MMAP_TOP, TASK_SIZE};
use klib::mm::mmap::{BrkChange, MmapRequest, brk_change, check_mmap, check_munmap};
use klib::mm::vma::{Prot, Vma, VmaError, VmaSet, page_access};
use klib::uapi::errno::{EEXIST, EFAULT, EINVAL, ENOMEM};

/// An address space, which a `vfork` child shares with its parent until it
/// execs or exits (Linux counts `mm_users`). It comes after a task's `mm`
/// slot in the lock order. Its last drop frees every page, so no lock is
/// held then.
pub type SharedMm = Arc<SpinLock<AddressSpace>>;

/// The heap's rights.
const HEAP_PROT: Prot = Prot { read: true, write: true, exec: false };

/// One process's memory: the table the MMU walks, and the areas that say
/// what may be mapped where.
pub struct AddressSpace {
    pt: UserPageTable,
    vmas: VmaSet,
    /// Where the heap starts: the page-aligned end of the program
    /// (`start_brk`).
    brk_start: u64,
    /// The heap's end, as the program last set it; not always page-aligned.
    brk: u64,
}

/// How many `AddressSpace`s exist. A leaf lock.
static NR_ADDRESS_SPACES: SpinLock<usize> = SpinLock::new(0);

/// How many address spaces exist in the whole system.
pub fn nr_address_spaces() -> usize {
    *NR_ADDRESS_SPACES.lock()
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        *NR_ADDRESS_SPACES.lock() -= 1;
    }
}

/// The running task's address space; `None` for a kernel thread.
pub fn current_mm() -> Option<SharedMm> {
    current().mm.lock().clone()
}

/// Whether `n` pages can go to user programs now: at least the reserve must
/// stay free for the kernel after that (M6 plan, Decision 4). It is an early
/// answer, so that work which cannot succeed does not start. Another CPU may
/// take pages right after it; so `foundation` checks again for each page that
/// it gives to a program.
pub fn user_pages_available(n: usize) -> bool {
    nr_free_pages() >= n as u64 + user_floor()
}

/// The errno for a table error: only a lack of memory is `-ENOMEM`.
fn map_errno(e: UserMapError) -> i64 {
    match e {
        UserMapError::NoMemory => -ENOMEM,
        _ => -EFAULT,
    }
}

/// The errno for an area error: `-ENOMEM` for too many of them.
fn vma_errno(e: VmaError) -> i64 {
    match e {
        VmaError::TooMany => -ENOMEM,
        _ => -EINVAL,
    }
}

impl AddressSpace {
    /// An empty address space: no areas, nothing mapped (Linux `mm_alloc`).
    pub fn new() -> Result<Self, i64> {
        let pt = UserPageTable::new().map_err(map_errno)?;
        Ok(AddressSpace::counted(pt, VmaSet::default(), 0, 0))
    }

    /// The one place that makes an address space, so that each is counted.
    fn counted(pt: UserPageTable, vmas: VmaSet, brk_start: u64, brk: u64) -> Self {
        *NR_ADDRESS_SPACES.lock() += 1;
        AddressSpace { pt, vmas, brk_start, brk }
    }

    /// Adds an area; `-EINVAL` if it is misaligned, empty, past
    /// `TASK_SIZE` or overlaps one already there, `-ENOMEM` if there are
    /// `VMA_MAX`.
    pub fn add_vma(&mut self, v: Vma) -> Result<(), i64> {
        self.vmas.insert(v).map_err(vma_errno)
    }

    /// Makes an empty heap at `end`, the page-aligned end of the program.
    pub fn init_brk(&mut self, end: u64) {
        (self.brk_start, self.brk) = (end, end);
    }

    /// Adds the area that `r` asks for, and returns where it is (`do_mmap`,
    /// `mm/mmap.c:338-579`). A fixed one replaces what was there, unless
    /// `r.noreplace` (`-EEXIST`). Any other goes to the hint, or to the
    /// highest gap below `MMAP_TOP` (`-ENOMEM` if there is none). No page is
    /// mapped: the first access to each does that. An error changes nothing.
    pub fn mmap(&mut self, r: &MmapRequest) -> Result<u64, i64> {
        // `check_mmap` made sure that `addr + len <= TASK_SIZE`.
        let start = if r.fixed
            || (r.addr != 0 && r.addr + r.len <= MMAP_TOP && self.vmas.is_free(r.addr, r.addr + r.len))
        {
            r.addr
        } else {
            self.vmas.find_gap(r.len, MMAP_MIN_ADDR, MMAP_TOP).ok_or(-ENOMEM)?
        };
        let end = start + r.len;
        let v = Vma { start, end, prot: r.prot };
        if self.vmas.is_free(start, end) {
            self.vmas.insert_merged(v).map_err(vma_errno)?;
            return Ok(start);
        }
        if r.noreplace {
            return Err(-EEXIST);
        }
        // On a copy: the removal may work and the insertion then fail, and
        // the old areas must still be there.
        let mut vmas = self.vmas.clone();
        vmas.remove(start, end).map_err(vma_errno)?;
        vmas.insert_merged(v).map_err(vma_errno)?;
        self.vmas = vmas;
        self.pt.unmap(start, end);
        Ok(start)
    }

    /// Removes `[start, end)`, whole pages, from the space, and frees its
    /// pages (`do_vmi_align_munmap`, `mm/vma.c`). Holes are fine. `-ENOMEM`
    /// if a cut in the middle of an area would make too many; then nothing
    /// changes.
    pub fn munmap(&mut self, start: u64, end: u64) -> Result<(), i64> {
        self.vmas.remove(start, end).map_err(vma_errno)?;
        self.pt.unmap(start, end);
        Ok(())
    }

    /// Moves the heap's end to `new`, and returns the end it has then: the
    /// old one if `new` is refused (`brk`, `mm/mmap.c:117-216`). A growing
    /// heap stays one page away from the next area, and below `MMAP_TOP`,
    /// so it never fills the gap under the stack (`stack_guard_gap`).
    pub fn set_brk(&mut self, new: u64) -> u64 {
        let done = match brk_change(self.brk_start, self.brk, new) {
            None => false,
            Some(BrkChange::Same) => true,
            Some(BrkChange::Grow(start, end)) => {
                end <= MMAP_TOP
                    && self.vmas.is_free(start, end + PAGE_SIZE)
                    && self.vmas.insert_merged(Vma { start, end, prot: HEAP_PROT }).is_ok()
            }
            Some(BrkChange::Shrink(start, end)) => self.munmap(start, end).is_ok(),
        };
        if done {
            self.brk = new;
        }
        self.brk
    }

    /// The area that holds `addr` (Linux `find_vma` with its callers'
    /// `vm_start` check).
    pub fn find_vma(&self, addr: u64) -> Option<Vma> {
        self.vmas.find(addr).copied()
    }

    /// Maps a zeroed page at `page` (page-aligned) with its area's rights,
    /// unless one is mapped there already. `-EFAULT` if no area holds it,
    /// or the area allows no mapping (W+X, or no rights); `-ENOMEM` if only
    /// the kernel's reserve is left.
    pub fn map_page(&mut self, page: u64) -> Result<(), i64> {
        let prot = self.vmas.find(page).ok_or(-EFAULT)?.prot;
        let access = page_access(prot).ok_or(-EFAULT)?;
        if self.pt.is_mapped(page) {
            return Ok(());
        }
        // The page, and maybe a level-3 table for it.
        if !user_pages_available(2) {
            return Err(-ENOMEM);
        }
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

    /// How many bytes the areas cover, and how many pages of them are in memory
    /// (Linux `total_vm`, `get_mm_rss`). It counts the pages one by one.
    pub fn size(&self) -> (u64, u64) {
        (self.vmas.iter().map(|v| v.end - v.start).sum(), self.pt.mapped_pages() as u64)
    }

    /// How many pages [`duplicate`](Self::duplicate) takes.
    pub fn copy_pages(&self) -> usize {
        self.pt.owned_pages()
    }

    /// A copy for `fork`: the same areas, and a copy of every mapped page
    /// (no copy-on-write, M4 plan, answer 3). Pages not mapped yet stay
    /// demand-zero in the copy too. `-ENOMEM` if only the kernel's reserve is
    /// left on the way; then the pages of the half copy are free again.
    pub fn duplicate(&self) -> Result<AddressSpace, i64> {
        let pt = self.pt.duplicate().map_err(map_errno)?;
        Ok(AddressSpace::counted(pt, self.vmas.clone(), self.brk_start, self.brk))
    }

    /// Loads this space's table into `TTBR0` (Linux `switch_mm`).
    pub fn activate(&self) {
        self.pt.activate()
    }
}

/// `mmap(addr, len, prot, flags, fd, off)` (`arch/arm64/kernel/sys.c:21-29`):
/// the address of the new area, or a negative errno. `fd` means nothing,
/// because only memory without a file is supported (M6 plan, Decision 5).
pub fn sys_mmap(addr: u64, len: u64, prot: i32, flags: i32, _fd: i32, off: u64) -> i64 {
    if !off.is_multiple_of(PAGE_SIZE) {
        return -EINVAL;
    }
    let request = match check_mmap(addr, len, prot, flags) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let Some(mm) = current_mm() else { return -EINVAL };
    let mapped = mm.lock().mmap(&request);
    match mapped {
        Ok(at) => at as i64,
        Err(e) => e,
    }
}

/// `munmap(addr, len)` (`mm/mmap.c:1091`): 0, or a negative errno.
pub fn sys_munmap(addr: u64, len: u64) -> i64 {
    let (start, end) = match check_munmap(addr, len) {
        Ok(range) => range,
        Err(e) => return e,
    };
    let Some(mm) = current_mm() else { return -EINVAL };
    let removed = mm.lock().munmap(start, end);
    match removed {
        Ok(()) => 0,
        Err(e) => e,
    }
}

/// `brk(new)` (`mm/mmap.c:117`): the heap's end after the call. It never
/// gives an error: a caller compares the result with what it asked for.
pub fn sys_brk(new: u64) -> i64 {
    let Some(mm) = current_mm() else { return -EINVAL };
    let end = mm.lock().set_brk(new);
    end as i64
}
