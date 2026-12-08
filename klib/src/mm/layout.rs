// SPDX-License-Identifier: GPL-2.0-only
//! The memory layout. The boot layout ("layout B" of the M2 study note):
//! the kernel image identity-mapped in `TTBR0`, all RAM linear-mapped in
//! `TTBR1`. M4 adds user space below `TASK_SIZE`, the kernel slot that
//! every process table shares, kernel stacks and an `ioremap` area for
//! devices in the upper half of `TTBR1` (M4 plan, Decisions 1–2). Linux
//! counterpart: `map_mem` and `map_kernel` in `arch/arm64/mm/mmu.c`,
//! `__phys_to_virt`/`__virt_to_phys` and `THREAD_SHIFT` in
//! `arch/arm64/include/asm/memory.h`.

use crate::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange, VirtAddr};
use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// The start of the linear map, the bottom of the `TTBR1` half
/// (`_PAGE_OFFSET(48)`, `arch/arm64/include/asm/memory.h:45`).
pub const PAGE_OFFSET: u64 = 0xffff_0000_0000_0000;

/// The linear map is the lower half of the `TTBR1` range, up to `PAGE_END`
/// (`memory.h:39`, `:66`). The upper half holds the kernel stacks and the
/// `ioremap` area, so it is never linear.
const LINEAR_SIZE: u64 = 1 << 47;

/// User space is `[0, TASK_SIZE)`: `L1` slot 0 of a `TTBR0` table (Linux
/// `TASK_SIZE_64` is `1 << vabits_actual`, `processor.h:56`; ours is one
/// slot, so that the next slot can hold the kernel).
pub const TASK_SIZE: u64 = 0x4000_0000;

/// The kernel slot, `L1` slot 1 of `TTBR0`. The image and the DTB must lie
/// in it: every process table shares this slot with the kernel's own low
/// table, so the code under the CPU stays mapped when `TTBR0` changes
/// (study note, Q1 A).
pub const KERNEL_SLOT_START: u64 = TASK_SIZE;
pub const KERNEL_SLOT_END: u64 = 2 * TASK_SIZE;

/// The top of every user stack, and the fixed size of its VMA.
pub const STACK_TOP: u64 = TASK_SIZE;
pub const STACK_SIZE: u64 = 0x1_0000;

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

/// The kernel-stack area, at the bottom of the upper half of `TTBR1`: slot
/// `i`'s stack is `[KSTACK_START + i * THREAD_ALIGN, + THREAD_SIZE)`.
pub const KSTACK_START: u64 = 0xffff_8000_0000_0000;
pub const KSTACK_SLOTS: usize = 1024;

/// The `ioremap` area: a device at physical `pa` is mapped at
/// `IOREMAP_START + pa`, for `pa < IOREMAP_PA_LIMIT` (M4 plan, Decision 1).
/// Linux allocates `ioremap` space in the vmalloc area instead.
pub const IOREMAP_START: u64 = 0xffff_c000_0000_0000;
pub const IOREMAP_PA_LIMIT: u64 = 1 << 40;

/// Where the device at `pa` is mapped, or `None` past the `ioremap` area.
pub fn ioremap_va(pa: PhysAddr) -> Option<VirtAddr> {
    if pa.as_u64() >= IOREMAP_PA_LIMIT {
        return None;
    }
    VirtAddr::new(IOREMAP_START + pa.as_u64())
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

/// The linear map: `va = PAGE_OFFSET + (pa - PHYS_OFFSET)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinearMap {
    phys_offset: PhysAddr,
}

impl LinearMap {
    pub fn new(lowest_ram: PhysAddr) -> Self {
        LinearMap { phys_offset: lowest_ram.align_down(PHYS_OFFSET_ALIGN) }
    }

    /// Linux: `PHYS_OFFSET` (`memstart_addr`).
    pub fn phys_offset(&self) -> PhysAddr {
        self.phys_offset
    }

    /// `pa - PHYS_OFFSET`, if `pa` is inside the linear map.
    fn offset(&self, pa: PhysAddr) -> Option<u64> {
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
        match self.offset(pa).and_then(|off| VirtAddr::new(PAGE_OFFSET + off)) {
            Some(va) => va,
            None => panic!("phys_to_virt: {:#x} is outside the linear map", pa.as_u64()),
        }
    }

