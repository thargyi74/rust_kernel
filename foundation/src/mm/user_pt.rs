// SPDX-License-Identifier: GPL-2.0-only
//! Per-process page tables: user space is `L1` slot 0 of a `TTBR0` table,
//! and slot 1 is the kernel slot, shared with the kernel's own low table.
//! Linux counterpart: `pgd_alloc`/`pgd_free` (`arch/arm64/mm/pgd.c`),
//! `copy_page_range` and `free_pgtables` (`mm/memory.c`), and
//! `cpu_do_switch_mm` (`arch/arm64/mm/context.c`).
//!
//! A table owns its `L0`, `L1` and slot-0 `L2`, every level-3 table under
//! that `L2`, and every page those map. `L1[1]` is a copy of the kernel's
//! entry: the subtree behind it is the kernel's, and a user table never
//! writes into it or frees it. There are no ASIDs: every `TTBR0` change
//! flushes this CPU's TLB (M4 plan, Decision 8).
//!
//! **Two CPUs may use one table** (M7 plan, Task 11): `vfork` gives parent and
//! child the same one. Three rules keep a freed page or table out of every
//! CPU's reach:
//! - who gives up its share of a table has loaded another one before
//!   (`do_exit`, and `exec`);
//! - an unmap flushes the page on every CPU, before the page is freed;
//! - `Drop` checks the first rule: no CPU may have the table loaded.

use crate::arch;
use crate::irq::{local_irq_restore, local_irq_save};
use crate::mm::kernel_pt::kernel_slot_entry;
use crate::mm::{alloc_user_page, free_page_at, kernel_roots};
use crate::per_cpu;
use crate::smp::PerCpu;
use core::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use klib::arch::aarch64::pgtable::{
    ENTRIES, Table, TableMemory, map, page_addr, table_addr, table_descriptor, translate, user_executable,
    with_page_addr,
};
use klib::mm::addr::{PAGE_SIZE, PhysAddr, VirtAddr};
use klib::mm::layout::{LinearMap, TASK_SIZE};
use klib::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// What one entry of a level-2 table covers: 2 MiB.
const L2_ENTRY_SIZE: u64 = PAGE_SIZE * ENTRIES as u64;

/// The root loaded in each CPU's `TTBR0`: the address of a user table's
/// `L0`, or 0 for the kernel's own low table. Only its own CPU writes it,
/// with IRQs masked, so a switch and a drop never interleave there. The
/// store is `Release`, after the switch and its TLB flush: a CPU that reads
/// the new value with `Acquire` knows that the old table is out of use.
static LOADED: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// For the feature `measure` only: see [`take_table_ticks`].
static TABLE_TICKS: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserMapError {
    /// `va` is not page-aligned.
    Misaligned,
    /// The range passes `TASK_SIZE`.
    OutOfRange,
    /// The `Access` is not a user one.
    NotUser,
    /// A page is already mapped at `va`.
    AlreadyMapped,
    /// A page of the range is not mapped.
    NotMapped,
    /// No page left for a table or a user page: the rest is the kernel's
    /// reserve.
    NoMemory,
}

/// One process's page table. See the module comment for what it owns.
pub struct UserPageTable {
    l0: PhysAddr,
    l1: PhysAddr,
    l2: PhysAddr,
}

/// A user table's own tables, reached through the linear map. A sibling
/// of the kernel's `LinearTables`: it is made only by a method of the
/// `UserPageTable` that owns the tables it is used on, and its borrows are
/// tied to that table's `&self` or `&mut self`. A walk from `l0` for an
/// address below `TASK_SIZE` only goes through `L1[0]`, never into the
/// kernel's `L1[1]` subtree.
struct UserTables {
    lm: LinearMap,
}

impl UserTables {
    fn new() -> UserTables {
        UserTables { lm: kernel_roots().lm }
    }

    /// `pa` through the linear map.
    fn ptr(&self, pa: PhysAddr) -> *mut u8 {
        self.lm.phys_to_virt(pa).as_u64() as usize as *mut u8
    }
}

/// A new zeroed page, or `None` if only the kernel's reserve is left. All
/// pages and tables of user programs come from here. The zeros are visible to
/// table walks before any descriptor that is stored after this returns.
fn zeroed_page(t: &UserTables) -> Option<PhysAddr> {
    let pages = alloc_user_page()?;
    let pa = pages.addr();
    // SAFETY: `alloc_user_page` just gave us this page, so nothing else uses
    // it, and the linear map covers all RAM read-write.
    unsafe { t.ptr(pa).write_bytes(0, PAGE_SIZE as usize) };
    arch::table_publish_barrier();
    // The page now belongs to the user table, which frees it with
    // `free_page_at`. `Pages` has no `Drop`.
    Some(pa)
}

