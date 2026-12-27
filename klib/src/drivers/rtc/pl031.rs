// SPDX-License-Identifier: GPL-2.0-only
//! ARM PL031 clock chip facts: where it is, and its one register that we read.
//! Linux counterpart: `drivers/rtc/rtc-pl031.c`.

use crate::fdt::Fdt;

/// The seconds since 1970, in 32 bits (`rtc-pl031.c:28`). It goes over in the
/// year 2106.
pub const RTC_DR: usize = 0x00;

/// Bytes of registers the driver touches.
pub const REGS_SIZE: usize = RTC_DR + 4;

/// The physical address of the first `"arm,pl031"` in the device tree. `None`
/// if there is none, or if its `reg` cannot be right: address 0, not aligned
/// to its 32-bit registers, or too small for them.
pub fn find_pl031(fdt: &Fdt<'_>) -> Option<u64> {
    let node = super::super::find_first(fdt, &|n| n.is_compatible("arm,pl031"))?;
    let (base, size) = node.reg().ok()?.next()?;
    let good = base != 0 && base.is_multiple_of(4) && size >= REGS_SIZE as u64 && base.checked_add(size).is_some();
    good.then_some(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::testing::Builder;

    const QEMU: &[u8] = include_bytes!("../../../testdata/qemu-virt-512m.dtb");

    /// The answer for a tree with one node, `compatible` with that and with
    /// this `reg` (one cell for the address, one for the size).
    fn find(compatible: &str, reg: &[u32]) -> Option<u64> {
        let mut b = Builder::new();
        b.begin("").prop_u32("#address-cells", &[1]).prop_u32("#size-cells", &[1]);
        b.begin("clock").prop_str("compatible", compatible).prop_u32("reg", reg).end().end();
        let blob = b.finish();
        find_pl031(&Fdt::new(&blob).unwrap())
    }

    #[test]
    fn finds_the_chip_of_qemu() {
        assert_eq!(find_pl031(&Fdt::new(QEMU).unwrap()), Some(0x0901_0000));
        assert_eq!(find("arm,pl031", &[0x0901_0000, 0x1000]), Some(0x0901_0000));
        assert_eq!(find("arm,pl011", &[0x0901_0000, 0x1000]), None);
    }

    #[test]
    fn a_bad_reg_is_no_chip() {
        for reg in [&[0, 0x1000][..], &[0x0901_0002, 0x1000], &[0x0901_0000, 3], &[]] {
            assert_eq!(find("arm,pl031", reg), None, "{reg:x?}");
        }
    }
}
