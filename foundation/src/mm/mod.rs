// SPDX-License-Identifier: GPL-2.0-only
//! Physical memory, the kernel page tables and the MMU. Linux counterpart:
//! `arm64_memblock_init` (`arch/arm64/mm/init.c`) and `paging_init`
//! (`arch/arm64/mm/mmu.c`). The algorithms are in `klib::mm` and
//! `klib::arch`.

use crate::boot::BootFdt;
use crate::sync::SpinLock;
use crate::arch::{self, irqchip};
use crate::{console, rtc};
use core::ops::Deref;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use klib::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange};
use klib::mm::buddy::{BuddyAllocator, Frame, PageBlock};
use klib::mm::layout::{ImageLayout, LinearMap, PAGE_OFFSET, THREAD_ALIGN, THREAD_SIZE, ioremap_va};
use klib::mm::map::MapError;
use klib::mm::memblock::{MAX_REGIONS, Memblock, MemblockError};

#[cfg(feature = "test-smp-reserve")]
pub mod floor_watch;
pub mod heap;
mod kernel_pt;
pub mod kstack;
pub mod user_pt;

pub use kernel_pt::{kernel_translate, nr_kernel_tables};

/// Set once the boot memblock exists. Only a plain load and store, because
/// it runs with the MMU off; that is enough with one CPU and no interrupts.
/// The other CPUs start much later, and only ever find it set.
static BOOT_MEMBLOCK_MADE: AtomicBool = AtomicBool::new(false);

/// The boot memblock: RAM from the boot device tree, with the kernel image,
/// the device tree and every `/memreserve/` entry reserved (Linux: the
/// global `memblock` after `arm64_memblock_init`).
///
/// Only `foundation` makes it, and only once. So the RAM it lists is real,
/// and the pages it hands out belong to nobody else. That is why
/// [`paging_init`] and [`init_page_allocator`] take it, and not a plain
/// [`Memblock`], which safe code can fill with any ranges (Decision 7 of
/// the M2 plan). It reads like a `Memblock` through `Deref`.
///
/// Limit: `/reserved-memory` nodes are not reserved yet (QEMU `virt` has
/// none). On a machine that has them, firmware memory would be handed out.
pub struct BootMemblock {
    memblock: Memblock,
    dtb: PhysRange,
}

impl BootMemblock {
    /// Fills the memblock from the boot device tree's memory nodes and
    /// reserves the image (from the linker), the device tree (where `fdt`
    /// really lies) and the `/memreserve/` entries.
    ///
    /// # Panics
    ///
    /// On a second call: two boot memblocks would hand out the same pages.
    pub fn new(fdt: &BootFdt) -> Result<BootMemblock, MemblockError> {
        if BOOT_MEMBLOCK_MADE.load(Relaxed) {
            panic!("BootMemblock::new called twice");
        }
        let layout = arch::image_layout();
        // The whole image, the stack's guard page included.
        let Some(image) = PhysRange::from_bounds(layout.text.start(), layout.stack.end()) else {
            panic!("BootMemblock: bad image layout {:?}", layout);
        };
        let bytes = fdt.bytes();
        let Some(dtb) = PhysRange::new(PhysAddr::new(bytes.as_ptr() as u64), bytes.len() as u64) else {
            panic!("BootMemblock: bad device tree range");
        };
        let memblock = Memblock::from_device_tree(fdt, &[image, dtb])?;
        BOOT_MEMBLOCK_MADE.store(true, Relaxed);
        Ok(BootMemblock { memblock, dtb })
    }
}

impl Deref for BootMemblock {
    type Target = Memblock;

    fn deref(&self) -> &Memblock {
        &self.memblock
    }
}

/// Proof that the MMU is on with the kernel's tables. Only [`paging_init`]
/// makes one.
pub struct MmuOn {
    lm: LinearMap,
}

impl MmuOn {
    /// The linear map of all RAM.
    pub fn linear_map(&self) -> &LinearMap {
        &self.lm
    }
}

#[derive(Debug)]
pub enum PagingError {
    /// The boot mappings could not be built.
    Map(MapError),
    /// There is no console UART to map.
    NoConsole,
    /// A known value read through the linear map came back wrong.
    LinearMapCheckFailed,
    /// The MMU is already on, so `paging_init` ran before.
    AlreadyOn,
    /// The boot stack is not `THREAD_SIZE` long and `THREAD_ALIGN`-aligned,
    /// so the entry code's overflow check would not work on it.
    BadBootStack,
}

