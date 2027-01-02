// SPDX-License-Identifier: GPL-2.0-only
//! Interrupts: turning them on and off on this CPU, the handler table and
//! the IRQ stacks. Linux counterpart: `include/linux/irqflags.h`
//! (`local_irq_save` and friends), `init_IRQ` and `init_irq_stacks`
//! (`arch/arm64/kernel/irq.c`), and `request_irq`/`enable_irq`
//! (`kernel/irq/`). The interrupt controller is in `arch/<arch>/irqchip.rs`.

use crate::arch::{self, irqchip};
use crate::console::Console;
use crate::mm::MmuOn;
use crate::mm::kstack::KernelStack;
use crate::per_cpu;
use crate::smp::{self, PerCpu, this_cpu};
use crate::platform::Platform;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

pub use crate::arch::irqchip::{ControllerError, NR_IRQS, TEST_IRQ_NAME, TEST_IRQS};

/// The interrupt state that [`local_irq_save`] saved. It is neither `Clone`
/// nor `Copy`, so a saved state is restored at most once.
#[must_use = "a saved interrupt state must be given back to local_irq_restore"]
pub struct IrqFlags(u64);

/// Unmasks interrupts on this CPU (Linux: `local_irq_enable`).
pub fn local_irq_enable() {
    arch::local_irq_enable()
}

/// Masks interrupts on this CPU (Linux: `local_irq_disable`).
pub fn local_irq_disable() {
    arch::local_irq_disable()
}

/// Saves the interrupt state, then masks interrupts (Linux:
/// `local_irq_save`). Restoring the saved state, rather than enabling, keeps
/// nesting safe: inner code never turns interrupts on early.
pub fn local_irq_save() -> IrqFlags {
    IrqFlags(arch::local_irq_save())
}

/// Puts back the state from [`local_irq_save`] (Linux: `local_irq_restore`).
pub fn local_irq_restore(flags: IrqFlags) {
    arch::local_irq_restore(flags.0)
}

/// Whether interrupts are masked on this CPU (Linux: `irqs_disabled`).
pub fn irqs_disabled() -> bool {
    arch::irqs_disabled()
}

