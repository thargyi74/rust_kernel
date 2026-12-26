// SPDX-License-Identifier: GPL-2.0-only
//! GICv2 facts: where the device tree puts it, its register map, and the
//! small decisions the driver makes. Linux counterpart:
//! `drivers/irqchip/irq-gic.c` and `include/linux/irqchip/arm-gic.h`.

use crate::fdt::Fdt;
use crate::mm::addr::{PhysAddr, PhysRange};

// CPU interface registers (`arm-gic.h:10-21`).
pub const GIC_CPU_CTRL: usize = 0x00;
pub const GIC_CPU_PRIMASK: usize = 0x04;
pub const GIC_CPU_INTACK: usize = 0x0c;
pub const GIC_CPU_EOI: usize = 0x10;

// Distributor registers (`arm-gic.h:42-55`).
pub const GIC_DIST_CTRL: usize = 0x000;
pub const GIC_DIST_CTR: usize = 0x004;
pub const GIC_DIST_ENABLE_SET: usize = 0x100;
pub const GIC_DIST_ENABLE_CLEAR: usize = 0x180;
pub const GIC_DIST_ACTIVE_CLEAR: usize = 0x380;
pub const GIC_DIST_PRI: usize = 0x400;
pub const GIC_DIST_TARGET: usize = 0x800;
pub const GIC_DIST_CONFIG: usize = 0xc00;
pub const GIC_DIST_SOFTINT: usize = 0xf00;

/// The priority every interrupt gets (`GICD_INT_DEF_PRI`,
/// `arm-gic-common.h:12`).
pub const GICD_INT_DEF_PRI: u32 = 0xa0;
/// The CPU interface's priority mask: let through anything above `0xf0`
/// (`GICC_INT_PRI_THRESHOLD`, `arm-gic.h:23`).
pub const GICC_INT_PRI_THRESHOLD: u32 = 0xf0;

/// INTIDs at or above this are special: 1023 means "no interrupt pending"
/// (`irq-gic.c:344-345`).
const FIRST_SPECIAL_INTID: u32 = 1020;

/// The compatible strings of a GICv2, as Linux's `IRQCHIP_DECLARE`s list
/// them for `gic_of_init` (`irq-gic.c:1515-1523`), less the vendor ones.
pub const COMPATIBLE: [&str; 5] =
    ["arm,gic-400", "arm,cortex-a15-gic", "arm,cortex-a9-gic", "arm,cortex-a7-gic", "arm,pl390"];

/// Smallest distributor and CPU-interface ranges a GICv2 can have. Linux
/// checks the CPU interface's 8 KiB (`gic_check_eoimode`,
/// `irq-gic.c:1295-1318`); the distributor's registers end below
/// `GIC_DIST_SOFTINT` + 0x100, inside one 4 KiB page.
const MIN_DIST_SIZE: u64 = 0x1000;
const MIN_CPU_SIZE: u64 = 0x2000;

/// Where a GICv2's two register blocks are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GicV2 {
    pub dist: PhysRange,
    pub cpu: PhysRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GicError {
    /// No node with `interrupt-controller` and a GICv2 compatible string.
    NotFound,
    /// `reg` is malformed, has fewer than two entries, or wraps.
    BadReg,
    /// A register block is smaller than a GICv2's.
    TooSmall,
}

/// The first GICv2 in the tree, depth-first, as `of_irq_init` finds
/// interrupt controllers. Its `reg` entries 0 and 1 are the distributor
/// and the CPU interface (`irq-gic.c:1394`, `:1398`).
pub fn find_gicv2(fdt: &Fdt<'_>) -> Result<GicV2, GicError> {
    let node = super::super::find_first(fdt, &|n| {
        n.property("interrupt-controller").is_some() && COMPATIBLE.iter().any(|c| n.is_compatible(c))
    })
    .ok_or(GicError::NotFound)?;
    let mut reg = node.reg().map_err(|_| GicError::BadReg)?;
    let mut next = || {
        let (start, size) = reg.next().ok_or(GicError::BadReg)?;
        PhysRange::new(PhysAddr::new(start), size).ok_or(GicError::BadReg)
    };
    let (dist, cpu) = (next()?, next()?);
    if dist.size() < MIN_DIST_SIZE || cpu.size() < MIN_CPU_SIZE {
        return Err(GicError::TooSmall);
    }
    Ok(GicV2 { dist, cpu })
}

