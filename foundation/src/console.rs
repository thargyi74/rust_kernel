// SPDX-License-Identifier: GPL-2.0-only
//! The boot console. Like Linux's `uart_console_write`
//! (`drivers/tty/serial/serial_core.c`), every `\n` is sent as `\r\n` so a
//! serial terminal returns to column 0.
//!
//! The UART is the device-tree node named by `/chosen` `stdout-path`, as in
//! Linux's `of_console_check` / earlycon `stdout-path` handling. Until
//! [`init`] finds it, output is dropped. With the MMU off the console
//! writes to the UART's physical address; once `paging_init` has turned
//! the MMU on, it writes through the UART's `ioremap` address in `TTBR1`
//! ([`remap`]).

use crate::boot::BootFdt;
use crate::drivers::pl011;
use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use klib::mm::addr::VirtAddr;

/// The address console writes go to; 0 means no console yet. Only plain
/// loads and stores: this runs with the MMU off, where read-modify-write
/// atomics are unreliable on real hardware.
static UART_BASE: AtomicUsize = AtomicUsize::new(0);
/// The UART's physical base and the size of its `reg` window, from the
/// device tree.
static UART_PHYS: AtomicUsize = AtomicUsize::new(0);
static UART_SIZE: AtomicUsize = AtomicUsize::new(0);

/// Why [`init`] found no console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleError {
    /// `/chosen` `stdout-path` is missing or names no node.
    NoStdoutPath,
    /// The node is not compatible with `arm,pl011`.
    NotPl011,
    /// The node's `reg` is missing, malformed, misaligned or too small.
    NoReg,
}

/// Finds the console UART in the boot device tree and starts using it. It
/// takes a [`BootFdt`] because the UART base becomes raw MMIO writes: a
/// made-up device tree could aim them at any memory.
pub fn init(fdt: &BootFdt) -> Result<(), ConsoleError> {
    let node = fdt.chosen_stdout().ok_or(ConsoleError::NoStdoutPath)?;
    if !node.is_compatible("arm,pl011") {
        return Err(ConsoleError::NotPl011);
    }
    let (base, size) = node.reg().ok().and_then(|mut r| r.next()).ok_or(ConsoleError::NoReg)?;
    let base = usize::try_from(base).map_err(|_| ConsoleError::NoReg)?;
    let size = usize::try_from(size).map_err(|_| ConsoleError::NoReg)?;
    if base == 0 || !base.is_multiple_of(4) || size < pl011::REGS_SIZE || base.checked_add(size).is_none() {
        return Err(ConsoleError::NoReg);
    }
    UART_SIZE.store(size, Relaxed);
    UART_PHYS.store(base, Relaxed);
    UART_BASE.store(base, Relaxed);
    Ok(())
}

/// From now on the console writes through `va`, where `paging_init` has
/// just mapped the UART. Called right after the MMU comes on, before
/// anything prints.
pub(crate) fn remap(va: VirtAddr) {
    UART_BASE.store(va.as_u64() as usize, Relaxed);
}

/// Aims the console at `base` without any check, so a test can make the
/// next console write fault.
#[cfg(feature = "test-hooks")]
pub(crate) fn set_base_unchecked(base: usize) {
    UART_BASE.store(base, Relaxed);
}

/// The console UART's physical MMIO window as `(base, size)`, once [`init`]
/// succeeded.
pub fn mmio_range() -> Option<(usize, usize)> {
    match UART_PHYS.load(Relaxed) {
        0 => None,
        base => Some((base, UART_SIZE.load(Relaxed))),
    }
}

/// Writes `s` to the console without any formatting machinery. Drops it if
/// there is no console yet.
pub fn write_str(s: &str) {
    write_bytes(s.as_bytes())
}

/// Writes `bytes` to the console as they are, with the same `\n` → `\r\n`
/// rule as [`write_str`] (for `write` from user programs, which need not be
/// UTF-8). Drops them if there is no console yet.
pub fn write_bytes(bytes: &[u8]) {
    let base = UART_BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    for &byte in bytes {
        if byte == b'\n' {
            pl011::putc(base, b'\r');
        }
        pl011::putc(base, byte);
    }
}

/// The console as a `core::fmt::Write` sink, for `write!`-style output.
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_str(s);
        Ok(())
    }
}