impl TableMemory for UserTables {
    fn alloc_table(&mut self) -> Option<PhysAddr> {
        zeroed_page(self)
    }

    fn table(&self, pa: PhysAddr) -> &Table {
        // SAFETY: the walker passes only the root (`l0`) and addresses it
        // read from table descriptors under it, for addresses below
        // `TASK_SIZE` (see `UserTables`). Every such table came from
        // `zeroed_page` and belongs to the `UserPageTable` whose method made
        // this value: page-aligned, in the linear map, and reached by no one
        // else. A `&mut UserPageTable` is needed to make a `&mut Table`, so
        // none exists while this shared borrow lives.
        unsafe { &*self.ptr(pa).cast::<Table>() }
    }

    fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
        // SAFETY: as in `table`; the method that made this value holds the
        // owning table's `&mut self`, and the borrow is tied to `&mut self`
        // here, so it is the only one.
        unsafe { &mut *self.ptr(pa).cast::<Table>() }
    }
}

impl UserPageTable {
    /// An empty user table: `L0[0] → l1`, `l1[0] → l2`, and `l1[1]` the
    /// kernel slot (Linux `pgd_alloc`).
    pub fn new() -> Result<Self, UserMapError> {
        let mut t = UserTables::new();
        let l0 = zeroed_page(&t).ok_or(UserMapError::NoMemory)?;
        let Some(l1) = zeroed_page(&t) else {
            free_page_at(l0);
            return Err(UserMapError::NoMemory);
        };
        let Some(l2) = zeroed_page(&t) else {
            free_page_at(l1);
            free_page_at(l0);
            return Err(UserMapError::NoMemory);
        };
        t.table_mut(l1)[0] = table_descriptor(l2);
        t.table_mut(l1)[1] = kernel_slot_entry();
        t.table_mut(l0)[0] = table_descriptor(l1);
        Ok(UserPageTable { l0, l1, l2 })
    }

    /// Maps a new zeroed page at `va` with `access` (a user one).
    pub fn map_zeroed(&mut self, va: u64, access: Access) -> Result<(), UserMapError> {
        if !va.is_multiple_of(PAGE_SIZE) {
            return Err(UserMapError::Misaligned);
        }
        if va >= TASK_SIZE {
            return Err(UserMapError::OutOfRange);
        }
        if !access.is_user() {
            return Err(UserMapError::NotUser);
        }
        if self.is_mapped(va) {
            return Err(UserMapError::AlreadyMapped);
        }
        let mut t = UserTables::new();
        let pa = zeroed_page(&t).ok_or(UserMapError::NoMemory)?;
        let attrs = Attrs { access, mem: MemType::Normal };
        // `va < TASK_SIZE`, so it is a canonical low address.
        let m = Mapping { va: VirtAddr::new(va).ok_or(UserMapError::OutOfRange)?, pa, size: PAGE_SIZE, attrs };
        if let Err(e) = map(&mut t, self.l0, &m) {
            // The page entry was not written, so the page is still ours. A
            // level-3 table made before the failure stays, owned by `l2`.
            free_page_at(pa);
            return Err(match e {
                MapError::OutOfTables => UserMapError::NoMemory,
                _ => UserMapError::AlreadyMapped,
            });
        }
        arch::pte_barrier();
        Ok(())
    }

    /// Unmaps and frees every mapped page in `[start, end)`, both
    /// page-aligned; holes are fine (Linux `zap_pte_range`, `mm/memory.c`).
    /// The level-3 tables stay, for the next pages.
    pub fn unmap(&mut self, start: u64, end: u64) {
        let end = end.min(TASK_SIZE);
        let mut t = UserTables::new();
        let mut va = start & !(PAGE_SIZE - 1);
        while va < end {
            // User space is `L1` slot 0, so `va / 2 MiB` is the `L2` index.
            let Some(l3) = table_addr(t.table(self.l2)[(va / L2_ENTRY_SIZE) as usize]) else {
                va = (va & !(L2_ENTRY_SIZE - 1)) + L2_ENTRY_SIZE;
                continue;
            };
            let entry = &mut t.table_mut(l3)[(va / PAGE_SIZE) as usize % ENTRIES];
            if let Some(pa) = page_addr(*entry) {
                *entry = 0;
                // Before the page is freed: until then the program could
                // still reach it through the TLB, and the next owner's data
                // with it.
                arch::flush_tlb_user_page(va);
                free_page_at(pa);
            }
            va += PAGE_SIZE;
        }
    }

    /// The level-3 descriptor that maps `va`, if any.
    fn leaf(&self, va: u64) -> Option<(PhysAddr, u64)> {
        if va >= TASK_SIZE {
            return None;
        }
        translate(&UserTables::new(), self.l0, VirtAddr::new(va)?)
    }

