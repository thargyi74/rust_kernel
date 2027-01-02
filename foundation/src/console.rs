// SPDX-License-Identifier: GPL-2.0-only
//! The boot console. Like Linux's `uart_console_write`
//! (`drivers/tty/serial/serial_core.c`), every `\n` is sent as `\r\n` so a
//! serial terminal returns to column 0.
//!
//! The serial port is in `arch/<arch>/uart.rs`. Until [`init`] finds it,
//! output is dropped. Once `paging_init` has loaded the kernel's tables, the
//! console writes through the port's `ioremap` address, if it has one
//! ([`remap`]).
//!
//! One message at a time: with several CPUs, each message waits for its
//! [`Turn`], so that no two of them mix. The turn is taken inside every other
//! lock, and what a message prints may take no lock itself.
//!
//! Input starts with [`init_rx`]. The UART's interrupt moves the bytes into
//! a ring ([`rx_interrupt`]), and one thread takes them out ([`read_bytes`]),
//! as Linux's `tty_buffer` stands between `pl011_int` and the line
//! discipline.

use crate::arch::{self, uart};
use crate::irq::{irqs_disabled, local_irq_restore, local_irq_save};
use crate::mm::MmuOn;
use crate::smp::{has_panic_claim, panic_on_other_cpu, stop_this_cpu, this_cpu};
use crate::platform::Platform;
use core::fmt;
use core::hint::spin_loop;
use core::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use klib::mm::addr::VirtAddr;

pub use crate::arch::uart::ConsoleError;

/// Where the serial port is, for the functions of `arch::uart`: its address,
/// or its I/O port on a PC. 0 means no console yet. Only plain
/// loads and stores: this runs with the MMU off, where read-modify-write
/// atomics are unreliable on real hardware.
static UART_BASE: AtomicUsize = AtomicUsize::new(0);

/// How many bytes the receive ring holds; a power of two, so that the
/// counters may wrap.
const RX_SIZE: usize = 1024;
/// The receive ring. The byte with number `n` is at `n % RX_SIZE`; the bytes
/// from number `RX_TAIL` up to `RX_HEAD` are in it.
static RX: [AtomicU8; RX_SIZE] = [const { AtomicU8::new(0) }; RX_SIZE];
/// How many bytes have come in. One writer, [`receive`], which runs with
/// interrupts masked. Plain loads and stores, as everywhere here.
static RX_HEAD: AtomicU32 = AtomicU32::new(0);
/// How many bytes have been taken out. One writer, [`read_bytes`].
static RX_TAIL: AtomicU32 = AtomicU32::new(0);
/// The ring was full, so the receive interrupts are held back and the bytes
/// wait in the UART. Written with interrupts masked.
static RX_PAUSED: AtomicBool = AtomicBool::new(false);

/// The CPU whose message is being written, plus one; 0 while there is none.
static OWNER: AtomicU32 = AtomicU32::new(0);
/// The CPU that reports a fatal error has waited once in vain. It does not
/// wait again. Only that CPU uses this.
static EMERGENCY: AtomicBool = AtomicBool::new(false);

/// The right to write one message (Linux `console_lock`, and
/// `console_trylock_spinning` for the panic). It ends when this is dropped.
struct Turn {
    /// Whether this has set [`OWNER`], and so must clear it.
    owned: bool,
}

