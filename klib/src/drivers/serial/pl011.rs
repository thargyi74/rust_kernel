// SPDX-License-Identifier: GPL-2.0-only
//! ARM PL011 UART facts: its register map, and which interrupt it raises.
//! Linux counterpart: `include/linux/amba/serial.h` and
//! `drivers/tty/serial/amba-pl011.c`.

use crate::drivers::irqchip::gic::dt_hwirq;
use crate::fdt::Node;

// Registers (`serial.h:25-48`).
/// Data: a read takes a byte out of the receive FIFO, a write sends one.
pub const UART01X_DR: usize = 0x00;
/// Flags.
pub const UART01X_FR: usize = 0x18;
/// Line control.
pub const UART011_LCRH: usize = 0x2c;
/// Control.
pub const UART011_CR: usize = 0x30;
/// Interrupt mask: a 1 lets the interrupt through.
pub const UART011_IMSC: usize = 0x38;
/// Masked interrupt status.
pub const UART011_MIS: usize = 0x40;
/// Interrupt clear.
pub const UART011_ICR: usize = 0x44;

/// Bytes of registers the driver touches: up to the end of ICR.
pub const REGS_SIZE: usize = UART011_ICR + 4;

// Error bits that a read of DR gives with a byte (`serial.h:78-81`). The
// overrun bit, 11, is not here: it says that bytes before this one were
// lost, and this one is good.
/// The line was held low: a break.
pub const UART011_DR_BE: u32 = 1 << 10;
/// Parity error.
pub const UART011_DR_PE: u32 = 1 << 9;
/// Framing error.
pub const UART011_DR_FE: u32 = 1 << 8;

// Flags (`serial.h:91-93`).
/// The transmit FIFO is full.
pub const UART01X_FR_TXFF: u32 = 1 << 5;
/// The receive FIFO is empty.
pub const UART01X_FR_RXFE: u32 = 1 << 4;
/// The UART is still sending.
pub const UART01X_FR_BUSY: u32 = 1 << 3;

/// LCRH: use the FIFOs (`serial.h:131`).
pub const UART01X_LCRH_FEN: u32 = 1 << 4;

// CR (`serial.h:112-124`).
pub const UART011_CR_RTS: u32 = 1 << 11;
pub const UART011_CR_DTR: u32 = 1 << 10;
/// Receive.
pub const UART011_CR_RXE: u32 = 1 << 9;
/// Transmit.
pub const UART011_CR_TXE: u32 = 1 << 8;
/// The UART is on.
pub const UART01X_CR_UARTEN: u32 = 1 << 0;

// The two receive interrupts, the same bits in IMSC, MIS and ICR
// (`serial.h:179-205`).
/// Bytes wait in a FIFO that is not full, and no more have come for a while.
pub const UART011_RTIM: u32 = 1 << 6;
/// The FIFO is filled to its trigger level.
pub const UART011_RXIM: u32 = 1 << 4;

/// The INTID of the UART's interrupt: the first entry of `node`'s
/// `interrupts`, which has the GIC's three cells.
pub fn uart_intid(node: &Node<'_>) -> Option<u32> {
    let cells = node.property("interrupts")?.as_chunks::<4>().0;
    let &[kind, number, flags] = cells.first_chunk::<3>()?;
    dt_hwirq([kind, number, flags].map(u32::from_be_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::Fdt;
    use crate::fdt::testing::Builder;

    const QEMU: &[u8] = include_bytes!("../../../testdata/qemu-virt-512m.dtb");

    #[test]
    fn uart_intid_from_qemus_tree() {
        let fdt = Fdt::new(QEMU).unwrap();
        // SPI 1.
        assert_eq!(uart_intid(&fdt.chosen_stdout().unwrap()), Some(33));
    }

    #[test]
    fn bad_interrupts_give_none() {
        let intid = |cells: Option<&[u32]>| {
            let mut b = Builder::new();
            b.begin("").begin("uart");
            if let Some(cells) = cells {
                b.prop_u32("interrupts", cells);
            }
            b.end().end();
            let blob = b.finish();
            uart_intid(&Fdt::new(&blob).unwrap().find_node("/uart").unwrap())
        };
        assert_eq!(intid(Some(&[0, 5, 4])), Some(37));
        // Only the first entry counts.
        assert_eq!(intid(Some(&[0, 5, 4, 0, 6, 4])), Some(37));
        assert_eq!(intid(Some(&[0, 5])), None);
        assert_eq!(intid(Some(&[7, 5, 4])), None);
        assert_eq!(intid(None), None);
    }
}