    /// Whether a page is mapped at `va`.
    pub fn is_mapped(&self, va: u64) -> bool {
        self.leaf(va).is_some()
    }

    /// The level-3 tables under `l2`, with their `L2` index.
    /// (No heap: the leak checks count pages.)
    fn l3_tables<'a>(&'a self, t: &'a UserTables) -> impl Iterator<Item = (usize, PhysAddr)> + 'a {
        (0..ENTRIES).filter_map(move |i| table_addr(t.table(self.l2)[i]).map(|pa| (i, pa)))
    }

    /// How many pages the table maps.
    pub fn mapped_pages(&self) -> usize {
        let t = UserTables::new();
        self.l3_tables(&t).map(|(_, l3)| t.table(l3).iter().filter(|&&d| page_addr(d).is_some()).count()).sum()
    }

    /// How many pages the table owns: the mapped ones, and its tables. A
    /// [`duplicate`](Self::duplicate) takes as many.
    pub fn owned_pages(&self) -> usize {
        let t = UserTables::new();
        3 + self.l3_tables(&t).count() + self.mapped_pages()
    }

    /// Checks that `[va, va + len)` is below `TASK_SIZE` and every page of
    /// it is mapped, then calls `f(linear address, user descriptor, offset
    /// into the range, length)` for each piece inside one page.
    fn for_each_piece(&self, va: u64, len: usize, mut f: impl FnMut(*mut u8, u64, usize, usize)) -> Result<(), UserMapError> {
        let end = va.checked_add(len as u64).filter(|&e| e <= TASK_SIZE).ok_or(UserMapError::OutOfRange)?;
        let mut page = va & !(PAGE_SIZE - 1);
        while page < end {
            self.leaf(page).ok_or(UserMapError::NotMapped)?;
            page += PAGE_SIZE;
        }
        let t = UserTables::new();
        let mut at = va;
        while at < end {
            let piece = (PAGE_SIZE - at % PAGE_SIZE).min(end - at);
            let (pa, desc) = self.leaf(at).ok_or(UserMapError::NotMapped)?;
            f(t.ptr(pa), desc, (at - va) as usize, piece as usize);
            at += piece;
        }
        Ok(())
    }

    /// Writes `bytes` at user address `va`, through the linear map (exec
    /// never writes a new program with `STTR`, M4 plan, Decision 9). Every
    /// page must be mapped; nothing is written otherwise.
    pub fn write(&mut self, va: u64, bytes: &[u8]) -> Result<(), UserMapError> {
        self.for_each_piece(va, bytes.len(), |dst, desc, off, len| {
            // SAFETY: `dst` is a mapped user page of this table, through the
            // linear map, and `len` stays inside that page. The page is
            // owned by this table, and `&mut self` excludes other users of
            // it in Rust. No program uses it meanwhile, on any CPU: exec
            // calls this before it loads the new table for the first time,
            // and the self-tests have no program.
            unsafe { dst.copy_from_nonoverlapping(bytes[off..].as_ptr(), len) };
            if user_executable(desc) {
                arch::sync_icache(dst as u64, len as u64);
            }
        })
    }

    /// Reads `buf.len()` bytes from user address `va`, through the linear
    /// map. Every page must be mapped.
    pub fn read(&self, va: u64, buf: &mut [u8]) -> Result<(), UserMapError> {
        self.for_each_piece(va, buf.len(), |src, _, off, len| {
            // SAFETY: as in `write`; reading needs only `&self`.
            unsafe { buf[off..].as_mut_ptr().copy_from_nonoverlapping(src, len) };
        })
    }

    /// A new table with a copy of every mapped page, with the same
    /// descriptor bits (Linux `copy_page_range` without copy-on-write, M4
    /// plan, Decision 3).
    pub fn duplicate(&self) -> Result<Self, UserMapError> {
        let copy = UserPageTable::new()?;
        let mut t = UserTables::new();
        for i in 0..ENTRIES {
            let Some(l3) = table_addr(t.table(self.l2)[i]) else { continue };
            let new_l3 = zeroed_page(&t).ok_or(UserMapError::NoMemory)?;
            // Linked in at once, so a failure below frees it with `copy`.
            t.table_mut(copy.l2)[i] = table_descriptor(new_l3);
            for j in 0..ENTRIES {
                let desc = t.table(l3)[j];
                let Some(pa) = page_addr(desc) else { continue };
                let new_pa = zeroed_page(&t).ok_or(UserMapError::NoMemory)?;
                // SAFETY: two different whole pages in the linear map: `pa`
                // is this table's (we hold `&self`), `new_pa` was just
                // allocated.
                unsafe { t.ptr(new_pa).copy_from_nonoverlapping(t.ptr(pa), PAGE_SIZE as usize) };
                if user_executable(desc) {
                    arch::sync_icache(t.ptr(new_pa) as u64, PAGE_SIZE);
                }
                t.table_mut(new_l3)[j] = with_page_addr(desc, new_pa);
            }
        }
        // `copy` was never loaded; this only orders the stores.
        arch::pte_barrier();
        Ok(copy)
    }

