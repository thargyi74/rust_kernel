// SPDX-License-Identifier: GPL-2.0-only
//! The PC's first serial port, `COM1`, as the console. Linux counterpart:
//! `arch/x86/kernel/early_printk.c`.

use super::cpu::{inb, outb};
#[cfg(feature = "test-hooks")]
use super::testing::broken_console as no_port;
use crate::drivers::ns16550::{Registers, init, put};
use crate::platform::Platform;

/// The I/O port where the chip's registers start (`early_printk.c:81`).
pub(super) const COM1: u16 = 0x3f8;

/// Every PC has the port, or has nothing there, which does no harm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleError {}

/// A serial chip whose registers are I/O ports.
struct Ports {
    base: u16,
}

impl Registers for Ports {
    fn read(&self, register: u16) -> u8 {
        // SAFETY: only `ports` makes a `Ports`, and only for COM1, which
        // has 8 registers. Reading one cannot harm the kernel: the chip does
        // not write to memory.
        unsafe { inb(self.base + (register & 7)) }
    }

    fn write(&self, register: u16, v: u8) {
        // SAFETY: as in `read`.
        unsafe { outb(self.base + (register & 7), v) }
    }
}

/// The chip behind the console's `base`, or `None` if that is not COM1.
fn ports(base: usize) -> Option<Ports> {
    (base == usize::from(COM1)).then_some(Ports { base: COM1 })
}

/// Sets the port up: 115,200 baud, 8 bits. Returns its first I/O port.
pub(crate) fn probe(_platform: &Platform) -> Result<usize, ConsoleError> {
    init(&Ports { base: COM1 });
    Ok(usize::from(COM1))
}

/// Writes one byte. `base` is from [`probe`].
pub(crate) fn putc(base: usize, byte: u8) {
    match ports(base) {
        Some(port) => put(&port, byte),
        None => no_port(base),
    }
}

/// The console is broken. Only the scenario `nested-fault` does that.
#[cfg(not(feature = "test-hooks"))]
fn no_port(_base: usize) {}

/// The interrupt that says that a key has arrived.
pub(crate) fn rx_irq(_platform: &Platform) -> Option<u32> {
    panic!("x86-64: serial input comes with Task 11")
}

pub(crate) fn enable_rx(_base: usize) {
    panic!("x86-64: serial input comes with Task 11")
}

pub(crate) fn set_rx_interrupts(_base: usize, _on: bool) {
    panic!("x86-64: serial input comes with Task 11")
}

pub(crate) fn ack_rx(_base: usize) -> bool {
    panic!("x86-64: serial input comes with Task 11")
}

pub(crate) fn rx_ready(_base: usize) -> bool {
    panic!("x86-64: serial input comes with Task 11")
}

pub(crate) fn take(_base: usize) -> Option<u8> {
    panic!("x86-64: serial input comes with Task 11")
}
