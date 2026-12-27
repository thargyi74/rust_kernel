// SPDX-License-Identifier: GPL-2.0-only
//! ARM PL031 clock chip. Linux counterpart: `drivers/rtc/rtc-pl031.c`. The
//! register map is in `klib::drivers::rtc::pl031`.
//!
//! Linux also turns the chip's counter on (`:328-334`), sets the time and uses
//! the alarm. We only read: on QEMU the counter always runs, and on a real
//! machine the firmware has set it.

use klib::drivers::rtc::pl031::RTC_DR;

/// The seconds since 1970 from the chip at `base` (`pl031_read_time`,
/// `rtc-pl031.c:245-252`). `base` comes from `rtc::read_time`: it is where
/// `paging_init` mapped the chip that `rtc::probe` found in the boot device
/// tree.
pub(crate) fn read_time(base: usize) -> u32 {
    // SAFETY: the bootloader's device tree says that a PL031 is at `base`, with
    // at least REGS_SIZE bytes of registers, and `find_pl031` checked that it is
    // 4-byte aligned; `paging_init` keeps it 4-byte aligned and mapped as Device
    // memory for good. RTC_DR is a 32-bit register at its start, read with an
    // aligned volatile load. The read changes nothing.
    unsafe { ((base + RTC_DR) as *const u32).read_volatile() }
}