    /// Loads this table into this CPU's `TTBR0` (Linux `cpu_switch_mm`).
    pub fn activate(&self) {
        let flags = local_irq_save();
        let (loaded, l0) = (LOADED.this(), self.l0.as_u64());
        // Already loaded: its TLB entries are its own (Linux's
        // `switch_mm_irqs_off` does nothing when `prev == next`).
        if loaded.load(Relaxed) != l0 {
            timed(|| {
                // SAFETY: `l0` is a complete table whose `L1[1]` is the kernel's
                // own slot entry, so the kernel's low mappings are unchanged.
                // `Drop` loads the kernel table first if this one is still
                // loaded here, and panics if another CPU has it, so it is never
                // freed while loaded.
                unsafe { arch::switch_ttbr0(l0) }
            });
            loaded.store(l0, Release);
        }
        local_irq_restore(flags);
    }

    /// Frees every page and table this table owns (Linux `free_pgtables`
    /// and `pgd_free`).
    fn free_all(&mut self) {
        let t = UserTables::new();
        for i in 0..ENTRIES {
            let Some(l3) = table_addr(t.table(self.l2)[i]) else { continue };
            for &desc in t.table(l3).iter() {
                if let Some(pa) = page_addr(desc) {
                    free_page_at(pa);
                }
            }
            free_page_at(l3);
        }
        free_page_at(self.l2);
        free_page_at(self.l1);
        free_page_at(self.l0);
    }
}

/// Loads the kernel's own low table into `TTBR0`: kernel threads and idle
/// run on it (M4 plan, Decision 8).
pub fn activate_kernel_table() {
    let flags = local_irq_save();
    if LOADED.this().load(Relaxed) != 0 {
        load_kernel_table();
    }
    local_irq_restore(flags);
}

/// Runs `load`, which loads a table; with the feature `measure` it also takes
/// the time. The caller has masked IRQs.
fn timed(load: impl FnOnce()) {
    if !cfg!(feature = "measure") {
        return load();
    }
    let start = arch::read_cntvct();
    load();
    // At least 1: 0 means that no table was loaded.
    TABLE_TICKS.this().store((arch::read_cntvct() - start).max(1), Relaxed);
}

/// How many ticks of the counter the last load of a table took on this CPU,
/// with its TLB flush. 0 if there was none since the last call. The caller has
/// masked IRQs.
pub fn take_table_ticks() -> u64 {
    let ticks = TABLE_TICKS.this().load(Relaxed);
    TABLE_TICKS.this().store(0, Relaxed);
    ticks
}

/// Whether this CPU has a program's table loaded. For the self-tests.
pub fn user_table_loaded() -> bool {
    LOADED.this().load(Relaxed) != 0
}

/// The caller has masked IRQs.
fn load_kernel_table() {
    timed(|| {
        // SAFETY: the kernel's own low table, made by `paging_init`, lives as
        // long as the kernel and maps the kernel slot.
        unsafe { arch::switch_ttbr0(kernel_roots().low.as_u64()) }
    });
    LOADED.this().store(0, Release);
}

impl Drop for UserPageTable {
    /// # Panics
    ///
    /// If another CPU has the table loaded: that CPU could still walk it, and
    /// use pages that are free by then. (Linux lets a CPU keep the table of a
    /// dead process for a while, and counts it: `mmgrab_lazy_tlb`. `__mmdrop`,
    /// `kernel/fork.c:724`, warns if this CPU still has it.)
    fn drop(&mut self) {
        let l0 = self.l0.as_u64();
        // IRQs stay masked until the table is off this CPU's `TTBR0`.
        let flags = local_irq_save();
        if LOADED.this().load(Relaxed) == l0 {
            load_kernel_table();
        }
        local_irq_restore(flags);
        // Nobody can load it any more: this is the last user. `Acquire`: who
        // sees that a CPU has another table also knows that its TLB is flushed.
        if let Some(cpu) = LOADED.iter().position(|loaded| loaded.load(Acquire) == l0) {
            panic!("BUG: page table freed while CPU {cpu} has it loaded");
        }
        // Loaded nowhere, and on every CPU that had it the TLB entries went
        // with the next `TTBR0` change (`tlbi vmalle1`), so the pages may go.
        self.free_all();
    }
}
