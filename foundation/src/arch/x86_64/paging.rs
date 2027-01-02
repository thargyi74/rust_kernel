// SPDX-License-Identifier: GPL-2.0-only
//! The kernel's own page table, which replaces the early one of `head.rs`, and
//! the change between it and a program's. Linux counterpart: `init_mem_mapping`
//! (`arch/x86/mm/init.c`), `pgd_ctor` (`arch/x86/mm/pgtable.c`) and
//! `arch/x86/mm/tlb.c`.
//!
//! There is one top-level table at a time. The entries of its upper half are
//! the kernel's, and every program's table has a copy of them. So all that the
//! kernel will ever need are made here, and never change again.

use super::cpu::{invlpg, write_cr3};
use crate::mm::{kernel_roots, read_kernel_tables};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use klib::arch::x86_64::Pte;
use klib::arch::x86_64::layout::{IMAGE_OFFSET, LATE_SLOTS, PAGE_OFFSET, boot_mappings};
use klib::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange, VirtAddr};
use klib::mm::layout::{ImageLayout, LinearMap};
use klib::mm::map::MapError;
use klib::mm::memblock::Memblock;
use klib::mm::pgtable::{ENTRIES, PteFormat, Table, TableMemory, map};

unsafe extern "C" {
    // Section boundaries from kernel.ld, all page-aligned.
    static __image_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __data_end: u8;
    static __stack_bottom: u8;
    static __stack_top: u8;
}

/// How much of the physical memory `head.rs` has mapped.
pub(super) const EARLY_MAPPED: u64 = 4 << 30;

/// Every program's table has a copy of the kernel's top-level entries.
pub(crate) const TOP_LEVEL_IS_COPIED: bool = true;

/// Whether [`enable_paging`] has run.
static TABLES_LOADED: AtomicBool = AtomicBool::new(false);

/// Whether `paging_init` has loaded the kernel's tables. Before that the early
/// ones of `head.rs` are in use.
pub(crate) fn kernel_tables_loaded() -> bool {
    TABLES_LOADED.load(Relaxed)
}

/// Where the image's byte at the physical address `pa` runs.
pub(crate) fn image_to_virt(pa: PhysAddr) -> u64 {
    pa.as_u64() + IMAGE_OFFSET
}

/// Where in physical memory the image's byte at `va` is (Linux
/// `__pa_symbol`).
pub(crate) fn image_to_phys(va: u64) -> PhysAddr {
    match va.checked_sub(IMAGE_OFFSET) {
        Some(pa) => PhysAddr::new(pa),
        None => panic!("image_to_phys: {va:#x} is not in the image"),
    }
}

/// The physical addresses of the image's sections.
pub(crate) fn image_layout() -> ImageLayout {
    // Taking the address of an extern static is safe; we never read through it.
    let range = |start: *const u8, end: *const u8| {
        PhysRange::from_bounds(image_to_phys(start as u64), image_to_phys(end as u64)).unwrap_or(PhysRange::EMPTY)
    };
    ImageLayout {
        text: range(&raw const __image_start, &raw const __text_end),
        rodata: range(&raw const __rodata_start, &raw const __rodata_end),
        data: range(&raw const __data_start, &raw const __data_end),
        stack: range(&raw const __stack_bottom, &raw const __stack_top),
    }
}

/// The end of the boot stack.
pub(super) fn boot_stack_top() -> u64 {
    (&raw const __stack_top) as u64
}

/// The I/O APIC; Task 9 finds it.
pub(crate) const MAX_DEVICES: usize = 1;

/// The devices that `paging_init` must map: those that were found before it.
/// The serial port is no such device: it has I/O ports.
pub(crate) fn device_ranges() -> [Option<PhysRange>; MAX_DEVICES] {
    [None]
}

/// `paging_init` has mapped the devices of [`device_ranges`], in the same
/// order, at `vas`.
pub(crate) fn devices_mapped(_vas: [Option<VirtAddr>; MAX_DEVICES]) {}

/// Most tables the boot mappings may use. 512 MiB of RAM need about 15, and
/// each further GiB needs one. So a machine with more than about 110 GiB does not
/// start (`OutOfTables`).
const MAX_TABLES: usize = 128;

/// Page tables in pages taken from the boot memblock, used through the early
/// linear map. It hands out references only to tables it allocated itself.
struct EarlyTables<'m> {
    memblock: &'m mut Memblock,
    owned: [PhysAddr; MAX_TABLES],
    len: usize,
}

impl EarlyTables<'_> {
    /// Where the early linear map has the page `pa`.
    fn early_va(pa: PhysAddr) -> usize {
        (PAGE_OFFSET + pa.as_u64()) as usize
    }

    /// `pa` as a pointer, after checking it is one of our tables.
    ///
    /// # Panics
    ///
    /// If `pa` is any other address.
    fn ours(&self, pa: PhysAddr) -> *mut Table {
        let owned = self.owned.get(..self.len).unwrap_or(&[]);
        assert!(owned.contains(&pa), "EarlyTables: {:#x} is not a boot table", pa.as_u64());
        Self::early_va(pa) as *mut Table
    }
}

impl TableMemory for EarlyTables<'_> {
    fn alloc_table(&mut self) -> Option<PhysAddr> {
        let slot = self.owned.get_mut(self.len)?;
        // The early tables do not reach higher.
        let pa = self.memblock.alloc_below(PAGE_SIZE, PAGE_SIZE, EARLY_MAPPED)?;
        let p = Self::early_va(pa) as *mut u64;
        // SAFETY: memblock just reserved the page at `pa` for us alone. It is
        // RAM below 4 GiB, which the early linear map has read-write.
        unsafe { p.write_bytes(0, ENTRIES) };
        *slot = pa;
        self.len += 1;
        Some(pa)
    }

    fn table(&self, pa: PhysAddr) -> &Table {
        let p = self.ours(pa);
        // SAFETY: `ours` checked that `pa` is a page we allocated and zeroed
        // (reserved in memblock, so nobody else uses it), and the early linear
        // map has it. The borrow is tied to `&self`, so no `&mut` to it can
        // exist at the same time.
        unsafe { &*p }
    }

    fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
        let p = self.ours(pa);
        // SAFETY: as in `table`; the borrow is tied to `&mut self`, so it is
        // the only one.
        unsafe { &mut *p }
    }
}

