// SPDX-License-Identifier: GPL-2.0-only
//! What the rest of the kernel needs from x86-64 and what is not there yet. The
//! kernel for this CPU grows task by task (the plan of M8,
//! `docs/superpowers/plans/2027-01-02-m8-x86-64.md`). Each item here says which
//! task brings it, and that task takes it out of this file. After the last one
//! the file is gone. Linux counterpart: none.
//!
//! Most of them panic. Those that a boot needs before the first panic do
//! nothing, or have a simple answer.

use super::cpu::rdtsc;
use super::entry::PtRegs;
use crate::task::{BadFrame, HandlerEntry, SavedState};
use crate::user::FaultReport;
use core::fmt;
use klib::arch::native::fp::FpState;

/// Interrupts: Task 9.
pub(crate) mod irqchip {
    use crate::irq::IrqError;
    use crate::platform::Platform;
    use crate::smp::Ipi;

    /// What can be wrong with the interrupt controller.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ControllerError {}

    /// The vectors from 32 on; the first 32 are the CPU's exceptions.
    pub const NR_IRQS: u32 = 224;
    pub const TEST_IRQS: [u32; 2] = [0x48 - 32, 0x49 - 32];
    pub const TEST_IRQ_NAME: &str = "vector 0x48";

    /// Finds nothing yet. The boot needs the answer before its page tables.
    pub(crate) fn probe(_platform: &Platform) -> Result<(), IrqError> {
        Ok(())
    }

    pub(crate) fn init() -> Result<(), IrqError> {
        panic!("x86-64: the interrupt controller comes with Task 9")
    }

    pub(crate) fn init_secondary() {
        panic!("x86-64: the interrupt controller comes with Task 9")
    }

    pub(crate) fn enable(_irq: u32) -> Result<(), IrqError> {
        panic!("x86-64: the interrupt controller comes with Task 9")
    }

    pub(crate) fn raise_self(_irq: u32) -> Result<(), IrqError> {
        panic!("x86-64: the interrupt controller comes with Task 9")
    }

    pub(crate) fn handle(_f: &mut dyn FnMut(u32)) {
        panic!("x86-64: the interrupt controller comes with Task 9")
    }

    /// Linux's vectors (`arch/x86/include/asm/irq_vectors.h:36-100`).
    pub(crate) const fn ipi_irq(ipi: Ipi) -> u32 {
        match ipi {
            Ipi::Reschedule => 0xfd - 32,
            Ipi::Stop => 0xf8 - 32,
        }
    }

    pub(crate) fn send_ipi(_cpu: usize, _ipi: Ipi) {
        panic!("x86-64: an interrupt to another CPU comes with Task 19")
    }
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn call_on_irq_stack(_arg: u64, _f: extern "C" fn(u64), _stack_top: u64) {
    panic!("x86-64: the IRQ stack comes with Task 9")
}

/// The timer: Task 10.
pub(crate) mod timer {
    use crate::platform::Platform;
    use core::fmt;

    /// What can be wrong with the timer.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TimerError {}

    pub const NAME: &str = "tsc";

    pub(crate) fn init(_platform: &Platform) -> Result<u32, TimerError> {
        panic!("x86-64: the timer comes with Task 10")
    }

    pub(crate) fn describe(_out: &mut dyn FnMut(fmt::Arguments<'_>)) {
        panic!("x86-64: the timer comes with Task 10")
    }

    pub(crate) fn init_secondary() {
        panic!("x86-64: the timer comes with Task 10")
    }

    pub(crate) fn mask() {
        panic!("x86-64: the timer comes with Task 10")
    }

    pub(crate) fn set_next_event(_deadline: u64) {
        panic!("x86-64: the timer comes with Task 10")
    }

    pub(crate) fn ack() -> bool {
        panic!("x86-64: the timer comes with Task 10")
    }
}

/// The time-stamp counter. The report of a panic uses it, so it must work from
/// the start.
pub(crate) fn read_counter() -> u64 {
    rdtsc()
}

/// Ticks in a second. Nobody has measured it yet; that comes with Task 10. The
/// report of a panic needs only a rough number.
pub(crate) fn counter_rate() -> u64 {
    1_000_000_000
}

/// The clock chip: Task 10.
pub(crate) mod rtc {
    use crate::platform::Platform;

