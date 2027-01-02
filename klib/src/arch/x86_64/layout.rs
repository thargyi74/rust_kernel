// SPDX-License-Identifier: GPL-2.0-only
//! Where the kernel lies in x86-64's address space, and the boot layout: the
//! image in the top 2 GiB, all RAM in the linear map, and the devices. All of
//! it is in the upper half of one table; the lower half belongs to the
//! programs. Linux counterpart: `Documentation/arch/x86/x86_64/mm.rst` and
//! `arch/x86/include/asm/page_64_types.h`.

use crate::mm::addr::{PhysAddr, PhysRange, VirtAddr};
use crate::mm::layout::{
    IOREMAP_PA_LIMIT, ImageLayout, KSTACK_SLOTS, LinearMap, THREAD_ALIGN, check_devices, check_image_and_ram,
    device_mappings, high_bits_are_equal, ram_mappings, regions_are_good,
};
use crate::mm::map::{Access, Attrs, MapError, Mapping, MemType};

/// The size of a virtual address without its sign: bits 63 to 47 must all be
/// equal.
const VA_BITS: u32 = 47;

/// The start of the linear map (`__PAGE_OFFSET_BASE_L4`,
/// `page_64_types.h:42`).
pub const PAGE_OFFSET: u64 = 0xffff_8880_0000_0000;

/// The linear map has 64 TiB (`mm.rst:57`). RAM above that is not used.
pub const LINEAR_SIZE: u64 = 1 << 46;

/// The kernel-stack area. Linux leaves this hole to a hypervisor (`mm.rst:55`);
/// we have none.
pub const KSTACK_START: u64 = 0xffff_8000_0000_0000;

/// The `ioremap` area, where Linux has its own (`mm.rst:59`).
pub const IOREMAP_START: u64 = 0xffff_c900_0000_0000;

/// What to add to a physical address of the image to get the virtual one
/// (`__START_KERNEL_map`, `page_64_types.h:46`).
pub const IMAGE_OFFSET: u64 = 0xffff_ffff_8000_0000;
/// The image must end before this physical address (`KERNEL_IMAGE_SIZE`,
/// `page_64_types.h:85`).
pub const IMAGE_SIZE: u64 = 1 << 30;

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
    (IMAGE_OFFSET, IMAGE_SIZE),
];

const _: () = assert!(regions_are_good(&REGIONS, VA_BITS), "two areas of the kernel overlap");

/// The entries of the top-level table for the areas that are empty at first: the
/// kernel stacks (256) and the devices (402 and 403). `paging_init` makes their
/// tables, because every program gets a copy of the top level.
pub const LATE_SLOTS: [usize; 3] = [256, 402, 403];

/// Where the image's byte at the physical address `pa` runs, or `None` if the
/// image cannot be there.
pub fn image_va(pa: PhysAddr) -> Option<VirtAddr> {
    if pa.as_u64() >= IMAGE_SIZE {
        return None;
    }
    VirtAddr::new(IMAGE_OFFSET + pa.as_u64())
}