/// The INTID in a `GICC_IAR` value: bits 9:0 (`GICC_IAR_INT_ID_MASK`,
/// `arm-gic.h:38`). `None` for the special INTIDs 1020 and up.
pub fn intid(iar: u32) -> Option<u32> {
    let id = iar & 0x3ff;
    (id < FIRST_SPECIAL_INTID).then_some(id)
}

/// The INTID of a 3-cell device-tree interrupt specifier
/// (`gic_irq_domain_translate`, `irq-gic.c:1081-1101`): an SPI is its
/// number + 32, a PPI its number + 16. Anything else is `None`.
pub fn dt_hwirq(cells: [u32; 3]) -> Option<u32> {
    match cells[0] {
        0 => cells[1].checked_add(32),
        1 if cells[1] < 16 => Some(cells[1] + 16),
        _ => None,
    }
}

/// How many INTIDs the distributor has, from `GICD_TYPER`'s ITLinesNumber
/// (`irq-gic.c:1205-1207`).
pub fn nr_irqs(ctr: u32) -> u32 {
    (32 * ((ctr & 0x1f) + 1)).min(FIRST_SPECIAL_INTID)
}

/// The `GICD_SGIR` value that sends SGI `sgi` to this CPU only
/// (TargetListFilter 0b10).
pub fn sgi_to_self(sgi: u8) -> Option<u32> {
    (sgi < 16).then_some((0b10 << 24) | u32::from(sgi))
}

/// The `GICD_SGIR` value that sends SGI `sgi` to the CPUs of `mask`, in
/// the GIC's own numbering (`gic_ipi_send_mask`, `irq-gic.c:824-848`).
/// `None` if there is no such SGI or nobody to send it to.
pub fn sgi_to_mask(mask: u8, sgi: u8) -> Option<u32> {
    (sgi < 16 && mask != 0).then_some((u32::from(mask) << 16) | u32::from(sgi))
}