/// A known value, read back through its linear alias once the MMU is on.
static CHECK: u64 = 0x5a5a_1234_5678_a5a5;

/// The kernel's own page tables and its linear map, as `paging_init` left
/// them (Linux: `swapper_pg_dir` and `memstart_addr`). The kernel-stack
/// code maps into `high`; each process table shares `low`'s kernel slot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KernelRoots {
    pub(crate) low: PhysAddr,
    pub(crate) high: PhysAddr,
    pub(crate) lm: LinearMap,
}

/// Set once, by [`paging_init`].
static KERNEL_ROOTS: SpinLock<Option<KernelRoots>> = SpinLock::new(None);

/// The kernel's roots.
///
/// # Panics
///
/// Before `paging_init`: nothing that needs them (a page, a kernel stack)
/// can exist yet.
pub(crate) fn kernel_roots() -> KernelRoots {
    match *KERNEL_ROOTS.lock() {
        Some(roots) => roots,
        None => panic!("kernel page tables used before paging_init"),
    }
}

/// Whether the MMU is on.
pub fn mmu_enabled() -> bool {
    arch::mmu_enabled()
}

/// Builds the kernel page tables in pages from `memblock` and turns the
/// MMU on (Linux: `paging_init`). Afterwards the image and the device tree
/// work as before, at the same addresses, and all RAM is also mapped at
/// `PAGE_OFFSET` (layout B, see `klib::mm::layout`). The console, the GIC (if
/// `irq::probe` found it) and the clock chip (if `rtc::probe` found one) move
/// to their `ioremap` addresses in `TTBR1`. Nothing is mapped for EL0: each
/// process has its own table.
pub fn paging_init(memblock: &mut BootMemblock) -> Result<MmuOn, PagingError> {
    if arch::mmu_enabled() {
        return Err(PagingError::AlreadyOn);
    }
    let stack = arch::image_layout().stack;
    if stack.size() != THREAD_SIZE || !stack.start().is_aligned(THREAD_ALIGN) {
        return Err(PagingError::BadBootStack);
    }
    let (base, size) = console::mmio_range().ok_or(PagingError::NoConsole)?;
    let uart = PhysRange::new(PhysAddr::new(base as u64), size as u64).ok_or(PagingError::NoConsole)?;
    let gic = irqchip::mmio_ranges();
    let clock = rtc::mmio_range();
    let mut devices = [uart; 4];
    let mut n_devices = 1;
    for device in gic.into_iter().flatten().chain(clock) {
        devices[n_devices] = device;
        n_devices += 1;
    }
    let lowest = memblock.memory().iter().map(|r| r.start()).min();
    let lm = LinearMap::new(PAGE_OFFSET, lowest.ok_or(PagingError::Map(MapError::ImageOutsideRam))?);
    // `enable_paging` borrows the memblock mutably, so copy the RAM list.
    let mut ram = [PhysRange::EMPTY; MAX_REGIONS];
    let n = memblock.memory().len().min(MAX_REGIONS);
    for (to, from) in ram.iter_mut().zip(memblock.memory()) {
        *to = *from;
    }
    // Where the devices will be, worked out before the MMU comes on:
    // afterwards nothing can print until the console has moved there.
    let io = |r: PhysRange| ioremap_va(r.start()).ok_or(PagingError::Map(MapError::OutOfRange));
    let uart_va = io(uart)?;
    let gic_va = match gic {
        Some([dist, cpu]) => Some((io(dist)?, io(cpu)?)),
        None => None,
    };
    let clock_va = clock.map(io).transpose()?;
    let image = arch::image_layout();
    let dtb = memblock.dtb;
    // SAFETY: the MMU is off (checked above) and M2 runs one CPU. The
    // memblock is the boot memblock: only `BootMemblock::new` makes one.
    // The image layout comes from the linker, `dtb` is where the boot
    // device tree really lies, and the devices are the console's live
    // window, and the GIC and the clock chip that `irq::probe` and
    // `rtc::probe` found in the boot device tree.
    let roots = unsafe {
        arch::enable_paging(&mut memblock.memblock, &image, dtb, &devices[..n_devices], &ram[..n], &lm)
    };
    let (low, high) = roots.map_err(PagingError::Map)?;
    // The MMU is on, and the devices are only in `TTBR1`: move to them
    // before anything prints.
    console::remap(uart_va);
    if let Some((dist, cpu)) = gic_va {
        irqchip::mark_mapped(dist, cpu);
    }
    if let Some(va) = clock_va {
        rtc::mark_mapped(va);
    }
    *KERNEL_ROOTS.lock() = Some(KernelRoots { low, high, lm });

    let va = lm.phys_to_virt(PhysAddr::new(&raw const CHECK as u64));
    // SAFETY: the MMU is on and the linear map covers all RAM, which holds
    // the image (`boot_mappings` checked it), so `va` is a mapped, aligned
    // alias of `CHECK`. Reading it has no side effects.
    let seen = unsafe { (va.as_u64() as usize as *const u64).read_volatile() };
    if seen != CHECK {
        return Err(PagingError::LinearMapCheckFailed);
    }
    Ok(MmuOn { lm })
}

