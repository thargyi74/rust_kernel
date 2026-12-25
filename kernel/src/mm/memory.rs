// SPDX-License-Identifier: GPL-2.0-only
//! Page faults on user addresses. Linux counterpart: `handle_mm_fault` →
//! `handle_pte_fault` → `do_anonymous_page` (`mm/memory.c:6514-6596`,
//! `:5427-5530`), with the area lookup and the access check of
//! `do_page_fault` (`arch/arm64/mm/fault.c`). Every page is anonymous and
//! demand-zero: there are no files to map and no copy-on-write (M4 plan,
//! answer 3).

use crate::kernel::sched::core::try_current;
use crate::mm::mmap::current_mm;
use crate::pr_info;
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use foundation::mm::nr_free_pages;
use foundation::user::UserFault;
use klib::mm::addr::PAGE_SIZE;
use klib::mm::vma::{FaultAccess, access_allowed};

/// How many pages stay free for the kernel by default: 16 MiB (M6 plan,
/// Decision 4). A kernel allocation that fails is a panic, so programs may
/// not take the last page. Linux has watermarks for this
/// (`min_free_kbytes`, `mm/page_alloc.c`).
const USER_RESERVE_PAGES: usize = 4096;

/// The reserve in use. A plain load and store.
static USER_RESERVE: AtomicUsize = AtomicUsize::new(USER_RESERVE_PAGES);

/// The smallest reserve that `user_reserve_pages=` may ask for: 1 MiB. With
/// less, a program could bring back the panic that the reserve prevents.
const USER_RESERVE_MIN: usize = 256;

/// Changes the reserve to `pages` (`user_reserve_pages=`). Called once,
/// before the first user program.
///
/// # Panics
///
/// Panics if `pages` is less than `USER_RESERVE_MIN` or more than half of
/// the pages that are free now.
pub fn set_user_reserve(pages: usize) {
    if pages < USER_RESERVE_MIN || pages as u64 > nr_free_pages() / 2 {
        panic!("user_reserve_pages={pages} is out of range");
    }
    USER_RESERVE.store(pages, Relaxed);
    pr_info!("rust_kernel: user memory reserve: {} pages", pages);
}

/// How many free pages an allocation of user pages must leave.
pub fn user_reserve() -> usize {
    USER_RESERVE.load(Relaxed)
}

/// A translation fault at user address `addr`, by `access`: maps a zeroed
/// page there if the running task's address space has an area that holds
/// `addr` and allows the access. A page that is mapped by now counts as
/// handled. `false` for anything else: no task or no address space yet
/// (the boot self-tests), no area, an access the area refuses, no memory.
///
/// It runs from the exception code, for EL0 and for user copies, so the
/// lock of the task's space is never held across a user copy.
pub fn handle_mm_fault(addr: u64, access: FaultAccess) -> bool {
    let Some(task) = try_current() else { return false };
    let Some(mm) = task.mm.lock().clone() else { return false };
    let mut mm = mm.lock();
    let Some(vma) = mm.find_vma(addr) else { return false };
    if !access_allowed(vma.prot, access) {
        return false;
    }
    mm.map_page(addr & !(PAGE_SIZE - 1)).is_ok()
}

/// Whether `f`, which kills the running task, came from a lack of memory:
/// [`handle_mm_fault`] mapped no page although the area allows the access
/// (Linux `VM_FAULT_OOM`).
pub fn fault_was_oom(f: &UserFault) -> bool {
    let (Some(access), Some(mm)) = (f.access, current_mm()) else { return false };
    let vma = mm.lock().find_vma(f.addr);
    vma.is_some_and(|v| access_allowed(v.prot, access))
}