/// The bit that the GIC gave to the CPU that reads `GICD_ITARGETSR0`. The
/// four bytes belong to SGIs 0 to 3, and each one shows the reader itself
/// (`gic_get_cpumask`, `irq-gic.c:415-432`). 0, which a GIC for one CPU
/// may give, is `None`.
pub fn own_mask(itargetsr0: u32) -> Option<u8> {
    let mask = itargetsr0.to_le_bytes().into_iter().fold(0, |all, byte| all | byte);
    (mask != 0).then_some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::Fdt;
    use crate::fdt::testing::Builder;

    const QEMU: &[u8] = include_bytes!("../../../testdata/qemu-virt-512m.dtb");

    /// A root node with 1/1 cells, still open.
    fn root() -> Builder {
        let mut b = Builder::new();
        b.begin("").prop_u32("#address-cells", &[1]).prop_u32("#size-cells", &[1]);
        b
    }

    fn gic_with_reg(reg: &[u32]) -> Result<GicV2, GicError> {
        let mut b = root();
        b.begin("intc@1000")
            .prop_str("compatible", "arm,cortex-a15-gic")
            .prop("interrupt-controller", &[])
            .prop_u32("reg", reg)
            .end()
            .end();
        let blob = b.finish();
        find_gicv2(&Fdt::new(&blob).unwrap())
    }

    #[test]
    fn qemu_gic_is_gicv2_at_0x0800_0000() {
        let g = find_gicv2(&Fdt::new(QEMU).unwrap()).unwrap();
        assert_eq!((g.dist.start().as_u64(), g.dist.size()), (0x0800_0000, 0x1_0000));
        assert_eq!((g.cpu.start().as_u64(), g.cpu.size()), (0x0801_0000, 0x1_0000));
    }

    #[test]
    fn intid_masks_cpu_bits_and_spots_spurious() {
        assert_eq!(intid(0x1c1b), Some(27));
        assert_eq!(intid(1019), Some(1019));
        assert_eq!(intid(1020), None);
        assert_eq!(intid(1023), None);
    }

    #[test]
    fn dt_hwirq_matches_linux() {
        assert_eq!(dt_hwirq([1, 11, 0x104]), Some(27));
        assert_eq!(dt_hwirq([0, 1, 4]), Some(33));
        assert_eq!(dt_hwirq([1, 16, 4]), None);
        assert_eq!(dt_hwirq([2, 0, 0]), None);
    }

    #[test]
    fn nr_irqs_from_ctr() {
        assert_eq!(nr_irqs(0), 32);
        assert_eq!(nr_irqs(8), 288);
        assert_eq!(nr_irqs(31), 1020);
    }

    #[test]
    fn sgi_to_self_value() {
        assert_eq!(sgi_to_self(15), Some(0x0200_000f));
        assert_eq!(sgi_to_self(16), None);
    }

    #[test]
    fn sgi_words() {
        assert_eq!(sgi_to_mask(0b1100, 0), Some(0x000c_0000));
        assert_eq!(sgi_to_mask(0x80, 15), Some(0x0080_000f));
        assert_eq!(sgi_to_mask(0, 0), None);
        assert_eq!(sgi_to_mask(1, 16), None);
    }

    #[test]
    fn own_mask_folds_the_four_bytes() {
        assert_eq!(own_mask(0x0404_0404), Some(4));
        assert_eq!(own_mask(0x0400_0000), Some(4), "one byte is enough");
        assert_eq!(own_mask(0), None);
    }

    #[test]
    fn gic_with_one_reg_entry_is_bad_reg() {
        assert_eq!(gic_with_reg(&[0x1000, 0x1000]), Err(GicError::BadReg));
    }

    #[test]
    fn gic_cpu_interface_under_8k_is_too_small() {
        assert_eq!(gic_with_reg(&[0x1000, 0x1000, 0x2000, 0x1000]), Err(GicError::TooSmall));
        assert_eq!(gic_with_reg(&[0x1000, 0xfff, 0x2000, 0x2000]), Err(GicError::TooSmall));
        assert!(gic_with_reg(&[0x1000, 0x1000, 0x2000, 0x2000]).is_ok());
    }

    #[test]
    fn tree_without_gic_is_not_found() {
        let mut b = root();
        b.begin("uart@1000").prop_str("compatible", "arm,pl011").prop_u32("reg", &[0x1000, 0x1000]).end();
        // A GIC compatible string without `interrupt-controller` is not one.
        b.begin("intc@2000")
            .prop_str("compatible", "arm,gic-400")
            .prop_u32("reg", &[0x2000, 0x1000, 0x3000, 0x2000])
            .end()
            .end();
        let blob = b.finish();
        assert_eq!(find_gicv2(&Fdt::new(&blob).unwrap()), Err(GicError::NotFound));
    }

    #[test]
    fn gic_below_the_root_is_found() {
        let mut b = root();
        b.begin("soc");
        b.begin("intc@1000")
            .prop_str("compatible", "arm,gic-400")
            .prop("interrupt-controller", &[])
            .prop_u32("reg", &[0x1000, 0x1000, 0x2000, 0x2000])
            .end()
            .end()
            .end();
        let blob = b.finish();
        let g = find_gicv2(&Fdt::new(&blob).unwrap()).unwrap();
        assert_eq!(g.cpu.start().as_u64(), 0x2000);
    }
}
