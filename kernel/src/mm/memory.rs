// SPDX-License-Identifier: GPL-2.0-only
//! Page faults on user addresses. Linux counterpart: `handle_mm_fault` →
//! `handle_pte_fault` → `do_anonymous_page` (`mm/memory.c:6514-6596`,
//! `:5427-5530`), with the area lookup and the access check of
//! `do_page_fault` (`arch/arm64/mm/fault.c`). Every page is anonymous and
//! demand-zero: there are no files to map and no copy-on-write (M4 plan,
//! answer 3).

use crate::kernel::sched::core::try_current;
use klib::mm::addr::PAGE_SIZE;
use klib::mm::vma::{FaultAccess, access_allowed};

/// A translation fault at user address `addr`, by `access`: maps a zeroed
/// page there if the running task's address space has an area that holds
/// `addr` and allows the access. A page that is mapped by now counts as
/// handled. `false` for anything else: no task or no address space yet
/// (the boot self-tests), no area, an access the area refuses, no memory.
///
/// It runs from the exception code, for EL0 and for user copies, so the
/// task's `mm` lock is never held across a user copy.
pub fn handle_mm_fault(addr: u64, access: FaultAccess) -> bool {
    let Some(task) = try_current() else { return false };
    let mut mm = task.mm.lock();
    let Some(mm) = mm.as_mut() else { return false };
    let Some(vma) = mm.find_vma(addr) else { return false };
    if !access_allowed(vma.prot, access) {
        return false;
    }
    mm.map_page(addr & !(PAGE_SIZE - 1)).is_ok()
}