impl Turn {
    /// Waits until no other CPU writes.
    ///
    /// It takes nothing, and gives nothing back, in three cases:
    /// - The MMU is off. Then only the boot CPU runs, and a
    ///   compare-and-exchange is unreliable on the Device memory it sees.
    /// - This CPU is in the middle of a message already: an interrupt, a
    ///   fault or a panic has come in between, or this is a part of it.
    /// - This CPU reports a fatal error, and the turn has not come in 100 ms:
    ///   the other CPU may have stopped inside its message. The report goes
    ///   out all the same, on a new line. The other one keeps its turn;
    ///   nobody takes it away.
    ///
    /// While another CPU reports a fatal error, no new message begins, but for
    /// one of a CPU that has looked just before. This CPU is stopped here: by
    /// the interrupt, or by itself if it has interrupts masked.
    fn wait() -> Turn {
        if !arch::atomics_ready() {
            return Turn { owned: false };
        }
        let me = this_cpu() as u32 + 1;
        let mut since = None;
        loop {
            if OWNER.load(Relaxed) == me {
                return Turn { owned: false };
            }
            if panic_on_other_cpu() {
                if irqs_disabled() {
                    stop_this_cpu();
                }
            } else if OWNER.compare_exchange(0, me, Acquire, Relaxed).is_ok() {
                // Acquire and Release: one message's writes to the UART come
                // after the last one's.
                return Turn { owned: true };
            } else if has_panic_claim() {
                let now = arch::read_counter();
                let start = *since.get_or_insert(now);
                if EMERGENCY.load(Relaxed) {
                    return Turn { owned: false };
                }
                if now.wrapping_sub(start) >= arch::counter_rate() / 10 {
                    EMERGENCY.store(true, Relaxed);
                    end_line();
                    return Turn { owned: false };
                }
            }
            spin_loop();
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.owned {
            OWNER.store(0, Release);
        }
    }
}

/// For the report of a fatal error, after the other CPUs were stopped: if one
/// of them was in the middle of a message, its turn never ends. The report
/// does not wait for it any more, and goes on with a new line. Does nothing on
/// a CPU that does not report a fatal error.
pub fn end_message_of_stopped_cpu() {
    // Acquire: what the stopped CPU wrote to the UART comes first.
    let owner = OWNER.load(Acquire);
    if has_panic_claim() && owner != 0 && owner != this_cpu() as u32 + 1 {
        EMERGENCY.store(true, Relaxed);
        end_line();
    }
}

/// Ends the line that another CPU has left open. Only for the report of a
/// fatal error, which does not wait for a turn any more.
fn end_line() {
    let base = UART_BASE.load(Relaxed);
    if base != 0 {
        uart::putc(base, b'\r');
        uart::putc(base, b'\n');
    }
}

/// Finds the console's serial port and starts using it. It takes the
/// [`Platform`] because what it finds becomes raw device writes: made-up
/// facts could aim them at any memory.
pub fn init(platform: &Platform) -> Result<(), ConsoleError> {
    UART_BASE.store(uart::probe(platform)?, Relaxed);
    Ok(())
}

/// Whether [`init`] has found the console.
pub(crate) fn is_up() -> bool {
    UART_BASE.load(Relaxed) != 0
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

/// Why [`init_rx`] could not turn the input on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxError {
    /// [`init`] has not found a console.
    NoConsole,
    /// The serial port has no interrupt.
    NoInterrupt,
}

/// Turns on the console's input, and returns the number of its interrupt. The
/// caller installs a handler for it that calls [`rx_interrupt`]. `_mmu` shows
/// that the UART is mapped.
pub fn init_rx(platform: &Platform, _mmu: &MmuOn) -> Result<u32, RxError> {
    let base = UART_BASE.load(Relaxed);
    if base == 0 {
        return Err(RxError::NoConsole);
    }
    let irq = uart::rx_irq(platform).ok_or(RxError::NoInterrupt)?;
    uart::enable_rx(base);
    Ok(irq)
}

/// The UART's interrupt (`pl011_int`, `amba-pl011.c:1667-1705`): moves what
/// has come in to the ring. Returns whether there are new bytes for
/// [`read_bytes`].
pub fn rx_interrupt() -> bool {
    let base = UART_BASE.load(Relaxed);
    base != 0 && uart::ack_rx(base) && receive(base)
}

/// Moves bytes from the UART to the ring until the UART has no more
/// (`pl011_fifo_to_tty`, `amba-pl011.c:377-424`), or the ring is full: then
/// the rest waits in the UART, and its interrupts are held back until
/// [`read_bytes`] has made room (Linux throttles the port:
/// `tty_throttle_safe`). A sender that does not wait then loses bytes in the
/// UART. Runs with interrupts masked. Returns whether it moved any.
fn receive(base: usize) -> bool {
    let mut any = false;
    loop {
        let head = RX_HEAD.load(Relaxed);
        if head.wrapping_sub(RX_TAIL.load(Acquire)) as usize >= RX_SIZE {
            RX_PAUSED.store(true, Relaxed);
            uart::set_rx_interrupts(base, false);
            return any;
        }
        if !uart::rx_ready(base) {
            break;
        }
        if let Some(byte) = uart::take(base) {
            RX[head as usize % RX_SIZE].store(byte, Relaxed);
            RX_HEAD.store(head.wrapping_add(1), Release);
            any = true;
        }
    }
    if RX_PAUSED.load(Relaxed) {
        RX_PAUSED.store(false, Relaxed);
        uart::set_rx_interrupts(base, true);
    }
    any
}

/// Takes the oldest bytes out of the receive ring, as many as fit into
/// `buf`; returns how many. Only one thread may call it. After a 0 the next
/// byte raises the interrupt.
///
/// # Panics
///
/// On another CPU than the boot CPU, which takes the UART's interrupt: the
/// ring and its pause need a writer and a reader that never run at once.
pub fn read_bytes(buf: &mut [u8]) -> usize {
    assert_eq!(this_cpu(), 0, "console::read_bytes on the wrong CPU");
    let tail = RX_TAIL.load(Relaxed);
    let there = RX_HEAD.load(Acquire).wrapping_sub(tail) as usize;
    let n = there.min(buf.len());
    for (i, byte) in buf[..n].iter_mut().enumerate() {
        *byte = RX[tail.wrapping_add(i as u32) as usize % RX_SIZE].load(Relaxed);
    }
    RX_TAIL.store(tail.wrapping_add(n as u32), Release);
    if n > 0 && RX_PAUSED.load(Relaxed) {
        let flags = local_irq_save();
        receive(UART_BASE.load(Relaxed));
        local_irq_restore(flags);
    }
    n
}

/// Writes `s` to the console without any formatting machinery. Drops it if
/// there is no console yet.
pub fn write_str(s: &str) {
    write_bytes(s.as_bytes())
}

/// Writes `bytes` to the console as they are, with the same `\n` → `\r\n`
/// rule as [`write_str`] (for `write` from user programs, which need not be
/// UTF-8), as one message. Drops them if there is no console yet.
pub fn write_bytes(bytes: &[u8]) {
    let base = UART_BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let _turn = Turn::wait();
    for &byte in bytes {
        if byte == b'\n' {
            uart::putc(base, b'\r');
        }
        uart::putc(base, byte);
    }
}

/// The console as a `core::fmt::Write` sink, for `write!`-style output. Each
/// `write!` is one message, whatever is in it.
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_str(s);
        Ok(())
    }

    fn write_fmt(&mut self, args: fmt::Arguments<'_>) -> fmt::Result {
        // The pieces go through `write_str`, inside this turn.
        let _turn = Turn::wait();
        fmt::write(self, args)
    }
}
