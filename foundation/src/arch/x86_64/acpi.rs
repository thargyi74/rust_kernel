// SPDX-License-Identifier: GPL-2.0-only
//! How a PC is turned off: ACPI's sleep state S5, through the registers PM1a
//! and PM1b. Linux counterpart: `acpi_hw_legacy_sleep`
//! (`drivers/acpi/acpica/hwsleep.c:28-166`).

use super::cpu::{inw, outb, outw};
use super::halt;
use crate::console::Console;
use crate::platform::Platform;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU16, Ordering::Relaxed};

/// The number for "off" that the sleep-type bits need. Each PC has its own, in
/// the byte code of its tables (`\_S5`), which we do not read. This one is
/// right for QEMU. On another machine the power-off may do nothing, and then
/// the CPU halts.
const S5_TYPE_QEMU: u16 = 0;

/// The sleep type, bits 12:10, and "go now", bit 13 (`ACPI_BITMASK_SLEEP_TYPE`
/// and `ACPI_BITMASK_SLEEP_ENABLE`, `drivers/acpi/acpica/aclocal.h`).
const SLEEP_TYPE: u16 = 0x1c00;
const SLEEP_ENABLE: u16 = 0x2000;

/// A port that nothing uses. An access takes about 1 µs (Linux
/// `native_io_delay`, `arch/x86/kernel/io_delay.c`).
const DELAY_PORT: u16 = 0x80;

/// How long the machine may take to turn itself off, in accesses of
/// [`DELAY_PORT`]: about a second.
const PATIENCE: u32 = 1_000_000;

/// There is no register to turn the machine off with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerError;

impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ACPI: no PM1a register, power off will halt")
    }
}

/// The I/O ports of the two registers; 0 for none.
static PM1A: AtomicU16 = AtomicU16::new(0);
static PM1B: AtomicU16 = AtomicU16::new(0);

/// Remembers the registers for [`power_off`].
pub(crate) fn init(platform: &Platform) -> Result<(), PowerError> {
    let (pm1a, pm1b) = platform.power_registers();
    if pm1a == 0 {
        return Err(PowerError);
    }
    PM1B.store(pm1b, Relaxed);
    PM1A.store(pm1a, Relaxed);
    Ok(())
}

/// Powers the machine off. Never returns. If that does not work, it halts the
/// CPU.
pub(crate) fn power_off() -> ! {
    let pm1a = PM1A.load(Relaxed);
    if pm1a != 0 {
        enter_s5(pm1a, PM1B.load(Relaxed));
        for _ in 0..PATIENCE {
            // SAFETY: nothing listens on this port.
            unsafe { outb(DELAY_PORT, 0) };
        }
    }
    let _ = writeln!(Console, "reboot: Power off not available: System halted instead");
    halt()
}

/// Writes the sleep type, and then the same with "go now", to both registers
/// (`hwsleep.c:81-131`): some machines need two writes.
fn enter_s5(pm1a: u16, pm1b: u16) {
    // SAFETY: `pm1a` is the FADT's PM1a control register. Reading it has no
    // effect.
    let old = unsafe { inw(pm1a) };
    let value = (old & !(SLEEP_TYPE | SLEEP_ENABLE)) | (S5_TYPE_QEMU << 10);
    for v in [value, value | SLEEP_ENABLE] {
        for port in [pm1a, pm1b].into_iter().filter(|&port| port != 0) {
            // SAFETY: these are the FADT's PM1 control registers. With these
            // values the machine goes off, which is what the caller wants; the
            // kernel needs nothing of it afterwards.
            unsafe { outw(port, v) };
        }
    }
}
