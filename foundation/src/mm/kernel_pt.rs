// SPDX-License-Identifier: GPL-2.0-only
//! Changes to the kernel's own page tables once the MMU is on: mapping and
//! unmapping kernel stacks. Linux counterpart:
//! `vmap_pages_range` and `vunmap_range` (`mm/vmalloc.c`), with
//! `flush_tlb_kernel_range` (`arch/arm64/include/asm/tlbflush.h`).

use crate::arch;
use crate::mm::{KernelRoots, alloc_pages, kernel_roots};
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::arch::native::Pte;
use klib::mm::addr::{PhysAddr, VirtAddr};
use klib::mm::layout::LinearMap;
use klib::mm::map::{MapError, Mapping};
use klib::mm::pgtable::{ENTRIES, PteFormat, Table, TableMemory, map, translate, unmap};

/// Serialises every change to, and every walk of, the kernel's tables
/// (Linux: `init_mm.page_table_lock`). Never taken in interrupt context.
static KERNEL_PT: SpinLock<()> = SpinLock::new(());

/// Pages that [`LinearTables`] took for tables. Written under [`KERNEL_PT`],
/// so a load and a store are enough.
static NR_TABLES: AtomicU64 = AtomicU64::new(0);

/// How many pages the kernel's tables have taken from the page allocator, for
/// the leak self-test. They are never given back.
pub fn nr_kernel_tables() -> u64 {
    NR_TABLES.load(Relaxed)
}

/// Page tables reached through the linear map (Linux: `__va` of a table's
/// physical address). New tables come from the page allocator, zeroed, and
/// are never given back: a kernel area's tables live as long as the kernel.
///
/// Only this module makes one, and only while it holds [`KERNEL_PT`], so
/// the references it hands out are the only ones to those tables.
pub(crate) struct LinearTables {
    lm: LinearMap,
}

impl LinearTables {
    /// `pa` as a pointer to a table, through the linear map.
    fn ptr(&self, pa: PhysAddr) -> *mut Table {
        self.lm.phys_to_virt(pa).as_u64() as usize as *mut Table
    }
}

impl TableMemory for LinearTables {
    fn alloc_table(&mut self) -> Option<PhysAddr> {
        let pages = alloc_pages(0)?;
        let pa = pages.addr();
        // SAFETY: `alloc_pages` just gave us this page, so nothing else
        // uses it, and the linear map covers all RAM read-write (`MmuOn`;
        // only the image's text and rodata alias is read-only, and the
        // image is never handed out). The page is aligned for `Table`.
        unsafe { self.ptr(pa).cast::<u64>().write_bytes(0, ENTRIES) };
        // The zeros must be visible before the descriptor that links the
        // table in (the Part 1 review's deferred barrier).
        arch::table_publish_barrier();
        NR_TABLES.store(NR_TABLES.load(Relaxed) + 1, Relaxed);
        // The page now belongs to the table tree for good. `Pages` has no
        // `Drop`: letting it go keeps the page allocated.
        Some(pa)
    }

    fn table(&self, pa: PhysAddr) -> &Table {
        // SAFETY: `klib`'s walker passes only the root and addresses it read
        // from table descriptors (the same trust `foundation` gives `klib`'s
        // buddy allocator). The root is a boot table from `paging_init`, in
        // memblock-reserved RAM, and every other table came from
        // `alloc_table`; all are in the linear map, page-aligned, and owned
        // by the table tree alone. `KERNEL_PT` is held for this value's
        // whole life, and the borrow is tied to `&self`, so no `&mut` to the
        // table exists at the same time.
        unsafe { &*self.ptr(pa) }
    }

    fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
        // SAFETY: as in `table`; the borrow is tied to `&mut self`, so it is
        // the only one.
        unsafe { &mut *self.ptr(pa) }
    }
}

/// The kernel's roots, and the lock that makes `LinearTables` sound.
fn with_tables<R>(f: impl FnOnce(&mut LinearTables, KernelRoots) -> R) -> R {
    let _guard = KERNEL_PT.lock();
    let roots = kernel_roots();
    f(&mut LinearTables { lm: roots.lm }, roots)
}

/// Maps `m` into the kernel's high half. The new entries are visible
/// when this returns. On an error, pages before the failing one may stay
/// mapped (see `klib::mm::pgtable::map`).
///
/// # Panics
///
/// If the top-level table would need a new entry, and each program's table has
/// a copy of it: the running programs would not get the entry. `paging_init`
/// has made all that the kernel needs.
pub(crate) fn map_kernel(m: &Mapping) -> Result<(), MapError> {
    with_tables(|t, roots| {
        if arch::TOP_LEVEL_IS_COPIED {
            let slot = (m.va.as_u64() >> 39) as usize % ENTRIES;
            assert!(Pte::is_valid(t.table(roots.high)[slot]), "map_kernel: no top-level entry for {:#x}", m.va.as_u64());
        }
        map::<Pte>(t, roots.high, m)
    })?;
    arch::pte_barrier();
    Ok(())
}

/// Takes `[va, va + size)` out of the kernel's high half and flushes
/// the TLB for it, so that when this returns, no access reaches the old
/// pages and they may be freed. Every page must be mapped by a page entry
/// (`klib::mm::pgtable::unmap`).
pub(crate) fn unmap_kernel(va: VirtAddr, size: u64) -> Result<(), MapError> {
    with_tables(|t, roots| unmap::<Pte>(t, roots.high, va, size))?;
    arch::flush_tlb_kernel_range(va.as_u64(), size);
    Ok(())
}

/// The physical address the kernel's tables map `va` to, or `None` (for
/// self-tests). The half `va` is in chooses the root.
pub fn kernel_translate(va: VirtAddr) -> Option<PhysAddr> {
    with_tables(|t, roots| {
        let root = if va.as_u64() >> 63 == 1 { roots.high } else { roots.low };
        translate::<Pte>(t, root, va).map(|(pa, _)| pa)
    })
}

/// Lets `f` read the kernel's tables, for the architecture's own entries.
pub(crate) fn read_kernel_tables<R>(f: impl FnOnce(&LinearTables, KernelRoots) -> R) -> R {
    with_tables(|t, roots| f(t, roots))
}