    /// Linux: `__virt_to_phys` for a linear address. `None` for any address
    /// outside the linear map.
    pub fn virt_to_phys(&self, va: VirtAddr) -> Option<PhysAddr> {
        let off = va.as_u64().checked_sub(PAGE_OFFSET)?;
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

/// The user window (M3 plan, Decision 2): one fixed place in the low half
/// where every user program runs, one after the other, until M4 gives each
/// process its own address space. 64 KiB of code at `USER_TEXT_BASE`
/// (user read-execute) and 16 KiB of stack ending at `USER_STACK_TOP`
/// (user read-write).
pub const USER_TEXT_BASE: u64 = 0x40_0000;
pub const USER_TEXT_SIZE: u64 = 0x1_0000;
pub const USER_STACK_TOP: u64 = 0x80_0000;
pub const USER_STACK_SIZE: u64 = 0x4000;
const USER_STACK_BASE: u64 = USER_STACK_TOP - USER_STACK_SIZE;

// The window lies in user space, so it never meets the kernel slot.
const _: () = assert!(USER_TEXT_BASE + USER_TEXT_SIZE <= USER_STACK_BASE && USER_STACK_TOP <= TASK_SIZE);

/// The physical pages behind the user window: `USER_TEXT_SIZE` bytes at
/// `text` and `USER_STACK_SIZE` bytes at `stack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserWindow {
    pub text: PhysAddr,
    pub stack: PhysAddr,
}

impl UserWindow {
    /// The physical address behind user address `addr`, if `[addr, addr +
    /// len)` is not empty and lies wholly inside one part of the window
    /// (the rule of [`user_range_ok`]). The kernel reads user memory
    /// through this page's linear alias (M3's `copy_from_user`).
    pub fn phys_addr(&self, addr: u64, len: u64) -> Option<PhysAddr> {
        let (part, offset) = window_part(addr, len)?;
        let base = match part {
            WindowPart::Text => self.text,
            WindowPart::Stack => self.stack,
        };
        base.checked_add(offset)
    }
}

/// The two parts of the user window.
enum WindowPart {
    Text,
    Stack,
}

/// The part of the window that holds all of `[addr, addr + len)`, and
/// `addr`'s offset into it; `None` for an empty range, one that wraps past
/// `u64::MAX`, or one not wholly inside one part.
fn window_part(addr: u64, len: u64) -> Option<(WindowPart, u64)> {
    let end = addr.checked_add(len).filter(|_| len != 0)?;
    let inside = |base: u64, size: u64| addr >= base && end <= base + size;
    if inside(USER_TEXT_BASE, USER_TEXT_SIZE) {
        Some((WindowPart::Text, addr - USER_TEXT_BASE))
    } else if inside(USER_STACK_BASE, USER_STACK_SIZE) {
        Some((WindowPart::Stack, addr - USER_STACK_BASE))
    } else {
        None
    }
}

/// Whether user code may hand the kernel `[addr, addr + len)`: an empty
/// range always, otherwise a range wholly inside the text window or wholly
/// inside the stack window, with no wrap past `u64::MAX`. Linux's
/// `access_ok` (`arch/arm64/include/asm/uaccess.h:29-50`) only checks
/// "below `TASK_SIZE`"; our kernel image is in the low half too, so we
/// check against the window (M3 study note, design table).
pub fn user_range_ok(addr: u64, len: u64) -> bool {
    len == 0 || window_part(addr, len).is_some()
}

/// Which translation table a mapping goes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// `TTBR0`: the low half, identity-mapped.
    Low,
    /// `TTBR1`: the high half, the linear map.
    High,
}

