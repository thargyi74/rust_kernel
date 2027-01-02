// SPDX-License-Identifier: GPL-2.0-only
//! The serial chip of PCs and of many other machines, the 16550. Linux
//! counterpart: `drivers/tty/serial/8250/8250_early.c`; the register numbers
//! are in `include/uapi/linux/serial_reg.h`.
//!
//! How the registers are reached is the architecture's business: I/O ports on
//! a PC, memory elsewhere.
// ARM64's QEMU machine has another chip, a PL011.
#![allow(dead_code)]

/// The chip's eight registers.
pub(crate) trait Registers {
    fn read(&self, register: u16) -> u8;
    fn write(&self, register: u16, v: u8);
}

const TX: u16 = 0;
/// With `LCR_DLAB` set, registers 0 and 1 are the speed's divisor.
const DLL: u16 = 0;
const DLM: u16 = 1;
const IER: u16 = 1;
const FCR: u16 = 2;
const LCR: u16 = 3;
const MCR: u16 = 4;
const LSR: u16 = 5;

/// Turns the FIFOs on and empties them (`serial_reg.h:55-57`).
const FCR_ON: u8 = 0x01 | 0x02 | 0x04;
const LCR_8_BITS: u8 = 0x03;
const LCR_DLAB: u8 = 0x80;
/// "Ready" and "may send" for the other side (`serial_reg.h:136-137`).
const MCR_DTR_RTS: u8 = 0x01 | 0x02;
/// There is room for a byte (`serial_reg.h:142`).
const LSR_THRE: u8 = 0x20;

/// The divisor for 115,200 baud, the highest speed.
const DIVISOR: u16 = 1;

/// How often [`put`] looks for room. At 115,200 baud a byte takes 87 µs, and a
/// look takes about 1 µs.
const TRIES: u32 = 100_000;

/// 115,200 baud, 8 bits, no parity, one stop bit, no interrupts (`init_port`,
/// `8250_early.c:131`).
pub(crate) fn init(chip: &impl Registers) {
    chip.write(LCR, LCR_8_BITS);
    chip.write(IER, 0);
    chip.write(FCR, FCR_ON);
    chip.write(MCR, MCR_DTR_RTS);
    chip.write(LCR, LCR_8_BITS | LCR_DLAB);
    let [low, high] = DIVISOR.to_le_bytes();
    chip.write(DLL, low);
    chip.write(DLM, high);
    chip.write(LCR, LCR_8_BITS);
}

/// Sends one byte, when there is room for it. A chip that is missing or stuck
/// must not stop the kernel, so after [`TRIES`] looks the byte goes out anyway
/// (Linux waits at most 10 ms: `wait_for_lsr`, `8250_port.c:1999`).
pub(crate) fn put(chip: &impl Registers, byte: u8) {
    for _ in 0..TRIES {
        if chip.read(LSR) & LSR_THRE != 0 {
            break;
        }
        core::hint::spin_loop();
    }
    chip.write(TX, byte);
}
