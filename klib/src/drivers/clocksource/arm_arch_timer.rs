// SPDX-License-Identifier: GPL-2.0-only
//! ARM architected timer facts: which interrupt the virtual timer raises,
//! its control bits, and how its rate is printed. Linux counterpart:
//! `drivers/clocksource/arm_arch_timer.c` and
//! `include/clocksource/arm_arch_timer.h`.

use core::fmt;

use crate::drivers::irqchip::gic::dt_hwirq;
use crate::fdt::Fdt;

// `CNTV_CTL_EL0` bits (`arm_arch_timer.h:12-14`).
pub const ARCH_TIMER_CTRL_ENABLE: u64 = 1 << 0;
pub const ARCH_TIMER_CTRL_IT_MASK: u64 = 1 << 1;
pub const ARCH_TIMER_CTRL_IT_STAT: u64 = 1 << 2;

// `CNTKCTL_EL1` bits: what EL0 may use (`arm_arch_timer.h:54-60`).
pub const ARCH_TIMER_USR_PCT_ACCESS_EN: u64 = 1 << 0;
pub const ARCH_TIMER_USR_VCT_ACCESS_EN: u64 = 1 << 1;
pub const ARCH_TIMER_VIRT_EVT_EN: u64 = 1 << 2;
pub const ARCH_TIMER_USR_VT_ACCESS_EN: u64 = 1 << 8;
pub const ARCH_TIMER_USR_PT_ACCESS_EN: u64 = 1 << 9;

/// `CNTKCTL_EL1` from its `old` value, as `arch_counter_set_user_access`
/// sets it (`arm_arch_timer.c:779-801`): EL0 may not touch the timers or the
/// physical counter, and the virtual event stream is off, but EL0 may read
/// the virtual counter. Its reset value is UNKNOWN, so the kernel sets it
/// before the first `eret` to EL0; otherwise user code might reprogram
/// `CNTV_*` and stop the tick.
pub const fn cntkctl_user_access(old: u64) -> u64 {
    let closed = ARCH_TIMER_USR_PT_ACCESS_EN
        | ARCH_TIMER_USR_VT_ACCESS_EN
        | ARCH_TIMER_USR_VCT_ACCESS_EN
        | ARCH_TIMER_VIRT_EVT_EN
        | ARCH_TIMER_USR_PCT_ACCESS_EN;
    (old & !closed) | ARCH_TIMER_USR_VCT_ACCESS_EN
}

/// The virtual timer's index in the binding's `interrupts` list: secure
/// physical, non-secure physical, virtual, hypervisor
/// (`ARCH_TIMER_VIRT_PPI`, `arm_arch_timer.h:35-38`).
pub const ARCH_TIMER_VIRT_PPI: usize = 2;

/// Cells per `interrupts` entry: the GIC's `#interrupt-cells`.
const INTERRUPT_CELLS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerError {
    /// No node compatible with `"arm,armv8-timer"`.
    NotFound,
    /// `interrupts` has no PPI entry for the virtual timer.
    BadInterrupts,
    /// `CNTFRQ_EL0` reads 0.
    ZeroRate,
}

/// The INTID of the virtual timer, from the `"arm,armv8-timer"` node's
/// `interrupts` (`arch_timer_of_init` reads it with `irq_of_parse_and_map`).
pub fn virt_timer_intid(fdt: &Fdt<'_>) -> Result<u32, TimerError> {
    let node = super::super::find_first(fdt, &|n| n.is_compatible("arm,armv8-timer")).ok_or(TimerError::NotFound)?;
    let value = node.property("interrupts").unwrap_or(&[]);
    let (entries, rest) = value.as_chunks::<{ INTERRUPT_CELLS * 4 }>();
    if !rest.is_empty() {
        return Err(TimerError::BadInterrupts);
    }
    let entry = entries.get(ARCH_TIMER_VIRT_PPI).ok_or(TimerError::BadInterrupts)?;
    let mut cells = [0u32; INTERRUPT_CELLS];
    for (cell, bytes) in cells.iter_mut().zip(entry.as_chunks::<4>().0) {
        *cell = u32::from_be_bytes(*bytes);
    }
    // The virtual timer is per CPU, so it must be a PPI (type 1).
    if cells[0] != 1 {
        return Err(TimerError::BadInterrupts);
    }
    dt_hwirq(cells).ok_or(TimerError::BadInterrupts)
}

/// A timer rate in Hz that prints as `arch_timer_banner` does:
/// `"%lu.%02luMHz"` (`arm_arch_timer.c:876-879`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate(pub u64);

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}MHz", self.0 / 1_000_000, (self.0 / 10_000) % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::Fdt;
    use crate::fdt::testing::Builder;

    const QEMU: &[u8] = include_bytes!("../../../testdata/qemu-virt-512m.dtb");

    #[test]
    fn cntkctl_closes_the_timers_to_el0_but_not_the_virtual_counter() {
        // EL0 may read the virtual counter (for a vDSO), nothing else; the
        // event-stream trigger bits (7:4) and the bits above 9 are kept.
        assert_eq!(cntkctl_user_access(0), ARCH_TIMER_USR_VCT_ACCESS_EN);
        assert_eq!(cntkctl_user_access(0x3ff), 0x0fa);
        assert_eq!(cntkctl_user_access(0x307), 0x002);
        assert_eq!(cntkctl_user_access(0x2_0000_00f0), 0x2_0000_00f2);
    }

    fn timer_with(interrupts: &[u32]) -> Result<u32, TimerError> {
        let mut b = Builder::new();
        b.begin("").prop_u32("#address-cells", &[1]).prop_u32("#size-cells", &[1]);
        b.begin("timer").prop_str("compatible", "arm,armv8-timer").prop_u32("interrupts", interrupts).end().end();
        let blob = b.finish();
        virt_timer_intid(&Fdt::new(&blob).unwrap())
    }

    #[test]
    fn qemu_virt_timer_is_intid_27() {
        assert_eq!(virt_timer_intid(&Fdt::new(QEMU).unwrap()), Ok(27));
    }

    #[test]
    fn rate_prints_like_linux() {
        assert_eq!(format!("{}", Rate(62_500_000)), "62.50MHz");
        assert_eq!(format!("{}", Rate(19_200_000)), "19.20MHz");
        assert_eq!(format!("{}", Rate(1_000_000_000)), "1000.00MHz");
    }

    #[test]
    fn timer_with_two_interrupt_entries_is_bad_interrupts() {
        assert_eq!(timer_with(&[1, 13, 0x104, 1, 14, 0x104]), Err(TimerError::BadInterrupts));
    }

    #[test]
    fn timer_with_spi_virt_entry_is_bad_interrupts() {
        assert_eq!(timer_with(&[1, 13, 0x104, 1, 14, 0x104, 0, 11, 4]), Err(TimerError::BadInterrupts));
        assert_eq!(timer_with(&[1, 13, 0x104, 1, 14, 0x104, 1, 11, 0x104]), Ok(27));
    }

    #[test]
    fn timer_interrupts_not_in_whole_entries_are_bad_interrupts() {
        assert_eq!(timer_with(&[1, 13, 0x104, 1, 14, 0x104, 1, 11]), Err(TimerError::BadInterrupts));
    }

    #[test]
    fn tree_without_timer_is_not_found() {
        let mut b = Builder::new();
        b.begin("").prop_u32("#address-cells", &[1]).prop_u32("#size-cells", &[1]).end();
        let blob = b.finish();
        assert_eq!(virt_timer_intid(&Fdt::new(&blob).unwrap()), Err(TimerError::NotFound));
    }
}
