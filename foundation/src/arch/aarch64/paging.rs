// SPDX-License-Identifier: GPL-2.0-only
//! The boot page tables, built while the MMU is off, and the two roots: the
//! kernel's high half is always in `TTBR1`, and `TTBR0` has a program's table
//! or the kernel's own low one. Linux counterpart: `paging_init` with
//! `map_mem`/`map_kernel` (`arch/arm64/mm/mmu.c`), and
//! `early_pgtable_alloc`, which also takes table pages from memblock.

use super::{irqchip, mmu, rtc, uart};
use crate::mm::{kernel_roots, read_kernel_tables};
use klib::arch::aarch64::Pte;
use klib::arch::aarch64::layout::{Root, boot_mappings};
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

/// Where the image's sections are. The image runs identity-mapped, so a
/// symbol's address is its physical address.
pub(crate) fn image_layout() -> ImageLayout {
    // Taking the address of an extern static is safe; we never read through it.
    let range = |start: *const u8, end: *const u8| {
        PhysRange::from_bounds(PhysAddr::new(start as u64), PhysAddr::new(end as u64))
            .unwrap_or(PhysRange::EMPTY)
    };
    ImageLayout {
        text: range(&raw const __image_start, &raw const __text_end),
        rodata: range(&raw const __rodata_start, &raw const __rodata_end),
        data: range(&raw const __data_start, &raw const __data_end),
        stack: range(&raw const __stack_bottom, &raw const __stack_top),
    }
}

/// Where the image's byte at the physical address `pa` runs: at the same
/// address.
pub(crate) fn image_to_virt(pa: PhysAddr) -> u64 {
    pa.as_u64()
}

/// Where in physical memory the image's byte at `va` is.
pub(crate) fn image_to_phys(va: u64) -> PhysAddr {
    PhysAddr::new(va)
}

/// The kernel has a top-level table of its own, in `TTBR1_EL1`. No program's
/// table has a copy of its entries.
pub(crate) const TOP_LEVEL_IS_COPIED: bool = false;

/// The console UART, the GIC's two blocks and the clock chip.
pub(crate) const MAX_DEVICES: usize = 4;

/// The devices that `paging_init` must map: those that were found before it.
pub(crate) fn device_ranges() -> [Option<PhysRange>; MAX_DEVICES] {
    let [dist, cpu] = irqchip::mmio_ranges().map_or([None; 2], |gic| gic.map(Some));
    [uart::mmio_range(), dist, cpu, rtc::mmio_range()]
}

/// `paging_init` has mapped the devices of [`device_ranges`], in the same
/// order, at `vas`. From now on they are used there. Called right after the
/// MMU comes on, before anything prints.
pub(crate) fn devices_mapped(vas: [Option<VirtAddr>; MAX_DEVICES]) {
    let [port, dist, cpu, clock] = vas;
    if let Some(va) = port {
        crate::console::remap(va);
    }
    if let (Some(dist), Some(cpu)) = (dist, cpu) {
        irqchip::mark_mapped(dist, cpu);
    }
    if let Some(va) = clock {
        rtc::mark_mapped(va);
    }
}

/// Most tables the boot mappings may use. QEMU `virt` with 512 MiB needs 11.
const MAX_TABLES: usize = 64;

/// Page tables in pages taken from the boot memblock, used through their
/// physical address while the MMU is off (VA == PA). It hands out
/// references only to tables it allocated itself.
struct EarlyTables<'m> {
    memblock: &'m mut Memblock,
    owned: [PhysAddr; MAX_TABLES],
    len: usize,
}

impl EarlyTables<'_> {
    /// `pa` as a pointer, after checking it is one of our tables.
    ///
    /// # Panics
    ///
    /// If `pa` is any other address.
    fn ours(&self, pa: PhysAddr) -> *mut Table {
        let owned = self.owned.get(..self.len).unwrap_or(&[]);
        assert!(owned.contains(&pa), "EarlyTables: {:#x} is not a boot table", pa.as_u64());
        pa.as_u64() as usize as *mut Table
    }
}

