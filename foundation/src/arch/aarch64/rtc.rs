// SPDX-License-Identifier: GPL-2.0-only
//! The clock chip of an ARM64 machine: a PL031. Linux counterpart:
//! `drivers/rtc/rtc-pl031.c`. The register map is in
//! `klib::drivers::rtc::pl031`.
//!
//! Linux also turns the chip's counter on (`:328-334`), sets the time and uses
//! the alarm. We only read: on QEMU the counter always runs, and on a real
//! machine the firmware has set it.
//!
//! Like the GIC, the chip is first found in the boot device tree (with the MMU
//! off), then mapped by `paging_init` (at its `ioremap` address in `TTBR1`),
//! and only then used.

use super::mmu_enabled;
use crate::platform::Platform;
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use klib::drivers::rtc::pl031::{REGS_SIZE, RTC_DR, find_pl031};
use klib::mm::addr::{PhysAddr, PhysRange, VirtAddr};
use klib::mm::layout::ioremap_va;

/// Where the chip is, from [`probe`] (physical); 0 means none. Plain loads and
/// stores: `probe` runs with the MMU off. Only the boot CPU writes the two,
/// before it starts the others.
static PHYS: AtomicUsize = AtomicUsize::new(0);
/// Where `paging_init` mapped it, from [`mark_mapped`]; 0 before that.
static VIRT: AtomicUsize = AtomicUsize::new(0);

/// Finds the clock chip in the boot device tree and remembers where it is, for
/// `paging_init` to map. It takes the [`Platform`] because the address becomes raw
/// MMIO: a made-up device tree could aim it at any memory. The feature
/// `test-no-rtc` finds nothing.
///
/// # Panics
///
/// If the MMU is already on: `paging_init` has run, so the chip would never be
/// mapped.
pub(crate) fn probe(platform: &Platform) {
    if mmu_enabled() {
        panic!("rtc::probe after paging_init: the clock chip would not be mapped");
    }
    if cfg!(feature = "test-no-rtc") {
        return;
    }
    // One that `paging_init` could not map counts as none: a machine without
    // the date is better than one that does not boot.
    if let Some(base) = find_pl031(platform.fdt()).filter(|&base| ioremap_va(PhysAddr::new(base)).is_some()) {
        PHYS.store(base as usize, Relaxed);
    }
}

/// The chip's registers, if [`probe`] found one.
pub(crate) fn mmio_range() -> Option<PhysRange> {
    match PHYS.load(Relaxed) {
        0 => None,
        base => PhysRange::new(PhysAddr::new(base as u64), REGS_SIZE as u64),
    }
}

/// Called by `paging_init` once the range from [`mmio_range`] is mapped at
/// `va`. From then on [`read_time`] works.
pub(crate) fn mark_mapped(va: VirtAddr) {
    VIRT.store(va.as_u64() as usize, Relaxed);
}

/// The time of day: the seconds since 1970. `None` if the machine has no clock
/// chip that we know, and before `paging_init`.
pub(crate) fn read_time() -> Option<u32> {
    match VIRT.load(Relaxed) {
        0 => None,
        base => Some(read_chip(base)),
    }
}

/// The seconds since 1970 from the chip at `base` (`pl031_read_time`,
/// `rtc-pl031.c:245-252`). `base` comes from [`read_time`]: it is where
/// `paging_init` mapped the chip that [`probe`] found in the boot device tree.
fn read_chip(base: usize) -> u32 {
    // SAFETY: the bootloader's device tree says that a PL031 is at `base`, with
    // at least REGS_SIZE bytes of registers, and `find_pl031` checked that it is
    // 4-byte aligned; `paging_init` keeps it 4-byte aligned and mapped as Device
    // memory for good. RTC_DR is a 32-bit register at its start, read with an
    // aligned volatile load. The read changes nothing.
    unsafe { ((base + RTC_DR) as *const u32).read_volatile() }
}