    /// Finds nothing yet.
    pub(crate) fn probe(_platform: &Platform) {}

    pub(crate) fn read_time() -> Option<u32> {
        panic!("x86-64: the clock chip comes with Task 10")
    }
}

/// What a thread that does not run has saved: Task 11.
pub(crate) struct CpuContext;

impl CpuContext {
    pub(crate) const fn zero() -> Self {
        CpuContext
    }
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn cpu_switch_to(_prev: *mut CpuContext, _next: *const CpuContext) {
    panic!("x86-64: the task switch comes with Task 11")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn kernel_thread_context(
    _top: u64,
    _entry: extern "C" fn(usize, usize),
    _f: usize,
    _arg: usize,
) -> CpuContext {
    panic!("x86-64: the task switch comes with Task 11")
}

pub(crate) fn read_user_tls() -> u64 {
    panic!("x86-64: the task switch comes with Task 11")
}

pub(crate) fn write_user_tls(_v: u64) {
    panic!("x86-64: the task switch comes with Task 11")
}

pub(crate) fn tls_thread_switch(_next: u64) -> u64 {
    panic!("x86-64: the task switch comes with Task 11")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn fpsimd_load_state(_state: *const FpState) {
    panic!("x86-64: the FP state comes with Task 11")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn fpsimd_save_state(_state: *mut FpState) {
    panic!("x86-64: the FP state comes with Task 11")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn copy_from_user(_to: *mut u8, _from: u64, _n: u64) -> u64 {
    panic!("x86-64: copying from user memory comes with Task 13")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn copy_to_user(_to: u64, _from: *const u8, _n: u64) -> u64 {
    panic!("x86-64: copying to user memory comes with Task 13")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn fork_thread_context(_top: u64, _parent: *const PtRegs, _newsp: Option<u64>) -> CpuContext {
    panic!("x86-64: user mode comes with Task 13")
}

pub(crate) fn task_pt_regs(_top: u64) -> *mut PtRegs {
    panic!("x86-64: user mode comes with Task 13")
}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn start_thread(_frame: *mut PtRegs, _pc: u64, _sp: u64) {
    panic!("x86-64: user mode comes with Task 13")
}

/// What x86-64 knows about a fault of a program: Task 13.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FaultDetail;

impl fmt::Display for FaultDetail {
    fn fmt(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        panic!("x86-64: user mode comes with Task 13")
    }
}

pub(crate) fn show_user_fault(_f: &mut fmt::Formatter<'_>, _r: &FaultReport<'_>) -> fmt::Result {
    panic!("x86-64: user mode comes with Task 13")
}

/// The registers of a program: Task 13, and for signals Task 15.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserRegs;

impl PtRegs {
    pub(crate) fn user_regs(&self) -> UserRegs {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub(crate) fn set_user_regs(&mut self, _r: &UserRegs) {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub(crate) fn interrupted_syscall(&self) -> Option<u64> {
        panic!("x86-64: a signal handler comes with Task 15")
    }
}

impl UserRegs {
    pub fn pc(&self) -> u64 {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub fn sp(&self) -> u64 {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub fn return_value(&self) -> u64 {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub fn set_return_value(&mut self, _v: u64) {
        panic!("x86-64: user mode comes with Task 13")
    }

    pub fn restart_syscall(&mut self, _first: u64) {
        panic!("x86-64: a signal handler comes with Task 15")
    }

    pub fn restart_with(&mut self, _first: u64, _nr: u64) {
        panic!("x86-64: a signal handler comes with Task 15")
    }

    pub fn enter_handler(&mut self, _h: &HandlerEntry<'_>) -> Result<(), BadFrame> {
        panic!("x86-64: a signal handler comes with Task 15")
    }

    pub fn leave_handler(&self) -> Result<SavedState, BadFrame> {
        panic!("x86-64: a signal handler comes with Task 15")
    }
}

/// Why a CPU could not be started: Task 19.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {}

/// # Safety
///
/// As for ARM64's.
pub(crate) unsafe fn start_secondary(
    _cpu: usize,
    _hwid: u64,
    _stack_top: u64,
    _entry: fn() -> !,
) -> Result<(), StartError> {
    panic!("x86-64: a second CPU comes with Task 19")
}