/// Every mapping the kernel needs after `paging_init`, in order, passed to
/// `emit`:
/// - the image at [`image_va`]: `text` read-execute, `rodata` read-only,
///   `data` and `stack` read-write. The gap between `data` and `stack` stays
///   unmapped: it is the stack's guard page;
/// - the linear map: every RAM range read-write, except the alias of `text` and
///   `rodata`, which is read-only;
/// - each device read-write at its `ioremap_va`.
///
/// Empty pieces are left out. Nothing is emitted unless the layout passes
/// every check first:
/// - each image part lies inside one RAM range (`ImageOutsideRam`) and below
///   [`IMAGE_SIZE`] (`KernelOutsideSlot`);
/// - no device shares a page with the image, with RAM or with another device
///   (`Overlap`);
/// - every device ends at or below `IOREMAP_PA_LIMIT`, and all RAM fits in the
///   linear map (`OutOfRange`).
pub fn boot_mappings(
    image: &ImageLayout,
    devices: &[PhysRange],
    ram: &[PhysRange],
    lm: &LinearMap,
    mut emit: impl FnMut(Mapping) -> Result<(), MapError>,
) -> Result<(), MapError> {
    check_image_and_ram(image, ram, lm)?;
    let parts = image.parts();
    if parts.iter().any(|p| p.end().as_u64() > IMAGE_SIZE) {
        return Err(MapError::KernelOutsideSlot);
    }
    check_devices(devices, parts.iter().chain(ram))?;

    let accesses = [Access::ReadExecute, Access::ReadOnly, Access::ReadWrite, Access::ReadWrite];
    for (range, access) in parts.into_iter().zip(accesses) {
        if range.is_empty() {
            continue;
        }
        let va = image_va(range.start()).ok_or(MapError::KernelOutsideSlot)?;
        let attrs = Attrs { access, mem: MemType::Normal };
        emit(Mapping { va, pa: range.start(), size: range.size(), attrs })?;
    }
    ram_mappings(image, ram, lm, &mut emit)?;
    device_mappings(devices, emit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::x86_64::Pte;
    use crate::mm::layout::ioremap_va;
    use crate::mm::pgtable::testing::VecTables;
    use crate::mm::pgtable::{TableMemory, map, translate};

    fn r(start: u64, end: u64) -> PhysRange {
        PhysRange::from_bounds(PhysAddr::new(start), PhysAddr::new(end)).unwrap()
    }

    fn image() -> ImageLayout {
        ImageLayout {
            text: r(0x100_0000, 0x108_0000),
            rodata: r(0x108_0000, 0x10a_0000),
            data: r(0x10a_0000, 0x10b_5000),
            stack: r(0x10c_0000, 0x10d_0000),
        }
    }

    const IO_APIC: (u64, u64) = (0xfec0_0000, 0xfec0_1000);

    fn ram() -> [PhysRange; 2] {
        [r(0, 0x9_f000), r(0x10_0000, 0x1ffd_f000)]
    }

    fn collect(image: &ImageLayout, devices: &[PhysRange], ram: &[PhysRange]) -> Result<Vec<Mapping>, MapError> {
        let lm = LinearMap::new(PAGE_OFFSET, ram[0].start());
        let mut out = Vec::new();
        boot_mappings(image, devices, ram, &lm, |m| {
            out.push(m);
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn canonical_addresses() {
        for addr in [0, 0x0000_7fff_ffff_ffff, 0xffff_8000_0000_0000, u64::MAX] {
            assert!(is_canonical(addr), "{addr:#x}");
        }
        for addr in [0x0000_8000_0000_0000, 0xffff_7fff_ffff_ffff, 0xffff_0000_0000_0000] {
            assert!(!is_canonical(addr), "{addr:#x}");
        }
    }

    #[test]
    fn kernel_regions_do_not_overlap() {
        assert!(regions_are_good(&REGIONS, VA_BITS));
        assert_eq!(REGIONS.map(|r| r.0), [PAGE_OFFSET, KSTACK_START, IOREMAP_START, IMAGE_OFFSET]);
        // No room for the 128 TiB that ARM64 has.
        let mut longer = REGIONS;
        longer[0].1 = 1 << 47;
        assert!(!regions_are_good(&longer, VA_BITS));
        // The entries of the top-level table that they use.
        let slots = REGIONS.map(|(start, size)| ((start >> 39) & 511, ((start + (size - 1)) >> 39) & 511));
        assert_eq!(slots, [(273, 400), (256, 256), (402, 403), (511, 511)]);
        assert_eq!(LATE_SLOTS, [256, 402, 403]);
    }

    #[test]
    fn boot_mappings_translate() {
        let mut t = VecTables::new(None);
        let root = t.alloc_table().unwrap();
        let lm = LinearMap::new(PAGE_OFFSET, PhysAddr::new(0));
        boot_mappings(&image(), &[r(IO_APIC.0, IO_APIC.1)], &ram(), &lm, |m| map::<Pte>(&mut t, root, &m)).unwrap();
        let at = |a: u64| translate::<Pte>(&t, root, VirtAddr::new(a).unwrap()).map(|x| x.0.as_u64());
        assert_eq!(at(0xffff_ffff_8100_0000), Some(0x100_0000));
        assert_eq!(at(0xffff_ffff_810b_4ff8), Some(0x10b_4ff8));
        assert_eq!(at(0xffff_ffff_810b_5000), None, "the stack guard");
        assert_eq!(at(0xffff_ffff_810b_fff8), None, "the stack guard");
        assert_eq!(at(0xffff_ffff_810c_0000), Some(0x10c_0000));
        assert_eq!(at(0xffff_ffff_810d_0000), None, "past the image");
        assert_eq!(at(0xffff_8880_0000_0000), Some(0));
        assert_eq!(at(0xffff_8880_0009_f000), None, "not RAM");
        assert_eq!(at(0xffff_8880_1ffd_eff8), Some(0x1ffd_eff8));
        assert_eq!(at(ioremap_va(PhysAddr::new(IO_APIC.0)).unwrap().as_u64()), Some(IO_APIC.0));
        assert_eq!(at(0x100_0000), None, "nothing is left at the physical address");
    }

    #[test]
    fn text_is_read_only_everywhere() {
        let all = collect(&image(), &[r(IO_APIC.0, IO_APIC.1)], &ram()).unwrap();
        let text_and_rodata = r(0x100_0000, 0x10a_0000);
        for m in &all {
            let range = PhysRange::new(m.pa, m.size).unwrap();
            assert!(!m.attrs.access.is_user());
            assert!(!range.overlaps(&text_and_rodata) || m.attrs.access != Access::ReadWrite, "{m:?}");
            if m.attrs.access == Access::ReadExecute {
                assert_eq!((m.va.as_u64(), range), (0xffff_ffff_8100_0000, image().text));
            }
        }
        let linear: u64 =
            all.iter().filter(|m| m.va.as_u64() < IMAGE_OFFSET && m.attrs.mem == MemType::Normal).map(|m| m.size).sum();
        assert_eq!(linear, 0x9_f000 + 0x1fed_f000, "all RAM is in the linear map");
    }

    #[test]
    fn bad_layouts() {
        let big_ram = [r(0, 0x1_0000_0000)];
        let high = ImageLayout { stack: r(IMAGE_SIZE - 0x1000, IMAGE_SIZE + 0x1000), ..image() };
        assert_eq!(collect(&high, &[], &big_ram), Err(MapError::KernelOutsideSlot));
        let last = ImageLayout { stack: r(IMAGE_SIZE - 0x1_0000, IMAGE_SIZE), ..image() };
        assert!(collect(&last, &[], &big_ram).is_ok());
        let outside = ImageLayout { text: r(0xa_0000, 0xb_0000), ..image() };
        assert_eq!(collect(&outside, &[], &ram()), Err(MapError::ImageOutsideRam));
        assert_eq!(
            collect(&image(), &[r(0x20_0000, 0x20_1000)], &ram()),
            Err(MapError::Overlap { pa: 0x20_0000 }),
            "a device in RAM"
        );
        let far = [r(IOREMAP_PA_LIMIT, IOREMAP_PA_LIMIT + 0x1000)];
        assert_eq!(collect(&image(), &far, &ram()), Err(MapError::OutOfRange));
        assert_eq!(image_va(PhysAddr::new(IMAGE_SIZE)), None);
    }
}