/// Where the kernel image lies, from the linker (for the `Memory:` line).
pub fn image_layout() -> ImageLayout {
    arch::image_layout()
}

/// Bytes at the bottom of the boot stack never used so far: `head.rs`
/// painted it with `kstack::STACK_PAINT` before the first Rust code ran.
pub fn boot_stack_unused() -> u64 {
    let stack = arch::image_layout().stack;
    // SAFETY: the boot stack lies in the image, identity-mapped read-write
    // in `TTBR0` (and the MMU is off before `paging_init`, where the
    // address is the memory). The linker aligns it to `THREAD_ALIGN`, so to
    // 8 bytes. It is the live stack: `painted_bytes` reads it word by word,
    // volatile, and makes no reference.
    unsafe { kstack::painted_bytes(stack.start().as_u64() as usize as *const u64, stack.size()) }
}

/// The page allocator, once [`init_page_allocator`] has run (Linux: the
/// zone's `free_area`). Lock order: the heap lock first, then this one.
static PAGES: SpinLock<Option<BuddyAllocator<'static>>> = SpinLock::new(None);

/// How many pages were free when the page allocator began. Written once, by
/// [`init_page_allocator`].
static TOTALRAM_PAGES: AtomicU64 = AtomicU64::new(0);

/// Hands all free memory of the boot memblock to the buddy allocator
/// (Linux: `memblock_free_all` from `mm_core_init`). Inside `foundation`:
/// - the frame array is taken from the memblock in whole pages, so all of
///   it is in the linear map, and covers the lowest to the highest RAM pfn;
/// - it is filled with [`Frame::RESERVED`] through the linear map;
/// - the memblock's free ranges, without the array, go to the buddy.
///
/// No `BuddyAllocator` and no frame array come in from outside, because
/// safe code can build either over any pfns (Decision 7 of the M2 plan).
///
/// # Panics
///
/// If an allocator is already installed, or the frame array doesn't fit.
pub fn init_page_allocator(memblock: BootMemblock, mmu: &MmuOn) {
    let mut pages = PAGES.lock();
    if pages.is_some() {
        panic!("init_page_allocator: a page allocator is already installed");
    }
    let mut memblock = memblock.memblock;
    let lowest = memblock.memory().iter().map(|r| r.start()).min();
    let highest = memblock.memory().iter().map(|r| r.end()).max();
    let (Some(lowest), Some(highest)) = (lowest, highest) else {
        panic!("init_page_allocator: no memory");
    };
    let base = lowest.pfn();
    let Some(end) = highest.align_up(PAGE_SIZE) else {
        panic!("init_page_allocator: memory ends past the last page");
    };
    let count = end.pfn().as_u64() - base.as_u64();
    let bytes = count.checked_mul(size_of::<Frame>() as u64).and_then(|b| b.checked_next_multiple_of(PAGE_SIZE));
    let Some(pa) = bytes.and_then(|b| memblock.alloc(b, PAGE_SIZE)) else {
        panic!("init_page_allocator: no room for {} frames", count);
    };
    let frames = mmu.linear_map().phys_to_virt(pa).as_u64() as usize as *mut Frame;
    let count = count as usize;
    for i in 0..count {
        // SAFETY: `memblock.alloc` gave whole pages of RAM for `count`
        // frames, page-aligned (enough for `Frame`). The memblock is the
        // boot memblock, so they belong to nobody else, and `MmuOn` proves
        // the linear map covers all RAM read-write (only the image's text
        // and rodata alias is read-only, and the image is reserved).
        unsafe { frames.add(i).write(Frame::RESERVED) };
    }
    // SAFETY: the same pages, now holding `count` initialised frames. The
    // memblock is consumed here and the range stays reserved in it, so the
    // buddy never hands the pages out and nothing else can reach them: this
    // slice is their only user for the rest of the kernel's life.
    let frames: &'static mut [Frame] = unsafe { core::slice::from_raw_parts_mut(frames, count) };
    let buddy = memblock.into_page_allocator(frames, base);
    TOTALRAM_PAGES.store(buddy.free_pages(), Relaxed);
    *pages = Some(buddy);
}

