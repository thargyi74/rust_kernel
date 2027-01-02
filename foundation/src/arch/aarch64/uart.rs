// SPDX-License-Identifier: GPL-2.0-only
//! The console's serial port on an ARM64 machine: a PL011. Linux counterpart:
//! `drivers/tty/serial/amba-pl011.c` (`pl011_console_putchar`,
//! `pl011_startup`, `pl011_fifo_to_tty`). The register map is in
//! `klib::drivers::serial::pl011`.
//!
//! The UART is the device-tree node named by `/chosen` `stdout-path`, as in
//! Linux's `of_console_check` / earlycon `stdout-path` handling.
//!
//! In every function here `base` comes from `console`, which got it from
//! [`probe`]. `probe` took it from the boot device tree (through a
//! `Platform`), from a node compatible with `arm,pl011`, and checked that it is
//! 4-byte aligned and its `reg` covers [`REGS_SIZE`] bytes; or it is where
//! `paging_init` mapped that UART.

use crate::platform::Platform;
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use klib::drivers::serial::pl011::{
    REGS_SIZE, UART01X_CR_UARTEN, UART01X_DR, UART01X_FR, UART01X_FR_BUSY, UART01X_FR_RXFE, UART01X_FR_TXFF, UART01X_LCRH_FEN,
    UART011_CR, UART011_CR_DTR, UART011_CR_RTS, UART011_CR_RXE, UART011_CR_TXE, UART011_DR_BE, UART011_DR_FE,
    UART011_DR_PE, UART011_ICR, UART011_IMSC, UART011_LCRH, UART011_MIS, UART011_RTIM, UART011_RXIM, uart_intid,
};
use klib::mm::addr::{PhysAddr, PhysRange};

/// The UART's physical base and the size of its `reg` window, from the
/// device tree; 0 before [`probe`]. Plain loads and stores: this runs with the
/// MMU off.
static PHYS: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);

/// The two receive interrupts.
const RX_INTERRUPTS: u32 = UART011_RXIM | UART011_RTIM;

/// Why [`probe`] found no console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleError {
    /// `/chosen` `stdout-path` is missing or names no node.
    NoStdoutPath,
    /// The node is not compatible with `arm,pl011`.
    NotPl011,
    /// The node's `reg` is missing, malformed, misaligned or too small.
    NoReg,
}

/// Finds the console UART in the boot device tree. Returns the `base` for the
/// other functions. It takes the [`Platform`] because the base becomes raw MMIO
/// writes: a made-up device tree could aim them at any memory.
pub(crate) fn probe(platform: &Platform) -> Result<usize, ConsoleError> {
    let node = platform.fdt().chosen_stdout().ok_or(ConsoleError::NoStdoutPath)?;
    if !node.is_compatible("arm,pl011") {
        return Err(ConsoleError::NotPl011);
    }
    let (base, size) = node.reg().ok().and_then(|mut r| r.next()).ok_or(ConsoleError::NoReg)?;
    let base = usize::try_from(base).map_err(|_| ConsoleError::NoReg)?;
    let size = usize::try_from(size).map_err(|_| ConsoleError::NoReg)?;
    if base == 0 || !base.is_multiple_of(4) || size < REGS_SIZE || base.checked_add(size).is_none() {
        return Err(ConsoleError::NoReg);
    }
    SIZE.store(size, Relaxed);
    PHYS.store(base, Relaxed);
    Ok(base)
}

/// The UART's physical MMIO window, once [`probe`] succeeded.
pub(crate) fn mmio_range() -> Option<PhysRange> {
    match PHYS.load(Relaxed) {
        0 => None,
        base => PhysRange::new(PhysAddr::new(base as u64), SIZE.load(Relaxed) as u64),
    }
}

/// The INTID of the UART's interrupt, or `None` if its node names none.
pub(crate) fn rx_irq(platform: &Platform) -> Option<u32> {
    uart_intid(&platform.fdt().chosen_stdout()?)
}

/// The register at `base + off`, after checking that `off` is one of the
/// UART's.
fn reg(base: usize, off: usize) -> *mut u32 {
    assert!(off.is_multiple_of(4) && off < REGS_SIZE, "PL011 register offset {off:#x} out of range");
    (base + off) as *mut u32
}

fn read(base: usize, off: usize) -> u32 {
    // SAFETY: the bootloader's device tree says a PL011 is at `base`, with
    // at least REGS_SIZE bytes of registers (see the module's comment), and
    // `reg` checked `off`. The registers are 32-bit device registers, read
    // with an aligned volatile load. A read of DR takes a byte out of the
    // FIFO, which touches no memory.
    unsafe { reg(base, off).read_volatile() }
}

fn write(base: usize, off: usize, value: u32) {
    // SAFETY: as in `read`; nothing else in the kernel owns this UART, and no
    // register makes it touch memory (its DMA is never turned on).
    unsafe { reg(base, off).write_volatile(value) }
}

/// Sends one byte, waiting while the transmit FIFO is full.
pub(crate) fn putc(base: usize, byte: u8) {
    while read(base, UART01X_FR) & UART01X_FR_TXFF != 0 {
        core::hint::spin_loop();
    }
    write(base, UART01X_DR, u32::from(byte));
}

/// Turns on the FIFOs, the receiver and its two interrupts (`pl011_startup`,
/// `amba-pl011.c:1970-2015`), with the speed and the byte format that the
/// firmware chose. What came in before is thrown away.
pub(crate) fn enable_rx(base: usize) {
    write(base, UART011_IMSC, 0);
    // LCRH may change only while the UART is off, and turning it off would
    // cut the byte that it sends.
    while read(base, UART01X_FR) & UART01X_FR_BUSY != 0 {
        core::hint::spin_loop();
    }
    let modem = read(base, UART011_CR) & (UART011_CR_RTS | UART011_CR_DTR);
    write(base, UART011_CR, 0);
    write(base, UART011_LCRH, read(base, UART011_LCRH) | UART01X_LCRH_FEN);
    write(base, UART011_CR, modem | UART01X_CR_UARTEN | UART011_CR_TXE | UART011_CR_RXE);
    // First clear, then empty: a byte that comes after the last look at the
    // FIFO raises the interrupt again.
    write(base, UART011_ICR, RX_INTERRUPTS);
    while rx_ready(base) {
        take(base);
    }
    set_rx_interrupts(base, true);
}

/// Lets the receive interrupts through, or holds them back.
pub(crate) fn set_rx_interrupts(base: usize, on: bool) {
    write(base, UART011_IMSC, if on { RX_INTERRUPTS } else { 0 });
}

/// Clears the receive interrupts that are up; `false` if there is none. Then
/// the caller empties the FIFO, in this order for the reason in
/// [`enable_rx`].
pub(crate) fn ack_rx(base: usize) -> bool {
    let status = read(base, UART011_MIS) & RX_INTERRUPTS;
    write(base, UART011_ICR, status);
    status != 0
}

/// Whether the receive FIFO has a byte.
pub(crate) fn rx_ready(base: usize) -> bool {
    read(base, UART01X_FR) & UART01X_FR_RXFE == 0
}

/// Takes the next byte out of the receive FIFO, which must have one; `None`
/// if it came in wrong, or is a break.
pub(crate) fn take(base: usize) -> Option<u8> {
    let data = read(base, UART01X_DR);
    (data & (UART011_DR_BE | UART011_DR_PE | UART011_DR_FE) == 0).then_some(data as u8)
}
