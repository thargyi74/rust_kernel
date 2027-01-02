// SPDX-License-Identifier: GPL-2.0-only
//! The memory layout that every architecture shares: user space below
//! `TASK_SIZE`, the sizes of kernel stacks, and how the linear map, the
//! stack area and the `ioremap` area are used. Where those three areas lie is
//! each architecture's own (`klib::arch::native::layout`). Linux counterpart:
//! `__phys_to_virt`/`__virt_to_phys` and `THREAD_SHIFT` in
//! `arch/arm64/include/asm/memory.h`, and `arch/x86/include/asm/page_64.h`.

use crate::arch::native::layout::LINEAR_SIZE;
pub use crate::arch::native::layout::{IOREMAP_START, KSTACK_START, PAGE_OFFSET};
use crate::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange, VirtAddr};
use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// User space is `[0, TASK_SIZE)`: the first 1 GiB, which is one entry of a
/// level-1 table (Linux `TASK_SIZE_64` is `1 << vabits_actual`,
/// `arch/arm64/include/asm/processor.h:56`; ours is one entry, because on
/// ARM64 the next one holds the kernel).
pub const TASK_SIZE: u64 = 0x4000_0000;

/// The top of every user stack, and the fixed size of its VMA: 8 MiB, the
/// size that programs expect (`_STK_LIM`, `uapi/linux/resource.h`). Its
/// pages are mapped only when they are touched.
pub const STACK_TOP: u64 = TASK_SIZE;
pub const STACK_SIZE: u64 = 0x80_0000;

/// Where a position-independent program is loaded (Linux
/// `ELF_ET_DYN_BASE`; there a program without an interpreter goes to the
/// `mmap` area). A multiple of 64 KiB, the largest segment alignment that
/// we accept. Always the same address for now: random ones come with their
/// own security milestone (M6 study note, question 5).
pub const ELF_ET_DYN_BASE: u64 = 0x1000_0000;

/// `mmap` fills the space below this, from the top down. Above it lie a gap
/// of 1 MiB (`stack_guard_gap`, `mm/mmap.c`) and room for a stack of 8 MiB.
pub const MMAP_TOP: u64 = 0x3f70_0000;

/// No program can map anything below this, so a null pointer in the kernel
/// never reaches user memory (`CONFIG_DEFAULT_MMAP_MIN_ADDR`). Linux lets
/// user 0 go below it; we do not.
pub const MMAP_MIN_ADDR: u64 = 0x1_0000;

/// The most areas one address space can have (Linux `max_map_count`, 65530).
pub const VMA_MAX: usize = 256;

/// Kernel stacks are `THREAD_SIZE` bytes, aligned to `THREAD_ALIGN`, so an
/// overflow into the unmapped `THREAD_SIZE` below shows in `sp` bit
/// `THREAD_SHIFT` (`memory.h:115-138`, with `VMAP_STACK`).
///
/// Linux uses 14 (16 KiB; 15 with KASAN). Ours is 16 (64 KiB), the user's
/// choice on 2026-12-08: our unoptimised debug build uses 46,720 bytes of
/// the boot stack, most of it in `memblock_init` before the MMU is on,
/// where no guard page catches an overflow. Every kernel stack has this
/// size, because one `tbnz` bit checks them all.
pub const THREAD_SHIFT: u32 = 16;
pub const THREAD_SIZE: u64 = 1 << THREAD_SHIFT;
pub const THREAD_ALIGN: u64 = 2 * THREAD_SIZE;

/// How many kernel stacks there can be: slot `i`'s stack is
/// `[KSTACK_START + i * THREAD_ALIGN, + THREAD_SIZE)`.
pub const KSTACK_SLOTS: usize = 1024;

/// The size of the `ioremap` area: a device at physical `pa` is mapped at
/// `IOREMAP_START + pa`, for `pa < IOREMAP_PA_LIMIT` (M4 plan, Decision 1).
/// Linux allocates `ioremap` space in the vmalloc area instead.
pub const IOREMAP_PA_LIMIT: u64 = 1 << 40;