/// 2^order pages from [`alloc_pages`]. Only `alloc_pages` makes one, and it
/// is neither `Clone` nor `Copy`, so a block can be freed only once, and
/// only to the allocator it came from.
pub struct Pages {
    block: PageBlock,
}

impl Pages {
    pub fn addr(&self) -> PhysAddr {
        self.block.addr()
    }

    pub fn order(&self) -> u8 {
        self.block.order()
    }

    /// Size in bytes.
    pub fn size(&self) -> u64 {
        self.block.size()
    }
}

/// 2^order contiguous pages (Linux: `alloc_pages`). `None` if no block is
/// big enough or no allocator is installed yet.
pub fn alloc_pages(order: u8) -> Option<Pages> {
    PAGES.lock().as_mut()?.alloc(order).map(|block| Pages { block })
}

/// How many pages must stay free for the kernel when one goes to a user
/// program. 0 until [`set_user_floor`]. A plain load and store.
static USER_FLOOR: AtomicU64 = AtomicU64::new(0);

/// From now on, no page goes to a user program unless `pages` pages stay free
/// after it (M7 plan, Decision 11). A kernel allocation that fails is a panic,
/// so it may use these. Linux has watermarks for this (`min_free_kbytes` and
/// `__zone_watermark_ok`, `mm/page_alloc.c:275`, `:3598`). The kernel calls
/// this once, before the first user program.
pub fn set_user_floor(pages: u64) {
    USER_FLOOR.store(pages, Relaxed);
}

/// The number from [`set_user_floor`].
pub fn user_floor() -> u64 {
    USER_FLOOR.load(Relaxed)
}

/// One page for a user program, or for its page table. `None` if only the
/// kernel's reserve would be left. The check and the allocation are one step,
/// under the allocator's lock: two CPUs that both see the last free page above
/// the floor must not both take one.
pub(crate) fn alloc_user_page() -> Option<Pages> {
    let mut pages = PAGES.lock();
    let buddy = pages.as_mut()?;
    let floor = user_floor();
    let block = if buddy.free_pages() > floor { buddy.alloc(0) } else { None };
    #[cfg(feature = "test-smp-reserve")]
    let seen = floor_watch::record(buddy.free_pages(), floor, block.is_some());
    drop(pages);
    #[cfg(feature = "test-smp-reserve")]
    floor_watch::check(seen);
    block.map(|block| Pages { block })
}

/// Gives pages from [`alloc_pages`] back (Linux: `__free_pages`).
pub fn free_pages(pages: Pages) {
    match PAGES.lock().as_mut() {
        Some(buddy) => buddy.free(pages.block),
        None => panic!("free_pages: no page allocator"),
    }
}

/// Gives back one page known only by its physical address, such as a
/// page table or a user page found through a descriptor. Panics if `pa`
/// does not head an allocated order-0 block (the buddy allocator checks).
pub(crate) fn free_page_at(pa: PhysAddr) {
    match PAGES.lock().as_mut() {
        Some(buddy) => {
            if buddy.free_raw(pa.pfn(), 0).is_err() {
                panic!("free_page_at: {:#x} is not an allocated page", pa.as_u64());
            }
        }
        None => panic!("free_page_at: no page allocator"),
    }
}

/// How many pages the page allocator got at the boot: all RAM but the kernel's
/// image and what the boot has used (Linux: `totalram_pages`). 0 before it
/// exists.
pub fn totalram_pages() -> u64 {
    TOTALRAM_PAGES.load(Relaxed)
}

/// Free pages in the page allocator, 0 before it exists (Linux:
/// `nr_free_pages`).
pub fn nr_free_pages() -> u64 {
    PAGES.lock().as_ref().map_or(0, |buddy| buddy.free_pages())
}

/// Starts the kernel heap, so `Vec`, `Box` and `Arc` work (Linux:
/// `kmem_cache_init`). Allocations before it fail.
///
/// # Panics
///
/// If no page allocator is installed, or on a second call.
pub fn init_heap(mmu: &MmuOn) {
    heap::init(mmu)
}
