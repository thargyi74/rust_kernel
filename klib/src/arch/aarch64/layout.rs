// SPDX-License-Identifier: GPL-2.0-only
//! Where the kernel lies in ARM64's address space, and the boot layout
//! ("layout B" of the M2 study note): the kernel image identity-mapped in
//! `TTBR0`, all RAM linear-mapped in `TTBR1`. User space is below
//! `TASK_SIZE`; the kernel slot after it is shared by every process table;
//! kernel stacks and devices are in the upper half of `TTBR1` (M4 plan,
//! Decisions 1 and 2). Linux counterpart: `map_mem` and `map_kernel` in
//! `arch/arm64/mm/mmu.c`, and `arch/arm64/include/asm/memory.h`.

use crate::mm::addr::{PAGE_SIZE, PhysAddr, PhysRange, VirtAddr};
use crate::mm::layout::{
    IOREMAP_PA_LIMIT, ImageLayout, KSTACK_SLOTS, LinearMap, TASK_SIZE, THREAD_ALIGN, high_bits_are_equal, ioremap_va,
    regions_are_good,
};
use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// The size of a virtual address: bits 63 to 48 must all be equal.
const VA_BITS: u32 = 48;

/// The start of the linear map, the bottom of the `TTBR1` half
/// (`_PAGE_OFFSET(48)`, `arch/arm64/include/asm/memory.h:45`).
pub const PAGE_OFFSET: u64 = 0xffff_0000_0000_0000;

/// The linear map is the lower half of the `TTBR1` range, up to `PAGE_END`
/// (`memory.h:39`, `:66`). The upper half holds the kernel stacks and the
/// `ioremap` area, so it is never linear.
pub const LINEAR_SIZE: u64 = 1 << 47;

/// The kernel-stack area, at the bottom of the upper half of `TTBR1`.
pub const KSTACK_START: u64 = 0xffff_8000_0000_0000;

/// The `ioremap` area, in the upper half of `TTBR1`.
pub const IOREMAP_START: u64 = 0xffff_c000_0000_0000;

/// The kernel slot, `L1` slot 1 of `TTBR0`. The image and the DTB must lie
/// in it: every process table shares this slot with the kernel's own low
/// table, so the code under the CPU stays mapped when `TTBR0` changes
/// (study note, Q1 A).
pub const KERNEL_SLOT_START: u64 = TASK_SIZE;
pub const KERNEL_SLOT_END: u64 = 2 * TASK_SIZE;

/// Where the image may lie: it runs at its physical address.
pub const IMAGE_START: u64 = KERNEL_SLOT_START;
pub const IMAGE_SIZE: u64 = KERNEL_SLOT_END - KERNEL_SLOT_START;

/// Whether the CPU can use `addr` as a virtual address.
pub const fn is_canonical(addr: u64) -> bool {
    high_bits_are_equal(addr, VA_BITS)
}

/// Every area of the kernel: the linear map, all kernel stacks, the devices
/// and the image.
const REGIONS: [(u64, u64); 4] = [
    (PAGE_OFFSET, LINEAR_SIZE),
    (KSTACK_START, KSTACK_SLOTS as u64 * THREAD_ALIGN),
    (IOREMAP_START, IOREMAP_PA_LIMIT),
    (IMAGE_START, IMAGE_SIZE),
];

const _: () = assert!(regions_are_good(&REGIONS, VA_BITS), "two areas of the kernel overlap");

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
///   stack's guard page;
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
///   the linear map (`OutOfRange`).
pub fn boot_mappings(
    image: &ImageLayout,
    dtb: PhysRange,
    devices: &[PhysRange],
    ram: &[PhysRange],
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
    use crate::arch::aarch64::Pte;
    use crate::mm::pgtable::testing::VecTables;
    use crate::mm::pgtable::{TableMemory, map, translate};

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

    fn collect(
        image: &ImageLayout,
        dtb: PhysRange,
        devices: &[PhysRange],
        ram: &[PhysRange],
    ) -> Result<Vec<(Root, Mapping)>, MapError> {
        let lm = LinearMap::new(PAGE_OFFSET, ram[0].start());
        let mut out = Vec::new();
        boot_mappings(image, dtb, devices, ram, &lm, |root, m| {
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
            ]
        );

        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(RAM.0));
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
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(RAM.0));
        let ram = [r(RAM.0, RAM.1)];
        boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &ram, &lm, |root, m| {
            map::<Pte>(&mut t, if root == Root::Low { low } else { high }, &m)
        })
        .unwrap();
        let at = |root, a: u64| translate::<Pte>(&t, root, VirtAddr::new(a).unwrap()).map(|x| x.0.as_u64());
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
        assert_eq!(at(low, 0x40_0000), None, "user space is the processes' own");
        assert_eq!(at(low, 0x3fff_fff8), None, "the top of user space");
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
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(RAM.0));
        let below = [r(0x3000_0000, 0x3000_1000), r(RAM.0, RAM.1)];
        let res = boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &below, &lm, |_, _| Ok(()));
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
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(RAM.0));
        let res = boot_mappings(&qemu_image(), r(DTB.0, DTB.1), &[r(UART.0, UART.1)], &[r(RAM.0, RAM.1)], &lm, |_, _| {
            Err(MapError::OutOfTables)
        });
        assert_eq!(res, Err(MapError::OutOfTables));
    }

    #[test]
    fn boot_mappings_map_nothing_for_el0() {
        // User space belongs to each process's own table: the boot
        // mappings give EL0 nothing, and devices may sit at any physical
        // address below the kernel slot.
        let ram = [r(RAM.0, RAM.1)];
        let devices = [r(UART.0, UART.1), r(0x40_0000, 0x40_1000)];
        let all = collect(&qemu_image(), r(DTB.0, DTB.1), &devices, &ram).unwrap();
        assert!(all.iter().all(|(_, m)| !m.attrs.access.is_user()));
        // A DTB in user space is outside the kernel slot.
        assert_eq!(
            collect(&qemu_image(), r(0x7f_0000, 0x80_0000), &[r(UART.0, UART.1)], &ram),
            Err(MapError::KernelOutsideSlot)
        );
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

    #[test]
    fn canonical_addresses() {
        for addr in [0, 0x0000_ffff_ffff_ffff, 0xffff_0000_0000_0000, u64::MAX] {
            assert!(is_canonical(addr), "{addr:#x}");
        }
        for addr in [0x0001_0000_0000_0000, 0xfffe_ffff_ffff_ffff, 0x8000_0000_0000_0000] {
            assert!(!is_canonical(addr), "{addr:#x}");
        }
    }

    #[test]
    fn kernel_regions_do_not_overlap() {
        assert!(regions_are_good(&REGIONS, VA_BITS));
        assert_eq!(REGIONS.map(|r| r.0), [PAGE_OFFSET, KSTACK_START, IOREMAP_START, IMAGE_START]);
        assert_eq!((IMAGE_START, IMAGE_SIZE), (0x4000_0000, 0x4000_0000), "the slot after user space");
        // The linear map ends right where the stacks start: one byte more is
        // too much.
        let mut longer = REGIONS;
        longer[0].1 += 1;
        assert!(!regions_are_good(&longer, VA_BITS));
    }
}