/// Every mapping the kernel needs to run with the MMU on, in order, passed
/// to `emit` (layout B, with M4's `ioremap` area):
/// - `Low`, identity: `text` read-execute, `rodata` read-only, `data` and
///   `stack` read-write, and the DTB read-only, rounded out to whole
///   pages. The gap between `data` and `stack` stays unmapped: it is the
///   stack's guard page. Then the user window's text (user read-execute)
///   and stack (user read-write), at their fixed addresses, backed by
///   `user`'s pages;
/// - `High`, linear: every RAM range read-write, rounded in to whole pages,
///   except the alias of `text` + `rodata`, which is read-only;
/// - `High`, `ioremap`: each device (the console UART, the GIC) read-write
///   Device at [`ioremap_va`], in the order given, rounded out to whole
///   pages.
///
/// Empty pieces are left out. Nothing is emitted unless the layout passes
/// every check first:
/// - each image part lies inside one RAM range (`ImageOutsideRam`);
/// - each image part and the DTB lie inside the kernel slot
///   (`KernelOutsideSlot`);
/// - the DTB and every device share no page with the image, no device
///   shares one with the DTB or with another device, and no device is in
///   RAM, which Linux's `ioremap` also refuses (`Overlap`);
/// - every device ends at or below `IOREMAP_PA_LIMIT`, and all RAM fits in
///   the linear map (`OutOfRange`);
/// - the user window's pages are page-aligned (`Misaligned`), and each
///   part lies inside one RAM range (`UserOutsideRam`). The window itself
///   lies below `TASK_SIZE`, so it never meets the kernel slot.
pub fn boot_mappings(
    image: &ImageLayout,
    dtb: PhysRange,
    devices: &[PhysRange],
    ram: &[PhysRange],
    user: &UserWindow,
    lm: &LinearMap,
    mut emit: impl FnMut(Root, Mapping) -> Result<(), MapError>,
) -> Result<(), MapError> {
    let parts = [image.text, image.rodata, image.data, image.stack];
    if !parts.iter().all(|p| ram.iter().any(|r| r.contains(p))) {
        return Err(MapError::ImageOutsideRam);
    }
    let dtb = round_out(dtb)?;
    let slot = PhysRange::from_bounds(PhysAddr::new(KERNEL_SLOT_START), PhysAddr::new(KERNEL_SLOT_END))
        .ok_or(MapError::OutOfRange)?;
    if !parts.iter().chain([&dtb]).all(|p| slot.contains(p)) {
        return Err(MapError::KernelOutsideSlot);
    }
    for p in &parts {
        check_apart(&dtb, p)?;
    }
    // No heap here (this runs with the MMU off), so each device is rounded
    // again wherever it is compared.
    for (i, dev) in devices.iter().enumerate() {
        let dev = round_out(*dev)?;
        for other in parts.iter().chain([&dtb]).chain(ram) {
            check_apart(&dev, other)?;
        }
        for other in devices.iter().skip(i + 1) {
            check_apart(&dev, &round_out(*other)?)?;
        }
        if dev.end().as_u64() > IOREMAP_PA_LIMIT {
            return Err(MapError::OutOfRange);
        }
    }
    for r in ram.iter().filter_map(round_in) {
        if lm.offset(r.start()).is_none() || lm.offset(PhysAddr::new(r.end().as_u64() - 1)).is_none() {
            return Err(MapError::OutOfRange);
        }
    }

    let user_parts = [
        (USER_TEXT_BASE, user.text, USER_TEXT_SIZE, Access::UserReadExecute),
        (USER_STACK_BASE, user.stack, USER_STACK_SIZE, Access::UserReadWrite),
    ];
    for (_, pa, size, _) in user_parts {
        if !pa.is_aligned(PAGE_SIZE) {
            return Err(MapError::Misaligned);
        }
        let pages = PhysRange::new(pa, size).ok_or(MapError::UserOutsideRam)?;
        if !ram.iter().any(|r| r.contains(&pages)) {
            return Err(MapError::UserOutsideRam);
        }
    }

    let normal = |access| Attrs { access, mem: MemType::Normal };
    let low = [
        (image.text, normal(Access::ReadExecute)),
        (image.rodata, normal(Access::ReadOnly)),
        (image.data, normal(Access::ReadWrite)),
        (image.stack, normal(Access::ReadWrite)),
        (dtb, normal(Access::ReadOnly)),
    ];
    for (range, attrs) in low {
        if range.is_empty() {
            continue;
        }
        let va = VirtAddr::new(range.start().as_u64()).ok_or(MapError::OutOfRange)?;
        emit(Root::Low, Mapping { va, pa: range.start(), size: range.size(), attrs })?;
    }
    for (va, pa, size, access) in user_parts {
        let va = VirtAddr::new(va).ok_or(MapError::OutOfRange)?;
        emit(Root::Low, Mapping { va, pa, size, attrs: normal(access) })?;
    }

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
            emit(Root::High, Mapping { va: lm.phys_to_virt(start), pa: start, size, attrs: normal(access) })?;
        }
    }

    let device = Attrs { access: Access::ReadWrite, mem: MemType::Device };
    for dev in devices {
        let dev = round_out(*dev)?;
        if dev.is_empty() {
            continue;
        }
        let va = ioremap_va(dev.start()).ok_or(MapError::OutOfRange)?;
        emit(Root::High, Mapping { va, pa: dev.start(), size: dev.size(), attrs: device })?;
    }
    Ok(())
}

/// `r` widened to whole pages.
fn round_out(r: PhysRange) -> Result<PhysRange, MapError> {
    let end = r.end().align_up(PAGE_SIZE).ok_or(MapError::OutOfRange)?;
    PhysRange::from_bounds(r.start().align_down(PAGE_SIZE), end).ok_or(MapError::OutOfRange)
}

/// The whole pages inside `r`, or `None` if there are none.
fn round_in(r: &PhysRange) -> Option<PhysRange> {
    let start = r.start().align_up(PAGE_SIZE)?;
    let end = r.end().align_down(PAGE_SIZE);
    PhysRange::from_bounds(start, end).filter(|r| !r.is_empty())
}

/// `Overlap` at the first shared byte if `a` and `b` overlap.
fn check_apart(a: &PhysRange, b: &PhysRange) -> Result<(), MapError> {
    if a.overlaps(b) {
        return Err(MapError::Overlap { pa: a.start().max(b.start()).as_u64() });
    }
    Ok(())
}