/// Where the device at `pa` is mapped, or `None` past the `ioremap` area.
pub fn ioremap_va(pa: PhysAddr) -> Option<VirtAddr> {
    if pa.as_u64() >= IOREMAP_PA_LIMIT {
        return None;
    }
    VirtAddr::new(IOREMAP_START + pa.as_u64())
}

/// Whether user code may pass the kernel `[addr, addr + len)`: it must end
/// at or below `TASK_SIZE`, with no wrap past `u64::MAX`, and so must an
/// empty range (Linux `__access_ok`, `asm-generic/access_ok.h:31-41`). Whether
/// the pages are mapped is the copy's business: an unmapped page faults,
/// and the fault's fix-up turns it into `-EFAULT`.
pub fn access_ok(addr: u64, len: u64) -> bool {
    addr.checked_add(len).is_some_and(|end| end <= TASK_SIZE)
}

/// The bottom of stack slot `slot`, or `None` past the last slot.
pub fn kstack_base(slot: usize) -> Option<VirtAddr> {
    if slot >= KSTACK_SLOTS {
        return None;
    }
    VirtAddr::new(KSTACK_START + slot as u64 * THREAD_ALIGN)
}

/// `PHYS_OFFSET` is the lowest RAM address rounded down to this, so linear
/// addresses and physical addresses share 2 MiB alignment and blocks fit.
pub const PHYS_OFFSET_ALIGN: u64 = 2 << 20;