impl TableMemory for EarlyTables<'_> {
    fn alloc_table(&mut self) -> Option<PhysAddr> {
        let slot = self.owned.get_mut(self.len)?;
        let pa = self.memblock.alloc(PAGE_SIZE, PAGE_SIZE)?;
        let p = pa.as_u64() as usize as *mut u64;
        for i in 0..ENTRIES {
            // SAFETY: memblock just reserved the page at `pa` for us alone.
            // It is boot-DT RAM, page-aligned, and the MMU is off, so VA ==
            // PA. Volatile keeps this a loop of aligned stores: a memset
            // could use `dc zva`, which faults while the MMU is off.
            unsafe { p.add(i).write_volatile(0) };
        }
        *slot = pa;
        self.len += 1;
        Some(pa)
    }

    fn table(&self, pa: PhysAddr) -> &Table {
        let p = self.ours(pa);
        // SAFETY: `ours` checked that `pa` is a page we allocated and zeroed
        // (reserved in memblock, so nobody else uses it). The MMU is off, so
        // the address is the pointer. The borrow is tied to `&self`, so no
        // `&mut` to it can exist at the same time.
        unsafe { &*p }
    }

    fn table_mut(&mut self, pa: PhysAddr) -> &mut Table {
        let p = self.ours(pa);
        // SAFETY: as in `table`; the borrow is tied to `&mut self`, so it is
        // the only one.
        unsafe { &mut *p }
    }
}

/// Builds the boot tables (layout B, see `klib::arch::aarch64::layout`) in pages from
/// `memblock`, then turns the MMU on. Returns the two roots, `(low, high)`.
///
/// The devices are mapped only at their `ioremap` addresses in `TTBR1`, so
/// once this returns, the console, the GIC and the clock chip must be used
/// there: nothing may print through the console's physical address any more.
///
/// # Safety
///
/// - The MMU is off and only one CPU runs.
/// - `memblock` is the boot memblock: its memory is real RAM, and whatever
///   it still hands out belongs to nobody (the image and DTB are reserved).
/// - `image`, `dtb` and `devices` are the real image, the DTB the kernel
///   still reads and the devices it drives (the console UART, the GIC, the
///   clock chip), so everything in use stays mapped (the devices at their
///   `ioremap` addresses).
pub(crate) unsafe fn enable_paging(
    memblock: &mut Memblock,
    image: &ImageLayout,
    dtb: PhysRange,
    devices: &[PhysRange],
    ram: &[PhysRange],
    lm: &LinearMap,
) -> Result<(PhysAddr, PhysAddr), MapError> {
    let mut tables = EarlyTables { memblock, owned: [PhysAddr::new(0); MAX_TABLES], len: 0 };
    let low = tables.alloc_table().ok_or(MapError::OutOfTables)?;
    let high = tables.alloc_table().ok_or(MapError::OutOfTables)?;
    boot_mappings(image, dtb, devices, ram, lm, |root, m| {
        let root = match root {
            Root::Low => low,
            Root::High => high,
        };
        map::<Pte>(&mut tables, root, &m)
    })?;
    // SAFETY: the MMU is off (caller). `low` maps the running image (text,
    // with this code; rodata; data; the stack, but not its guard page) and
    // the DTB, and `high` maps all RAM and the devices, as
    // `boot_mappings` emitted them, all without error. Nothing runs between
    // here and the caller's switch to the devices' `ioremap` addresses.
    unsafe { mmu::enable(low.as_u64(), high.as_u64()) };
    Ok((low, high))
}

/// The kernel's low table's `L1[1]` entry: the kernel slot, which every
/// process table copies. Panics if the kernel's low table has no `L1` table,
/// which [`enable_paging`] always makes.
fn kernel_slot_entry() -> u64 {
    read_kernel_tables(|t, roots| {
        let Some(l1) = Pte::table_addr(t.table(roots.low)[0]) else {
            panic!("kernel low table: L0[0] is not a table");
        };
        t.table(l1)[1]
    })
}

/// Puts the kernel's part into a new process table, whose level-0 and first
/// level-1 tables are `root` and `l1` (Linux `pgd_alloc` copying the kernel
/// entries, `arch/arm64/mm/pgd.c:31`). On ARM64 it is the kernel slot,
/// `l1[1]`.
pub(crate) fn init_user_root(t: &mut impl TableMemory, _root: PhysAddr, l1: PhysAddr) {
    t.table_mut(l1)[1] = kernel_slot_entry();
}

/// Loads a process table into this CPU's `TTBR0` (Linux `cpu_switch_mm`).
///
/// # Safety
///
/// `root` is the level-0 table of a complete process table, whose kernel part
/// is from [`init_user_root`]. It must stay alive while it is loaded on this
/// CPU.
pub(crate) unsafe fn load_user_table(root: PhysAddr) {
    // SAFETY: `L1[1]` of the table is the kernel's own slot entry, so the
    // kernel's low mappings are unchanged; the caller vouches for the rest.
    unsafe { mmu::switch_ttbr0(root.as_u64()) }
}

/// Loads the kernel's own low table into this CPU's `TTBR0`, in place of a
/// program's.
pub(crate) fn load_kernel_table() {
    // SAFETY: the kernel's own low table, made by `paging_init`, lives as
    // long as the kernel and maps the kernel slot.
    unsafe { mmu::switch_ttbr0(kernel_roots().low.as_u64()) }
}