/// The smallest range holding both, ignoring an empty one.
fn hull(a: PhysRange, b: PhysRange) -> PhysRange {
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
    use super::*;
    use crate::arch::aarch64::pgtable::testing::VecTables;
    use crate::arch::aarch64::pgtable::{TableMemory, map, translate};
    use crate::mm::addr::{PhysAddr, PhysRange, VirtAddr};
    use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

    fn r(start: u64, end: u64) -> PhysRange {
        PhysRange::from_bounds(PhysAddr::new(start), PhysAddr::new(end)).unwrap()
    }

    fn qemu_image() -> ImageLayout {
        ImageLayout {
            text: r(0x4008_0000, 0x4009_0000),
            rodata: r(0x4009_0000, 0x4009_4000),
            data: r(0x4009_4000, 0x400a_8000),
            stack: r(0x400c_0000, 0x400d_0000),
        }
    }

    const DTB: (u64, u64) = (0x4800_0000, 0x4810_0000);
    const UART: (u64, u64) = (0x0900_0000, 0x0900_1000);
    const GICD: (u64, u64) = (0x0800_0000, 0x0801_0000);
    const GICC: (u64, u64) = (0x0801_0000, 0x0802_0000);
    const RAM: (u64, u64) = (0x4000_0000, 0x6000_0000);

    /// The user window's pages, inside `RAM`.
    const USER: UserWindow = UserWindow { text: PhysAddr::new(0x5000_0000), stack: PhysAddr::new(0x5001_0000) };

    fn collect(
        image: &ImageLayout,
        dtb: PhysRange,
        devices: &[PhysRange],
        ram: &[PhysRange],
    ) -> Result<Vec<(Root, Mapping)>, MapError> {
        collect_user(image, dtb, devices, ram, &USER)
    }

    fn collect_user(
        image: &ImageLayout,
        dtb: PhysRange,
        devices: &[PhysRange],
        ram: &[PhysRange],
        user: &UserWindow,
    ) -> Result<Vec<(Root, Mapping)>, MapError> {
        let lm = LinearMap::new(ram[0].start());
        let mut out = Vec::new();
        boot_mappings(image, dtb, devices, ram, user, &lm, |root, m| {
            out.push((root, m));
            Ok(())
        })?;
        Ok(out)
    }

    fn qemu() -> Result<Vec<(Root, Mapping)>, MapError> {
        collect(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)])
    }

    fn attrs(access: Access, mem: MemType) -> Attrs {
        Attrs { access, mem }
    }

    fn ident(start: u64, end: u64, a: Attrs) -> Mapping {
        Mapping { va: VirtAddr::new(start).unwrap(), pa: PhysAddr::new(start), size: end - start, attrs: a }
    }

    fn user_map(va: u64, pa: u64, size: u64, access: Access) -> Mapping {
        Mapping { va: VirtAddr::new(va).unwrap(), pa: PhysAddr::new(pa), size, attrs: attrs(access, MemType::Normal) }
    }

    #[test]
    fn phys_to_virt_of_ram_base_is_page_offset() {
        let lm = LinearMap::new(PhysAddr::new(0x4000_0000));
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
        let lm = LinearMap::new(PhysAddr::new(0x4012_3000));
        assert_eq!(lm.phys_offset(), PhysAddr::new(0x4000_0000));
    }

    #[test]
    fn linear_map_is_the_lower_half_of_ttbr1() {
        let lm = LinearMap::new(PhysAddr::new(0x4000_0000));
        let top = PhysAddr::new(0x4000_0000 + (1 << 47) - 1);
        assert_eq!(lm.phys_to_virt(top), VirtAddr::new(0xffff_7fff_ffff_ffff).unwrap());
        assert_eq!(lm.virt_to_phys(VirtAddr::new(0xffff_8000_0000_0000).unwrap()), None);
        assert_eq!(lm.virt_to_phys(VirtAddr::new(0xffff_ff00_0000_0000).unwrap()), None);
    }

    #[test]
    #[should_panic(expected = "outside the linear map")]
    fn phys_to_virt_below_phys_offset_panics() {
        LinearMap::new(PhysAddr::new(0x4000_0000)).phys_to_virt(PhysAddr::new(0x3fff_f000));
    }

    #[test]
    #[should_panic(expected = "outside the linear map")]
    fn phys_to_virt_past_the_linear_map_panics() {
        LinearMap::new(PhysAddr::new(0x4000_0000)).phys_to_virt(PhysAddr::new(0x4000_0000 + (1 << 47)));
    }

    #[test]
    fn boot_mappings_follow_layout_b() {
        let all = qemu().unwrap();
        let low: Vec<Mapping> = all.iter().filter(|(root, _)| *root == Root::Low).map(|x| x.1).collect();
        let normal = |a| attrs(a, MemType::Normal);
        assert_eq!(
            low,
            vec![
                ident(0x4008_0000, 0x4009_0000, normal(Access::ReadExecute)),
                ident(0x4009_0000, 0x4009_4000, normal(Access::ReadOnly)),
                ident(0x4009_4000, 0x400a_8000, normal(Access::ReadWrite)),
                ident(0x400c_0000, 0x400d_0000, normal(Access::ReadWrite)),
                ident(DTB.0, DTB.1, normal(Access::ReadOnly)),
                user_map(USER_TEXT_BASE, 0x5000_0000, 0x1_0000, Access::UserReadExecute),
                user_map(0x7f_c000, 0x5001_0000, 0x4000, Access::UserReadWrite),
            ]
        );

        let lm = LinearMap::new(PhysAddr::new(RAM.0));
        let high: Vec<Mapping> = all
            .iter()
            .filter(|(root, m)| *root == Root::High && m.attrs.mem == MemType::Normal)
            .map(|x| x.1)
            .collect();
        // High covers all of RAM, in order, at the linear address.
        let mut next = RAM.0;
        for m in &high {
            assert_eq!(m.pa, PhysAddr::new(next));
            assert_eq!(m.va, lm.phys_to_virt(m.pa));
            assert_eq!(m.attrs.mem, MemType::Normal);
            next += m.size;
        }
        assert_eq!(next, RAM.1);
        // The alias of text + rodata is read-only, the rest is read-write.
        for m in &high {
            let range = PhysRange::new(m.pa, m.size).unwrap();
            let image_ro = r(0x4008_0000, 0x4009_4000);
            if range.overlaps(&image_ro) {
                assert_eq!(range, image_ro);
                assert_eq!(m.attrs.access, Access::ReadOnly);
            } else {
                assert_eq!(m.attrs.access, Access::ReadWrite);
            }
        }
        for (root, m) in &all {
            assert!(!(m.attrs.access == Access::ReadWrite && m.attrs.access == Access::ReadExecute));
            if *root == Root::High {
                assert_ne!(m.attrs.access, Access::ReadExecute, "{m:?} is executable");
            }
        }
    }

    #[test]
    fn boot_mappings_map_cleanly_into_two_roots() {
        let mut t = VecTables::new(None);
        let (low, high) = (t.alloc_table().unwrap(), t.alloc_table().unwrap());
        let lm = LinearMap::new(PhysAddr::new(RAM.0));
        let ram = [r(RAM.0, RAM.1)];
        boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &ram, &USER, &lm, |root, m| {
            map(&mut t, if root == Root::Low { low } else { high }, &m)
        })
        .unwrap();
        let at = |root, a: u64| translate(&t, root, VirtAddr::new(a).unwrap()).map(|x| x.0.as_u64());
        assert_eq!(at(low, 0x4008_0000), Some(0x4008_0000));
        assert_eq!(at(low, 0x400a_7ff8), Some(0x400a_7ff8));
        assert_eq!(at(low, 0x400a_8000), None, "the stack guard");
        assert_eq!(at(low, 0x400c_0000), Some(0x400c_0000));
        assert_eq!(at(low, 0x400c_fff8), Some(0x400c_fff8));
        assert_eq!(at(low, 0x400d_0000), None, "past the image");
        assert_eq!(at(low, 0x0900_0000), None, "devices are not identity-mapped");
        assert_eq!(at(high, 0xffff_c000_0900_0000), Some(0x0900_0000), "the UART, ioremapped");
        assert_eq!(at(high, 0xffff_0000_0008_0000), Some(0x4008_0000));
        assert_eq!(at(high, 0xffff_0000_1fff_fff8), Some(0x5fff_fff8));
        assert_eq!(at(low, 0x40_0000), Some(0x5000_0000), "user text");
        assert_eq!(at(low, 0x40_fff8), Some(0x5000_fff8));
        assert_eq!(at(low, 0x41_0000), None, "past the user text");
        assert_eq!(at(low, 0x7f_bff8), None, "below the user stack");
        assert_eq!(at(low, 0x7f_c000), Some(0x5001_0000), "user stack");
        assert_eq!(at(low, 0x7f_fff8), Some(0x5001_3ff8));
        assert_eq!(at(low, 0x80_0000), None, "past the user stack");
    }

    #[test]
    fn boot_mappings_leave_the_stack_guard_unmapped() {
        let all = qemu().unwrap();
        let guard = r(0x400a_8000, 0x400c_0000);
        let normal = attrs(Access::ReadWrite, MemType::Normal);
        assert!(all.contains(&(Root::Low, ident(0x400c_0000, 0x400d_0000, normal))));
        for (root, m) in &all {
            let range = PhysRange::new(m.pa, m.size).unwrap();
            assert!(!(*root == Root::Low && range.overlaps(&guard)), "{m:?} maps the guard");
        }
    }

    #[test]
    fn image_outside_ram_is_an_error() {
        let image = ImageLayout { data: r(0x6000_0000, 0x6001_0000), ..qemu_image() };
        assert_eq!(
            collect(&image, r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]),
            Err(MapError::ImageOutsideRam)
        );
        let image = ImageLayout { stack: r(0x6000_0000, 0x6001_0000), ..qemu_image() };
        assert_eq!(
            collect(&image, r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]),
            Err(MapError::ImageOutsideRam)
        );
        let image = ImageLayout { text: r(0x3ff0_0000, 0x3ff1_0000), ..qemu_image() };
        assert_eq!(
            collect(&image, r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]),
            Err(MapError::ImageOutsideRam)
        );
    }

    #[test]
    fn dtb_is_rounded_out_to_pages() {
        let all = collect(&qemu_image(), r(0x4800_0010, 0x4800_1010), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]).unwrap();
        assert_eq!(all[4].1, ident(0x4800_0000, 0x4800_2000, attrs(Access::ReadOnly, MemType::Normal)));
    }

    #[test]
    fn dtb_sharing_a_page_with_the_image_is_rejected() {
        // The last page of .data must not turn read-only.
        assert_eq!(
            collect(&qemu_image(), r(0x400a_7f00, 0x400a_9000), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]),
            Err(MapError::Overlap { pa: 0x400a_7000 })
        );
        assert!(collect(&qemu_image(), r(0x400a_8000, 0x400a_9000), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)]).is_ok());
    }

    #[test]
    fn device_inside_ram_or_image_is_rejected() {
        // Linux's ioremap refuses RAM; a Device alias of RAM mismatches attributes.
        let uart = r(UART.0, UART.1);
        assert_eq!(
            collect(&qemu_image(), r(DTB.0, DTB.1), &[uart, r(0x5000_0000, 0x5000_1000)], &[r(RAM.0, RAM.1)]),
            Err(MapError::Overlap { pa: 0x5000_0000 })
        );
        assert_eq!(
            collect(&qemu_image(), r(DTB.0, DTB.1), &[uart, r(0x4009_0000, 0x4009_1000)], &[r(RAM.0, RAM.1)]),
            Err(MapError::Overlap { pa: 0x4009_0000 })
        );
    }

    #[test]
    fn two_devices_sharing_a_page_are_rejected() {
        let devices = [r(UART.0, UART.1), r(GICD.0, GICD.1), r(0x0900_0800, 0x0900_0900)];
        assert_eq!(
            collect(&qemu_image(), r(DTB.0, DTB.1), &devices, &[r(RAM.0, RAM.1)]),
            Err(MapError::Overlap { pa: 0x0900_0000 })
        );
    }

    #[test]
    fn boot_mappings_map_every_device() {
        let devices = [r(UART.0, UART.1), r(GICD.0, GICD.1), r(GICC.0, GICC.1)];
        let all = collect(&qemu_image(), r(DTB.0, DTB.1), &devices, &[r(RAM.0, RAM.1)]).unwrap();
        let device = attrs(Access::ReadWrite, MemType::Device);
        let mapped: Vec<(Root, Mapping)> = all.into_iter().filter(|(_, m)| m.attrs.mem == MemType::Device).collect();
        let io = |(s, e): (u64, u64)| Mapping {
            va: VirtAddr::new(IOREMAP_START + s).unwrap(),
            pa: PhysAddr::new(s),
            size: e - s,
            attrs: device,
        };
        assert_eq!(mapped, vec![(Root::High, io(UART)), (Root::High, io(GICD)), (Root::High, io(GICC))]);
    }

    #[test]
    fn dtb_and_device_sharing_a_page_is_rejected() {
        // A DTB outside RAM (in flash, say), but inside the kernel slot,
        // next to a device.
        let devices = [r(UART.0, UART.1), r(0x7000_0000, 0x7000_1000)];
        assert_eq!(
            collect(&qemu_image(), r(0x7000_0800, 0x7000_2000), &devices, &[r(RAM.0, RAM.1)]),
            Err(MapError::Overlap { pa: 0x7000_0000 })
        );
    }

    #[test]
    fn ram_outside_the_linear_map_is_rejected() {
        let far = 0x4000_0000 + (1 << 47);
        assert_eq!(
            collect(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1), r(far - 0x1000, far + 0x1000)]),
            Err(MapError::OutOfRange)
        );
        let lm = LinearMap::new(PhysAddr::new(RAM.0));
        let below = [r(0x3000_0000, 0x3000_1000), r(RAM.0, RAM.1)];
        let res = boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &below, &USER, &lm, |_, _| Ok(()));
        assert_eq!(res, Err(MapError::OutOfRange));
    }

    #[test]
    fn ram_ranges_are_rounded_inward_to_pages() {
        let all = collect(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(0x4000_0800, 0x5fff_ff00)]).unwrap();
        let high: Vec<Mapping> = all
            .iter()
            .filter(|(root, m)| *root == Root::High && m.attrs.mem == MemType::Normal)
            .map(|x| x.1)
            .collect();
        assert_eq!(high.first().unwrap().pa, PhysAddr::new(0x4000_1000));
        let last = high.last().unwrap();
        assert_eq!(last.pa.as_u64() + last.size, 0x5fff_f000);
    }

    #[test]
    fn emit_errors_are_passed_back() {
        let lm = LinearMap::new(PhysAddr::new(RAM.0));
        let res = boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)], &USER, &lm, |_, _| {
            Err(MapError::OutOfTables)
        });
        assert_eq!(res, Err(MapError::OutOfTables));
    }

    #[test]
    fn user_range_ok_cases() {
        assert!(user_range_ok(0x40_0000, 0x10));
        assert!(user_range_ok(0x40_0000, 0x1_0000));
        assert!(!user_range_ok(0x40_ffff, 2)); // runs off the text window
        assert!(!user_range_ok(0x4008_0000, 16)); // the kernel image
        assert!(!user_range_ok(u64::MAX - 1, 4)); // wraps
        assert!(!user_range_ok(0x40_0000, u64::MAX));
        assert!(user_range_ok(0x7f_fff0, 16));
        assert!(!user_range_ok(0x7f_fff0, 17));
        assert!(user_range_ok(0, 0));
    }

    #[test]
    fn user_window_finds_the_page_behind_a_user_range() {
        assert_eq!(USER.phys_addr(0x40_0000, 1), Some(PhysAddr::new(0x5000_0000)));
        assert_eq!(USER.phys_addr(0x40_fff0, 16), Some(PhysAddr::new(0x5000_fff0)));
        assert_eq!(USER.phys_addr(0x7f_c000, 0x4000), Some(PhysAddr::new(0x5001_0000)));
        assert_eq!(USER.phys_addr(0x7f_fff8, 8), Some(PhysAddr::new(0x5001_3ff8)));
        assert_eq!(USER.phys_addr(0x40_fff0, 17), None, "runs off the text window");
        assert_eq!(USER.phys_addr(0x4008_0000, 16), None, "the kernel image");
        assert_eq!(USER.phys_addr(u64::MAX - 1, 4), None, "wraps");
        assert_eq!(USER.phys_addr(0x40_0000, 0), None, "an empty range has no page");
    }

    #[test]
    fn user_range_ok_needs_one_window() {
        // Between the windows, and a range that spans both, are both refused.
        assert!(!user_range_ok(0x41_0000, 1));
        assert!(!user_range_ok(0x7f_bfff, 2)); // starts just below the stack
        assert!(!user_range_ok(0x40_0000, 0x40_0000));
    }

    #[test]
    fn boot_mappings_map_the_user_window() {
        let all = qemu().unwrap();
        let low: Vec<Mapping> = all.iter().filter(|(root, _)| *root == Root::Low).map(|x| x.1).collect();
        assert_eq!(
            low[low.len() - 2..],
            [
                user_map(0x40_0000, 0x5000_0000, USER_TEXT_SIZE, Access::UserReadExecute),
                user_map(USER_STACK_TOP - USER_STACK_SIZE, 0x5001_0000, USER_STACK_SIZE, Access::UserReadWrite),
            ]
        );
        assert!(all.iter().all(|(root, m)| *root == Root::Low
            || !matches!(m.attrs.access, Access::UserReadExecute | Access::UserReadWrite)));
    }

    #[test]
    fn user_window_and_devices_no_longer_clash() {
        // Devices are ioremapped in `TTBR1`, so a device whose physical
        // address equals the window's virtual one shares nothing with it.
        let ram = [r(RAM.0, RAM.1)];
        let devices = [r(UART.0, UART.1), r(0x40_0000, 0x40_1000)];
        assert!(collect(&qemu_image(), r(DTB.0, DTB.1), &devices, &ram).is_ok());
        // A DTB outside RAM, over the user stack, is outside the kernel slot.
        assert_eq!(
            collect(&qemu_image(), r(0x7f_0000, 0x80_0000), &[r(UART.0, UART.1)], &ram),
            Err(MapError::KernelOutsideSlot)
        );
    }

    #[test]
    fn user_pages_outside_ram_are_rejected() {
        let (dtb, uart, ram) = (r(DTB.0, DTB.1), [r(UART.0, UART.1)], [r(RAM.0, RAM.1)]);
        let text_out = UserWindow { text: PhysAddr::new(0x6000_0000), ..USER };
        assert_eq!(collect_user(&qemu_image(), dtb, &uart, &ram, &text_out), Err(MapError::UserOutsideRam));
        // The stack's last page passes the end of RAM.
        let stack_across = UserWindow { stack: PhysAddr::new(0x5fff_e000), ..USER };
        assert_eq!(collect_user(&qemu_image(), dtb, &uart, &ram, &stack_across), Err(MapError::UserOutsideRam));
    }

    #[test]
    fn misaligned_user_pages_are_rejected() {
        let (dtb, uart, ram) = (r(DTB.0, DTB.1), [r(UART.0, UART.1)], [r(RAM.0, RAM.1)]);
        let text = UserWindow { text: PhysAddr::new(0x5000_0800), ..USER };
        assert_eq!(collect_user(&qemu_image(), dtb, &uart, &ram, &text), Err(MapError::Misaligned));
        let stack = UserWindow { stack: PhysAddr::new(0x5001_0010), ..USER };
        assert_eq!(collect_user(&qemu_image(), dtb, &uart, &ram, &stack), Err(MapError::Misaligned));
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
        assert_eq!((KERNEL_SLOT_START, KERNEL_SLOT_END), (0x4000_0000, 0x8000_0000));
        assert_eq!((STACK_TOP, STACK_SIZE), (TASK_SIZE, 0x1_0000));
        assert_eq!((THREAD_SIZE, THREAD_ALIGN), (1 << THREAD_SHIFT, 2 << THREAD_SHIFT));
        // The last stack slot and the ioremap area stay apart.
        let last = kstack_base(KSTACK_SLOTS - 1).unwrap().as_u64();
        assert!(last + THREAD_ALIGN <= IOREMAP_START);
    }

    #[test]
    fn devices_go_to_the_ioremap_area() {
        let all = qemu().unwrap();
        let uart: Vec<&(Root, Mapping)> = all.iter().filter(|(_, m)| m.pa == PhysAddr::new(UART.0)).collect();
        let device = attrs(Access::ReadWrite, MemType::Device);
        let at = VirtAddr::new(0xffff_c000_0900_0000).unwrap();
        assert_eq!(uart, vec![&(Root::High, Mapping { va: at, pa: PhysAddr::new(UART.0), size: 0x1000, attrs: device })]);
        // Rounded out to whole pages.
        let all = collect(&qemu_image(), r(DTB.0, DTB.1), &[r(0x0900_0010, 0x0900_1010)], &[r(RAM.0, RAM.1)]).unwrap();
        let m = all.iter().find(|(_, m)| m.attrs.mem == MemType::Device).unwrap().1;
        assert_eq!((m.va.as_u64(), m.pa.as_u64(), m.size), (0xffff_c000_0900_0000, 0x0900_0000, 0x2000));
    }

    #[test]
    fn image_outside_the_kernel_slot_is_rejected() {
        let image = ImageLayout {
            text: r(0x8008_0000, 0x8009_0000),
            rodata: r(0x8009_0000, 0x8009_4000),
            data: r(0x8009_4000, 0x800a_8000),
            stack: r(0x800c_0000, 0x800d_0000),
        };
        let ram = [r(RAM.0, 0x9000_0000)];
        assert_eq!(collect(&image, r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &ram), Err(MapError::KernelOutsideSlot));
        // Only one part outside is enough.
        let image = ImageLayout { stack: r(0x8000_0000, 0x8001_0000), ..qemu_image() };
        assert_eq!(collect(&image, r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &ram), Err(MapError::KernelOutsideSlot));
    }

    #[test]
    fn dtb_outside_the_kernel_slot_is_rejected() {
        let ram = [r(RAM.0, 0x9000_0000)];
        assert_eq!(
            collect(&qemu_image(), r(0x8000_0000, 0x8001_0000), &[r(UART.0, UART.1)], &ram),
            Err(MapError::KernelOutsideSlot)
        );
        // Ending exactly at the slot's end is inside.
        assert!(collect(&qemu_image(), r(0x7fff_0000, 0x8000_0000), &[r(UART.0, UART.1)], &ram).is_ok());
    }

    #[test]
    fn device_past_the_ioremap_limit_is_rejected() {
        let ram = [r(RAM.0, RAM.1)];
        let limit = IOREMAP_PA_LIMIT;
        let ok = [r(UART.0, UART.1), r(limit - 0x1000, limit)];
        assert!(collect(&qemu_image(), r(DTB.0, DTB.1), &ok, &ram).is_ok());
        let across = [r(UART.0, UART.1), r(limit - 0x1000, limit + 0x1000)];
        assert_eq!(collect(&qemu_image(), r(DTB.0, DTB.1), &across, &ram), Err(MapError::OutOfRange));
        let past = [r(UART.0, UART.1), r(limit, limit + 0x1000)];
        assert_eq!(collect(&qemu_image(), r(DTB.0, DTB.1), &past, &ram), Err(MapError::OutOfRange));
    }
}