/// Whether the kernel's areas, each `(start, size)`, are good: an area has at
/// least one byte, its first and its last address are canonical, and no two
/// areas share a byte. A virtual address is canonical if its bits from
/// `sign_bits` up are all equal.
pub const fn regions_are_good(regions: &[(u64, u64)], sign_bits: u32) -> bool {
    let mut i = 0;
    while i < regions.len() {
        let (start, size) = regions[i];
        if size == 0 || start > u64::MAX - (size - 1) {
            return false;
        }
        let last = start + (size - 1);
        if !high_bits_are_equal(start, sign_bits) || !high_bits_are_equal(last, sign_bits) {
            return false;
        }
        // The areas before this one were checked, so their ends do not wrap.
        let mut j = 0;
        while j < i {
            let (other, other_size) = regions[j];
            if start <= other + (other_size - 1) && other <= last {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// Whether the bits of `addr` from bit `from` up are all 0 or all 1.
pub const fn high_bits_are_equal(addr: u64, from: u32) -> bool {
    let high = addr >> from;
    high == 0 || high == u64::MAX >> from
}

/// The linear map: `va = page_offset + (pa - PHYS_OFFSET)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinearMap {
    page_offset: u64,
    phys_offset: PhysAddr,
}

impl LinearMap {
    /// The map that starts at the virtual address `page_offset`
    /// (`PAGE_OFFSET`), for RAM from `lowest_ram` on.
    pub fn new(page_offset: u64, lowest_ram: PhysAddr) -> Self {
        LinearMap { page_offset, phys_offset: lowest_ram.align_down(PHYS_OFFSET_ALIGN) }
    }

    /// Linux: `PHYS_OFFSET` (`memstart_addr`).
    pub fn phys_offset(&self) -> PhysAddr {
        self.phys_offset
    }

    /// `pa - PHYS_OFFSET`, if `pa` is inside the linear map.
    pub(crate) fn offset(&self, pa: PhysAddr) -> Option<u64> {
        let off = pa.as_u64().checked_sub(self.phys_offset.as_u64())?;
        (off < LINEAR_SIZE).then_some(off)
    }

    /// Linux: `__phys_to_virt`.
    ///
    /// # Panics
    ///
    /// If `pa` is below `PHYS_OFFSET` or past the linear map. Linux gives a
    /// wrong address here (or a `VIRTUAL_BUG_ON` with `DEBUG_VIRTUAL`).
    pub fn phys_to_virt(&self, pa: PhysAddr) -> VirtAddr {
        match self.offset(pa).and_then(|off| VirtAddr::new(self.page_offset + off)) {
            Some(va) => va,
            None => panic!("phys_to_virt: {:#x} is outside the linear map", pa.as_u64()),
        }
    }

    /// Linux: `__virt_to_phys` for a linear address. `None` for any address
    /// outside the linear map.
    pub fn virt_to_phys(&self, va: VirtAddr) -> Option<PhysAddr> {
        let off = va.as_u64().checked_sub(self.page_offset)?;
        if off >= LINEAR_SIZE {
            return None;
        }
        self.phys_offset.checked_add(off)
    }
}

/// Where the kernel image lies. `data` is `.data` and `.bss`, up to a page
/// boundary. `stack` is the boot stack; the unmapped gap between the two is
/// its guard page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLayout {
    pub text: PhysRange,
    pub rodata: PhysRange,
    pub data: PhysRange,
    pub stack: PhysRange,
}

impl ImageLayout {
    /// The four parts, from the lowest address up.
    pub(crate) fn parts(&self) -> [PhysRange; 4] {
        [self.text, self.rodata, self.data, self.stack]
    }
}

// What the boot layouts of all architectures share. Each one's own part is in
// `klib::arch::<arch>::layout`. Nothing here uses the heap: it runs before
// there is one.

/// Checks that each part of the image lies inside one RAM range
/// (`ImageOutsideRam`), and that all RAM fits in the linear map
/// (`OutOfRange`).
pub(crate) fn check_image_and_ram(image: &ImageLayout, ram: &[PhysRange], lm: &LinearMap) -> Result<(), MapError> {
    if !image.parts().iter().all(|p| ram.iter().any(|r| r.contains(p))) {
        return Err(MapError::ImageOutsideRam);
    }
    for r in ram.iter().filter_map(round_in) {
        if lm.offset(r.start()).is_none() || lm.offset(PhysAddr::new(r.end().as_u64() - 1)).is_none() {
            return Err(MapError::OutOfRange);
        }
    }
    Ok(())
}

/// Checks that no device shares a page with another one or with one of
/// `others`, such as RAM, which Linux's `ioremap` also refuses (`Overlap`),
/// and that every device ends at or below `IOREMAP_PA_LIMIT` (`OutOfRange`).
pub(crate) fn check_devices<'a>(
    devices: &[PhysRange],
    others: impl Iterator<Item = &'a PhysRange> + Clone,
) -> Result<(), MapError> {
    // Each device is rounded again wherever it is compared.
    for (i, dev) in devices.iter().enumerate() {
        let dev = round_out(*dev)?;
        for other in others.clone() {
            check_apart(&dev, other)?;
        }
        for other in devices.iter().skip(i + 1) {
            check_apart(&dev, &round_out(*other)?)?;
        }
        if dev.end().as_u64() > IOREMAP_PA_LIMIT {
            return Err(MapError::OutOfRange);
        }
    }
    Ok(())
}

/// The linear map: every RAM range read-write, rounded in to whole pages,
/// except the alias of the image's `text` and `rodata`, which is read-only.
pub(crate) fn ram_mappings(
    image: &ImageLayout,
    ram: &[PhysRange],
    lm: &LinearMap,
    mut emit: impl FnMut(Mapping) -> Result<(), MapError>,
) -> Result<(), MapError> {
    let ro = hull(image.text, image.rodata);
    for r in ram.iter().filter_map(round_in) {
        let (s, e) = (r.start(), r.end());
        let pieces = [
            (s, e.min(ro.start()), Access::ReadWrite),
            (s.max(ro.start()), e.min(ro.end()), Access::ReadOnly),
            (s.max(ro.end()), e, Access::ReadWrite),
        ];
        for (start, end, access) in pieces.into_iter().filter(|(s, e, _)| s < e) {
            let size = end.as_u64() - start.as_u64();
            let attrs = Attrs { access, mem: MemType::Normal };
            emit(Mapping { va: lm.phys_to_virt(start), pa: start, size, attrs })?;
        }
    }
    Ok(())
}

/// Each device, read-write, at its [`ioremap_va`], in the order given, rounded
/// out to whole pages.
pub(crate) fn device_mappings(
    devices: &[PhysRange],
    mut emit: impl FnMut(Mapping) -> Result<(), MapError>,
) -> Result<(), MapError> {
    let attrs = Attrs { access: Access::ReadWrite, mem: MemType::Device };
    for dev in devices {
        let dev = round_out(*dev)?;
        if dev.is_empty() {
            continue;
        }
        let va = ioremap_va(dev.start()).ok_or(MapError::OutOfRange)?;
        emit(Mapping { va, pa: dev.start(), size: dev.size(), attrs })?;
    }
    Ok(())
}

/// `r` widened to whole pages.
pub(crate) fn round_out(r: PhysRange) -> Result<PhysRange, MapError> {
    let end = r.end().align_up(PAGE_SIZE).ok_or(MapError::OutOfRange)?;
    PhysRange::from_bounds(r.start().align_down(PAGE_SIZE), end).ok_or(MapError::OutOfRange)
}

/// The whole pages inside `r`, or `None` if there are none.
pub(crate) fn round_in(r: &PhysRange) -> Option<PhysRange> {
    let start = r.start().align_up(PAGE_SIZE)?;
    let end = r.end().align_down(PAGE_SIZE);
    PhysRange::from_bounds(start, end).filter(|r| !r.is_empty())
}

/// `Overlap` at the first shared byte if `a` and `b` overlap.
pub(crate) fn check_apart(a: &PhysRange, b: &PhysRange) -> Result<(), MapError> {
    if a.overlaps(b) {
        return Err(MapError::Overlap { pa: a.start().max(b.start()).as_u64() });
    }
    Ok(())
}

/// The smallest range holding both, ignoring an empty one.
pub(crate) fn hull(a: PhysRange, b: PhysRange) -> PhysRange {
    match (a.is_empty(), b.is_empty()) {
        (_, true) => a,
        (true, false) => b,
        (false, false) => {
            PhysRange::from_bounds(a.start().min(b.start()), a.end().max(b.end())).unwrap_or(a)
        }
    }
}

#[cfg(test)]
mod tests {
    // `native` is ARM64 in every host test, so its addresses are used here.
    use super::*;

    #[test]
    fn phys_to_virt_of_ram_base_is_page_offset() {
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(0x4000_0000));
        assert_eq!(lm.phys_offset(), PhysAddr::new(0x4000_0000));
        assert_eq!(lm.phys_to_virt(PhysAddr::new(0x4000_0000)), VirtAddr::new(0xffff_0000_0000_0000).unwrap());
        assert_eq!(lm.virt_to_phys(VirtAddr::new(0x4000_0000).unwrap()), None);
        assert_eq!(
            lm.virt_to_phys(VirtAddr::new(0xffff_0000_1234_5678).unwrap()),
            Some(PhysAddr::new(0x5234_5678))
        );
    }

    #[test]
    fn phys_offset_is_rounded_down_to_2_mib() {
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(0x4012_3000));
        assert_eq!(lm.phys_offset(), PhysAddr::new(0x4000_0000));
    }

    #[test]
    fn linear_map_ends_where_its_size_says() {
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(0x4000_0000));
        let top = PhysAddr::new(0x4000_0000 + (1 << 47) - 1);
        assert_eq!(lm.phys_to_virt(top), VirtAddr::new(0xffff_7fff_ffff_ffff).unwrap());
        assert_eq!(lm.virt_to_phys(VirtAddr::new(0xffff_8000_0000_0000).unwrap()), None);
        assert_eq!(lm.virt_to_phys(VirtAddr::new(0xffff_ff00_0000_0000).unwrap()), None);
    }

    #[test]
    #[should_panic(expected = "outside the linear map")]
    fn phys_to_virt_below_phys_offset_panics() {
        LinearMap::new(PAGE_OFFSET, PhysAddr::new(0x4000_0000)).phys_to_virt(PhysAddr::new(0x3fff_f000));
    }

    #[test]
    #[should_panic(expected = "outside the linear map")]
    fn phys_to_virt_past_the_linear_map_panics() {
        LinearMap::new(PAGE_OFFSET, PhysAddr::new(0x4000_0000)).phys_to_virt(PhysAddr::new(0x4000_0000 + (1 << 47)));
    }

    #[test]
    fn access_ok_cases() {
        assert!(access_ok(0, 0));
        assert!(access_ok(0x4000_0000, 0), "an empty range at TASK_SIZE");
        assert!(!access_ok(0x4008_0000, 0), "an empty range past TASK_SIZE");
        assert!(access_ok(0x3fff_fff0, 16));
        assert!(!access_ok(0x3fff_fff0, 17), "runs past TASK_SIZE");
        assert!(!access_ok(0x4008_0000, 16), "the kernel image");
        assert!(!access_ok(u64::MAX - 1, 4), "wraps");
        assert!(access_ok(0x50_0000, 16), "unmapped, but below TASK_SIZE: the copy faults instead");
    }

    #[test]
    fn ioremap_va_values() {
        assert_eq!(ioremap_va(PhysAddr::new(0x0900_0000)).map(|v| v.as_u64()), Some(0xffff_c000_0900_0000));
        assert_eq!(ioremap_va(PhysAddr::new(0)).map(|v| v.as_u64()), Some(IOREMAP_START));
        assert_eq!(ioremap_va(PhysAddr::new(1 << 40)), None);
    }

    #[test]
    fn kstack_base_values() {
        assert_eq!(kstack_base(0).map(|v| v.as_u64()), Some(0xffff_8000_0000_0000));
        assert_eq!(kstack_base(1).map(|v| v.as_u64()), Some(0xffff_8000_0000_0000 + THREAD_ALIGN));
        assert_eq!(kstack_base(KSTACK_SLOTS), None);
    }

    #[test]
    fn m4_layout_constants() {
        assert_eq!(TASK_SIZE, 0x4000_0000);
        assert_eq!((STACK_TOP, STACK_SIZE), (TASK_SIZE, 0x80_0000));
        assert_eq!(MMAP_TOP + 0x10_0000, STACK_TOP - STACK_SIZE, "a gap of 1 MiB below the stack");
        assert_eq!((THREAD_SIZE, THREAD_ALIGN), (1 << THREAD_SHIFT, 2 << THREAD_SHIFT));
    }

    #[test]
    fn regions_are_good_cases() {
        let good = |regions: &[(u64, u64)]| regions_are_good(regions, 48);
        assert!(good(&[]));
        assert!(good(&[(0x2000, 0x1000), (0x1000, 0x1000), (0x3000, 1)]), "side by side, in any order");
        assert!(good(&[(0xffff_ffff_ffff_f000, 0x1000)]), "up to the last byte");
        assert!(!good(&[(0xffff_ffff_ffff_f000, 0x1001)]), "wraps");
        assert!(!good(&[(0x1000, 0)]), "empty");
        assert!(!good(&[(0x1000, 0x1001), (0x2000, 0x1000)]), "one byte is shared");
        assert!(!good(&[(0x2000, 0x1000), (0x1000, 0x1001)]), "the same, the other way round");
        assert!(!good(&[(0x1000, 0x3000), (0x2000, 0x1000)]), "one inside the other");
        assert!(!good(&[(0x0001_0000_0000_0000, 0x1000)]), "the start is not canonical");
        assert!(!good(&[(0x0000_ffff_ffff_f000, 0x1001)]), "the end is not canonical");
    }
}
