// SPDX-License-Identifier: GPL-2.0-only
//! The clock chip, which knows the time of day. Linux counterpart:
//! `drivers/rtc/`, cut down to one chip and to reading it.
//!
//! Like the GIC, it is first found in the boot device tree (with the MMU off),
//! then mapped by `paging_init` (at its `ioremap` address in `TTBR1`), and only
//! then used. A machine without the chip still works.

use crate::arch;
use crate::boot::BootFdt;
use crate::drivers::pl031;
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use klib::drivers::rtc::pl031::{REGS_SIZE, find_pl031};
use klib::mm::addr::{PhysAddr, PhysRange, VirtAddr};
use klib::mm::layout::ioremap_va;

/// Where the chip is, from [`probe`] (physical); 0 means none. Plain loads and
/// stores: `probe` runs with the MMU off. Only the boot CPU writes the two,
/// before it starts the others.
static PHYS: AtomicUsize = AtomicUsize::new(0);
/// Where `paging_init` mapped it, from [`mark_mapped`]; 0 before that.
static VIRT: AtomicUsize = AtomicUsize::new(0);

/// Finds the clock chip in the boot device tree and remembers where it is, for
/// `paging_init` to map. It takes a [`BootFdt`] because the address becomes raw
/// MMIO: a made-up device tree could aim it at any memory. The feature
/// `test-no-rtc` finds nothing.
///
/// # Panics
///
/// If the MMU is already on: `paging_init` has run, so the chip would never be
/// mapped.
pub fn probe(fdt: &BootFdt) {
    if arch::mmu_enabled() {
        panic!("rtc::probe after paging_init: the clock chip would not be mapped");
    }
    if cfg!(feature = "test-no-rtc") {
        return;
    }
    // One that `paging_init` could not map counts as none: a machine without
    // the date is better than one that does not boot.
    if let Some(base) = find_pl031(fdt).filter(|&base| ioremap_va(PhysAddr::new(base)).is_some()) {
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
pub fn read_time() -> Option<u32> {
    match VIRT.load(Relaxed) {
        0 => None,
        base => Some(pl031::read_time(base)),
    }
}