/// Sleeps until an interrupt arrives (`wfi` on ARM64). With interrupts masked, a
/// pending interrupt still wakes the CPU, but its handler does not run.
pub fn wait_for_interrupt() {
    arch::wait_for_interrupt()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrqError {
    /// The machine has no usable interrupt controller.
    NoController(ControllerError),
    /// The controller was not probed before `paging_init`, so it is not
    /// mapped, or it is not up yet.
    NotProbed,
    /// The interrupt has no handler slot, or is none that a CPU can send.
    BadIrq(u32),
    /// The interrupt already has a handler.
    Busy(u32),
    /// No kernel stack was left for the IRQ stack.
    NoIrqStack,
}

/// The handlers, as `fn()` addresses; 0 means none. Only
/// [`request_irq`] writes them.
static HANDLERS: [AtomicUsize; NR_IRQS as usize] = [const { AtomicUsize::new(0) }; NR_IRQS as usize];

/// Interrupts that each CPU took from user mode. One writer, that CPU's IRQ
/// path, which runs with interrupts masked: a load and a store.
static IRQS_FROM_USER: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// Whether the interrupt that each CPU handles came from user mode. Written as
/// [`IRQS_FROM_USER`].
static FROM_USER: PerCpu<AtomicBool> = per_cpu!(AtomicBool::new(false));

/// Each CPU's IRQ stack, bottom and top (Linux: the per-CPU
/// `irq_stack_ptr`), both 0 until [`make_irq_stack`]. Written once, before
/// that CPU can take interrupts, and read without a lock.
static IRQ_STACK_BOTTOM: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
static IRQ_STACK_TOP: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

/// Finds the interrupt controller and remembers where it is, for
/// `paging_init` to map. It takes the [`Platform`] because what it finds becomes
/// raw device accesses: made-up facts could aim them at any memory.
///
/// # Panics
///
/// After `paging_init`: then the controller would never be mapped.
pub fn probe(platform: &Platform) -> Result<(), IrqError> {
    irqchip::probe(platform)
}

/// Allocates the IRQ stack of `cpu` (Linux `init_irq_stacks`). It is never
/// freed, as in Linux.
pub(crate) fn make_irq_stack(cpu: usize) -> Result<(), IrqError> {
    let stack = KernelStack::new().ok_or(IrqError::NoIrqStack)?;
    IRQ_STACK_BOTTOM.of(cpu).store(stack.bottom(), Relaxed);
    IRQ_STACK_TOP.of(cpu).store(stack.top(), Relaxed);
    core::mem::forget(stack);
    Ok(())
}

/// Allocates the boot CPU's IRQ stack, then sets up the interrupt controller
/// and this CPU's part of it (Linux `init_IRQ`). The devices interrupt this
/// CPU. Every interrupt starts disabled, except those that CPUs send each
/// other.
pub fn init(_mmu: &MmuOn) -> Result<(), IrqError> {
    make_irq_stack(this_cpu())?;
    irqchip::init()?;
    smp::init_ipis()
}

/// Sets up the interrupts of another CPU than the boot CPU, on that CPU. They
/// start disabled, except those from other CPUs.
///
/// # Panics
///
/// Before [`init`].
pub(crate) fn init_secondary() {
    irqchip::init_secondary();
    smp::enable_ipis().unwrap_or_else(|e| panic!("irq::init_secondary: {e:?}"));
}

/// Installs `handler` for `irq`, on every CPU (Linux `request_irq`). Call
/// it before [`enable_irq`], and only on the boot CPU: with the interrupt
/// still off, a load and a store are enough.
///
/// The handler runs in interrupt context, with interrupts masked, on the
/// CPU's IRQ stack. It must not take a `SpinLock` (the code it interrupted
/// may hold it), allocate, unmask interrupts, or switch threads
/// (`schedule()`, `task::switch_to`; `switch_to` panics there).
pub fn request_irq(irq: u32, handler: fn()) -> Result<(), IrqError> {
    let slot = HANDLERS.get(irq as usize).ok_or(IrqError::BadIrq(irq))?;
    if slot.load(Relaxed) != 0 {
        return Err(IrqError::Busy(irq));
    }
    slot.store(handler as usize, Relaxed);
    Ok(())
}

/// Lets `irq` through (Linux `enable_irq`). An interrupt that each CPU has
/// for itself (the timer's, say), only on this CPU.
pub fn enable_irq(irq: u32) -> Result<(), IrqError> {
    if irq >= NR_IRQS {
        return Err(IrqError::BadIrq(irq));
    }
    irqchip::enable(irq)
}

/// Sends the interrupt `irq` to this CPU, for the tests: one of
/// [`TEST_IRQS`].
pub fn raise_self(irq: u32) -> Result<(), IrqError> {
    irqchip::raise_self(irq)
}

/// How many interrupts were taken from user mode, on all CPUs.
pub fn irqs_from_user() -> u64 {
    IRQS_FROM_USER.iter().map(|n| n.load(Relaxed)).sum()
}

/// In an interrupt handler: whether the interrupt came while this CPU was in
/// user mode (Linux `user_mode(get_irq_regs())`). Anywhere else the answer says
/// nothing.
pub fn interrupted_user() -> bool {
    FROM_USER.this().load(Relaxed)
}

/// This CPU's IRQ stack as `(bottom, top)`; `(0, 0)` before it has one.
pub fn irq_stack() -> (u64, u64) {
    (IRQ_STACK_BOTTOM.this().load(Relaxed), IRQ_STACK_TOP.this().load(Relaxed))
}

/// The current stack pointer, so a test can tell which stack it runs on.
pub fn current_sp() -> u64 {
    arch::current_sp()
}

/// The interrupt entry from both vectors (Linux `do_interrupt_handler`,
/// `entry-common.c:174-182`): [`handle_irq`] on the IRQ stack, unless this
/// already runs there, or there is no IRQ stack yet.
pub(crate) fn do_interrupt_handler(from_user: bool) {
    let (bottom, top) = irq_stack();
    let sp = arch::current_sp();
    if top == 0 || (bottom..top).contains(&sp) {
        handle_irq(from_user);
        return;
    }
    // SAFETY: `top` is the top of this CPU's IRQ stack, a `KernelStack` that
    // `make_irq_stack` made and never frees: mapped, `THREAD_SIZE` long,
    // `THREAD_ALIGN` aligned, and used by nothing else: no other CPU uses
    // it, and this CPU does only here, from the IRQ vectors, with
    // interrupts masked (no nesting) and `sp` not on it.
    unsafe { arch::call_on_irq_stack(u64::from(from_user), irq_on_stack, top) }
}

/// [`handle_irq`] in the shape `call_on_irq_stack` calls.
extern "C" fn irq_on_stack(from_user: u64) {
    handle_irq(from_user != 0)
}

/// The handler installed for `irq`, if any.
fn handler(irq: u32) -> Option<fn()> {
    let addr = HANDLERS.get(irq as usize)?.load(Relaxed);
    if addr == 0 {
        return None;
    }
    // SAFETY: a nonzero slot was written only by `request_irq`, from
    // `handler as usize` of a valid `fn()`, so `addr` is that function's
    // address. `fn()` and `usize` have the same size on this target.
    Some(unsafe { core::mem::transmute::<usize, fn()>(addr) })
}

/// The interrupt path, from the IRQ vectors (Linux `handle_arch_irq`): the
/// controller calls the handler of each interrupt that waits.
///
/// It runs with interrupts masked, as the exception left it, and never
/// unmasks: the way out relies on that. It takes no lock and allocates
/// nothing, so it cannot wait on the code it interrupted.
fn handle_irq(from_user: bool) {
    FROM_USER.this().store(from_user, Relaxed);
    if from_user {
        let n = IRQS_FROM_USER.this();
        n.store(n.load(Relaxed) + 1, Relaxed);
    }
    irqchip::handle(&mut |irq| match handler(irq) {
        Some(h) => h(),
        // This cannot deadlock: if the interrupted code was writing to the
        // console, this goes in between; if another CPU is, it ends soon.
        None => {
            let _ = writeln!(Console, "rust_kernel: unexpected IRQ {irq}");
        }
    });
}