/// Builds the kernel's table (see `klib::arch::x86_64::layout`) in pages from
/// `memblock`, then loads it. The mapping of low addresses is gone after that.
/// Returns the root twice: this CPU has no second one for the upper half.
///
/// # Safety
///
/// - The early tables of `head.rs` are loaded and only one CPU runs.
/// - This CPU has the control registers of `cpu::set_control_registers`.
/// - `memblock` is the boot memblock: its memory is real RAM, and whatever it
///   still hands out belongs to nobody.
/// - `image` and `devices` are the real image and the devices that the kernel
///   drives, so everything in use stays mapped.
pub(crate) unsafe fn enable_paging(
    memblock: &mut Memblock,
    image: &ImageLayout,
    _boot_data: PhysRange,
    devices: &[PhysRange],
    ram: &[PhysRange],
    lm: &LinearMap,
) -> Result<(PhysAddr, PhysAddr), MapError> {
    let mut tables = EarlyTables { memblock, owned: [PhysAddr::new(0); MAX_TABLES], len: 0 };
    let root = tables.alloc_table().ok_or(MapError::OutOfTables)?;
    boot_mappings(image, devices, ram, lm, |m| map::<Pte>(&mut tables, root, &m))?;
    for slot in LATE_SLOTS {
        if !Pte::is_valid(tables.table(root)[slot]) {
            let next = tables.alloc_table().ok_or(MapError::OutOfTables)?;
            tables.table_mut(root)[slot] = Pte::table(next);
        }
    }
    // SAFETY: the table maps the running image at the addresses in use (text,
    // with this code; rodata; data; the stack, but not its guard page) and all
    // RAM, as `boot_mappings` emitted them, all without error. Its pages are
    // never given back.
    unsafe { write_cr3(root.as_u64()) };
    TABLES_LOADED.store(true, Relaxed);
    Ok((root, root))
}

/// Puts the kernel's part into a new process table, whose level-0 table is
/// `root`: the upper half of the top level (Linux `pgd_ctor`).
pub(crate) fn init_user_root(t: &mut impl TableMemory, root: PhysAddr, _l1: PhysAddr) {
    let mut kernel_half = [0; ENTRIES / 2];
    read_kernel_tables(|kernel, roots| kernel_half.copy_from_slice(&kernel.table(roots.high)[ENTRIES / 2..]));
    t.table_mut(root)[ENTRIES / 2..].copy_from_slice(&kernel_half);
}

/// Loads a process table on this CPU (Linux `load_new_mm_cr3`).
///
/// # Safety
///
/// `root` is the level-0 table of a complete process table, whose kernel part
/// is from [`init_user_root`]. It must stay alive while it is loaded on this
/// CPU.
pub(crate) unsafe fn load_user_table(root: PhysAddr) {
    // SAFETY: the upper half is the kernel's own, so the kernel's mappings are
    // unchanged; the caller vouches for the rest.
    unsafe { write_cr3(root.as_u64()) }
}

/// Loads the kernel's own table, in place of a program's.
pub(crate) fn load_kernel_table() {
    // SAFETY: the kernel's own table, made by `paging_init`, lives as long as
    // the kernel and maps all of it.
    unsafe { write_cr3(kernel_roots().high.as_u64()) }
}

/// Makes a new table entry visible to the next access (Linux
/// `arch_sync_kernel_mappings` has nothing to do here either): the CPU never
/// remembers that an address was not mapped. Only the compiler must keep the
/// order.
pub(crate) fn pte_barrier() {
    compiler_barrier();
}

/// Orders the zeroing of a new page table before the store of the entry that
/// links it in. The CPU keeps the order of stores by itself.
pub(crate) fn table_publish_barrier() {
    compiler_barrier();
}

/// The compiler moves no load or store across this (`barrier`).
fn compiler_barrier() {
    // SAFETY: there is no instruction in it.
    unsafe { core::arch::asm!("", options(nostack, preserves_flags)) };
}

/// Makes code that was just written visible to instruction fetch. This CPU
/// does that by itself, also if the code was written at another address and on
/// another CPU (Linux `flush_icache_range` is empty on x86).
pub(crate) fn sync_icache(_start: u64, _len: u64) {
    compiler_barrier();
}

/// Flushes the TLB for every page of `[start, start + size)` of the kernel's
/// half, after their entries were cleared (Linux `flush_tlb_kernel_range`).
/// x86-64: the flush on the other CPUs comes with Task 20. Until then only one
/// CPU runs (`start_secondary`).
pub(crate) fn flush_tlb_kernel_range(start: u64, size: u64) {
    flush_pages(start & !(PAGE_SIZE - 1), start.saturating_add(size));
}

/// Drops the cached translations of the user pages in `[start, end)`, both
/// page-aligned, after their entries were cleared (Linux `flush_tlb_range`).
/// x86-64: the flush on the other CPUs comes with Task 20.
pub(crate) fn flush_tlb_user_range(start: u64, end: u64) {
    flush_pages(start, end);
}

fn flush_pages(mut va: u64, end: u64) {
    while va < end {
        invlpg(va);
        // No range goes to the last page of the address space.
        va = va.saturating_add(PAGE_SIZE);
    }
}
