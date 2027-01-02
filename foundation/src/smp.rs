// SPDX-License-Identifier: GPL-2.0-only
//! Several CPUs: which one runs this code, data that each CPU has for
//! itself, and how the other CPUs start and stop. Linux counterpart:
//! `include/linux/smp.h` (`smp_processor_id`), `include/linux/percpu-defs.h`,
//! `kernel/smp.c`, and `__cpu_up` in `arch/arm64/kernel/smp.c`.
//!
//! Linux keeps the address of a CPU's data in `TPIDR_EL1`. We keep the
//! CPU's number there, and [`PerCpu`] is an ordinary array: no `unsafe`,
//! and a wrong number is a panic, not a wild pointer.

use crate::arch::{self, irqchip};
use crate::irq::{IrqError, enable_irq, make_irq_stack, request_irq};
use crate::mm::{kernel_roots, mmu_enabled};
use crate::power;
use crate::task::{Thread, set_idle};
use crate::time;
use alloc::sync::Arc;
use core::hint::spin_loop;
use core::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};
use klib::arch::aarch64::smp::MPIDR_HWID_BITMASK;
use klib::cpumask::CpuMask;
pub use klib::cpumask::NR_CPUS;
use klib::firmware::psci::PsciCallError;

/// The number of the CPU that runs this code (`smp_processor_id`): 0 is
/// the boot CPU.
///
/// A thread changes its CPU only inside `task::switch_to`: the kernel is
/// not preempted. So the number holds until the caller switches threads,
/// and code that does must ask again.
pub fn this_cpu() -> usize {
    arch::this_cpu()
}

/// How far a CPU has come (a small part of Linux's `enum cpuhp_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuStart {
    /// It has not been asked to start.
    Offline,
    /// It has been asked, and is on its way.
    Starting,
    /// It runs.
    Online,
    /// It did not come in time, or the firmware refused. If it still comes,
    /// it must stay out ([`park_this_cpu`]).
    Cancelled,
}

impl CpuStart {
    const fn to_u32(self) -> u32 {
        match self {
            CpuStart::Offline => 0,
            CpuStart::Starting => 1,
            CpuStart::Online => 2,
            CpuStart::Cancelled => 3,
        }
    }

    fn from_u32(v: u32) -> CpuStart {
        match v {
            0 => CpuStart::Offline,
            1 => CpuStart::Starting,
            2 => CpuStart::Online,
            _ => CpuStart::Cancelled,
        }
    }
}

/// Each CPU's [`CpuStart`]. The boot CPU takes the others from `Offline` to
/// `Starting`. From there the CPU itself goes to `Online` and the boot CPU to
/// `Cancelled`, both with a compare-and-exchange, so only one of them wins,
/// and neither state ever changes again.
static START: PerCpu<AtomicU32> = crate::per_cpu!(AtomicU32::new(CpuStart::Offline.to_u32()));

/// Each CPU's name in the hardware and its kind, from the CPU itself. Written
/// before it goes `Online`.
static HWID: PerCpu<AtomicU64> = crate::per_cpu!(AtomicU64::new(0));
static MIDR: PerCpu<AtomicU32> = crate::per_cpu!(AtomicU32::new(0));

/// Marks the boot CPU as running (Linux `boot_cpu_init`,
/// `kernel/cpu.c:3156`). Call it first of all: a new task is put only on a
/// CPU that is online.
pub fn boot_cpu_init() {
    // A plain store: the MMU is still off, and no other CPU runs.
    START.this().store(CpuStart::Online.to_u32(), Release);
}

/// How far `cpu` has come. `Acquire`: with `Online` come all the writes that
/// the CPU made before.
pub fn start_state(cpu: usize) -> CpuStart {
    CpuStart::from_u32(START.of(cpu).load(Acquire))
}

/// The CPUs that run (Linux `cpu_online_mask`). Only they may get work or an
/// interrupt.
pub fn online() -> CpuMask {
    (0..NR_CPUS).filter(|&cpu| start_state(cpu) == CpuStart::Online).fold(CpuMask::EMPTY, CpuMask::with)
}

/// The hardware's name of the CPU that calls this. The boot CPU looks for
/// itself in the device tree with it.
pub fn boot_mpidr() -> u64 {
    arch::read_mpidr() & MPIDR_HWID_BITMASK
}

/// What an online CPU has said about itself: its name in the hardware, and
/// its `MIDR_EL1`.
pub fn cpu_id(cpu: usize) -> (u64, u32) {
    (HWID.of(cpu).load(Relaxed), MIDR.of(cpu).load(Relaxed))
}

/// Why [`cpu_up`] could not start a CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuUpError {
    /// No kernel stack was left for its IRQ stack.
    NoIrqStack,
    /// The firmware refused.
    Psci(PsciCallError),
}

/// Starts `cpu`, which the hardware calls `hwid` (`__cpu_up` up to
/// `boot_secondary`, `arch/arm64/kernel/smp.c:113-131`). It begins with
/// `entry`, on the stack of `idle`, which becomes its running thread, with
/// interrupts masked. `entry` must end in [`try_set_online`]. This does not
/// wait for it; [`cancel_start`] ends the waiting.
///
/// What the CPU was given stays its own for good, also if it never comes: it
/// may still be on its way.
///
/// # Panics
///
/// On another CPU than the boot CPU, if `cpu` was started before, or if
/// another CPU has not come yet, or never came: it may still read the data
/// that all of them share. Also if `idle` is not a fresh
/// `task::idle_thread()`.
pub fn cpu_up(cpu: usize, hwid: u64, idle: Arc<Thread>, entry: fn() -> !) -> Result<(), CpuUpError> {
    // The boot CPU alone, and it does not switch threads in here: so there
    // is never a second call at the same time.
    assert!(this_cpu() == 0, "cpu_up on CPU {}", this_cpu());
    assert!(start_state(cpu) == CpuStart::Offline, "cpu_up: CPU {cpu} was started before");
    let settled = |cpu| matches!(start_state(cpu), CpuStart::Offline | CpuStart::Online);
    assert!((0..NR_CPUS).all(settled), "cpu_up: another CPU has not come");

    make_irq_stack(cpu).map_err(|_| CpuUpError::NoIrqStack)?;
    let stack_top = set_idle(cpu, idle);
    // The CPU looks at this only with its MMU on. `start_secondary` has a
    // full barrier between this store and the firmware call.
    START.of(cpu).store(CpuStart::Starting.to_u32(), Release);
    let ttbr0 = kernel_roots().low.as_u64();
    let started = match power::conduit() {
        // SAFETY:
        // - All other CPUs are `Offline` or `Online`: none is on its way
        //   (checked above).
        // - `cpu` was `Offline`, so no CPU has this number, and its IRQ
        //   stack is there.
        // - `ttbr0` is the kernel's own low table.
        // - `set_idle` checked that `idle` is a fresh idle thread; nothing
        //   else uses its stack, and `CURRENT` keeps it for good.
        Some(conduit) => unsafe { arch::start_secondary(conduit, cpu, hwid, ttbr0, stack_top, entry) },
        None => Err(PsciCallError::NotSupported),
    };
    started.map_err(|e| {
        // It should not come now. If it does, it stays out.
        cancel_start(cpu);
        CpuUpError::Psci(e)
    })
}

/// A new CPU says that it is ready (Linux `set_cpu_online`). It returns
/// whether it may go on. If not, the boot CPU has given it up, and the CPU
/// must call [`park_this_cpu`].
pub fn try_set_online() -> bool {
    HWID.this().store(arch::read_mpidr() & MPIDR_HWID_BITMASK, Relaxed);
    MIDR.this().store(arch::read_midr(), Relaxed);
    // Release: whoever sees `Online` sees all that this CPU has set up.
    // Acquire, also on failure: the decision of the boot CPU comes with what
    // it did before.
    START
        .this()
        .compare_exchange(CpuStart::Starting.to_u32(), CpuStart::Online.to_u32(), AcqRel, Acquire)
        .is_ok()
}

/// Ends the waiting for `cpu`: gives it up, unless it is online by now.
/// Returns the state that has won.
pub fn cancel_start(cpu: usize) -> CpuStart {
    let (starting, cancelled) = (CpuStart::Starting.to_u32(), CpuStart::Cancelled.to_u32());
    // As in `try_set_online`.
    match START.of(cpu).compare_exchange(starting, cancelled, AcqRel, Acquire) {
        Ok(_) => CpuStart::Cancelled,
        Err(won) => CpuStart::from_u32(won),
    }
}

/// The end of a CPU that came too late: no timer, no interrupts, no work, for
/// good (Linux `cpu_park_loop`, `asm/smp.h:117`). It keeps its stacks.
pub fn park_this_cpu() -> ! {
    arch::local_irq_disable();
    time::mask();
    arch::halt()
}

/// The CPU that reports a fatal error, plus one; 0 while there is none
/// (Linux `panic_cpu`, `kernel/panic.c:306`).
static PANIC_CPU: AtomicU32 = AtomicU32::new(0);

/// The CPUs that have stopped for good. Each one writes only its own entry.
static STOPPED: PerCpu<AtomicBool> = crate::per_cpu!(AtomicBool::new(false));

/// Makes this CPU the one that reports a fatal error (`panic_try_start`,
/// `kernel/panic.c:452-465`). Returns if it is, also when it was before. If
/// another CPU reports already, this one stops here and says nothing
/// (`panic_smp_self_stop`).
///
/// With the MMU off, plain loads and stores: then only the boot CPU runs,
/// and a compare-and-exchange is unreliable on the Device memory that it
/// sees.
pub fn claim_panic() {
    let me = this_cpu() as u32 + 1;
    let owner = if mmu_enabled() {
        // The claim protects no data, so no ordering is needed.
        match PANIC_CPU.compare_exchange(0, me, Relaxed, Relaxed) {
            Ok(_) => me,
            Err(owner) => owner,
        }
    } else {
        if PANIC_CPU.load(Relaxed) == 0 {
            PANIC_CPU.store(me, Relaxed);
        }
        PANIC_CPU.load(Relaxed)
    };
    if owner != me {
        stop_this_cpu();
    }
}

/// Whether this CPU reports a fatal error ([`claim_panic`]).
pub(crate) fn has_panic_claim() -> bool {
    PANIC_CPU.load(Relaxed) == this_cpu() as u32 + 1
}

/// Whether another CPU reports a fatal error (`panic_on_other_cpu`,
/// `kernel/panic.c`). Then this one is about to be stopped.
pub(crate) fn panic_on_other_cpu() -> bool {
    PANIC_CPU.load(Relaxed) != 0 && !has_panic_claim()
}

/// What one CPU can tell another with an interrupt (Linux `enum
/// ipi_msg_type`, `arch/arm64/include/asm/smp.h`). `irqchip::ipi_irq` has the
/// numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipi {
    /// Look at what there is to do: it wakes an idle CPU.
    Reschedule,
    /// Stop for good.
    Stop,
}

/// How many `Reschedule` interrupts each CPU has taken. Only that CPU's
/// handler writes it.
static RESCHEDULES: PerCpu<AtomicU64> = crate::per_cpu!(AtomicU64::new(0));

/// How many `Reschedule` interrupts `cpu` has taken.
pub fn reschedules(cpu: usize) -> u64 {
    RESCHEDULES.of(cpu).load(Relaxed)
}

/// Installs the handlers, for all CPUs, and lets the boot CPU take these
/// interrupts (Linux `set_smp_ipi_range_percpu`, `smp.c:1161-1180`).
pub(crate) fn init_ipis() -> Result<(), IrqError> {
    request_irq(irqchip::ipi_irq(Ipi::Reschedule), ipi_reschedule)?;
    request_irq(irqchip::ipi_irq(Ipi::Stop), ipi_stop)?;
    enable_ipis()
}

/// Lets this CPU take the interrupts of other CPUs (Linux `ipi_setup`).
pub(crate) fn enable_ipis() -> Result<(), IrqError> {
    enable_irq(irqchip::ipi_irq(Ipi::Reschedule))?;
    enable_irq(irqchip::ipi_irq(Ipi::Stop))
}

/// Nothing to do but count: the idle loop and the way back to user mode look
/// at the flag that the sender has set (Linux `scheduler_ipi`).
fn ipi_reschedule() {
    let n = RESCHEDULES.this();
    n.store(n.load(Relaxed) + 1, Relaxed);
}

/// It never returns, so the interrupt is never ended. This CPU takes no other
/// one any more.
fn ipi_stop() {
    stop_this_cpu()
}

/// Sends `ipi` to `cpu` (Linux `smp_cross_call`), if that CPU is online. All
/// that this CPU wrote before, `cpu` sees in the handler and after it. It
/// takes no lock.
pub fn send_ipi(cpu: usize, ipi: Ipi) {
    if start_state(cpu) == CpuStart::Online {
        irqchip::send_ipi(cpu, ipi);
    }
}

/// Stops all other online CPUs, for the report of a fatal error
/// (`smp_send_stop`, `arch/arm64/kernel/smp.c:1216-1319`). It waits for them,
/// but at most one second by the counter, and returns those that have not
/// stopped: they have interrupts masked, or worse. It takes no lock and
/// prints nothing.
pub fn stop_other_cpus() -> CpuMask {
    let others = online().without(this_cpu());
    for cpu in others.iter() {
        send_ipi(cpu, Ipi::Stop);
    }
    let (start, second) = (arch::read_counter(), arch::counter_rate());
    loop {
        // Acquire: all that a stopped CPU wrote is there, too.
        let running = |&cpu: &usize| !STOPPED.of(cpu).load(Acquire);
        let left = others.iter().filter(running).fold(CpuMask::EMPTY, CpuMask::with);
        if left.is_empty() || arch::read_counter().wrapping_sub(start) >= second {
            return left;
        }
        spin_loop();
    }
}

/// Stops this CPU for good, with interrupts masked (`arm64_nmi_cpu_stop`,
/// `arch/arm64/kernel/smp.c:895-925`). It takes no lock and prints nothing.
/// What it holds, it keeps: a lock, or the console in the middle of a line.
pub(crate) fn stop_this_cpu() -> ! {
    arch::local_irq_disable();
    // Release: whoever sees the CPU stopped also sees all that it wrote.
    STOPPED.this().store(true, Release);
    arch::halt()
}

/// One CPU's value, alone in its cache line (Linux
/// `____cacheline_aligned`): a store by one CPU does not slow the others.
#[repr(align(64))]
pub struct CacheAligned<T>(T);

impl<T> CacheAligned<T> {
    pub const fn new(value: T) -> Self {
        CacheAligned(value)
    }
}

/// A `T` for each CPU (Linux `DEFINE_PER_CPU`). Make one with
/// [`per_cpu!`](crate::per_cpu).
///
/// Every CPU may read every entry, so `T` must be `Sync`, as in any
/// `static`. Usually it is an atomic that only its own CPU writes, with
/// interrupts masked if a handler writes it too. Then plain loads and
/// stores are enough.
pub struct PerCpu<T>([CacheAligned<T>; NR_CPUS]);

impl<T> PerCpu<T> {
    pub const fn new(all: [CacheAligned<T>; NR_CPUS]) -> Self {
        PerCpu(all)
    }

    /// This CPU's entry (`this_cpu_ptr`). It works with the MMU off.
    pub fn this(&self) -> &T {
        self.of(this_cpu())
    }

    /// The entry of `cpu` (`per_cpu_ptr`).
    ///
    /// # Panics
    ///
    /// If there is no such CPU number.
    pub fn of(&self, cpu: usize) -> &T {
        &self.0[cpu].0
    }

    /// Every CPU's entry, from CPU 0 up, whether the CPU runs or not.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter().map(|entry| &entry.0)
    }
}

/// `per_cpu!(value)`: a [`PerCpu`](crate::smp::PerCpu) that starts with
/// the constant `value` on every CPU.
#[macro_export]
macro_rules! per_cpu {
    ($value:expr) => {
        $crate::smp::PerCpu::new([const { $crate::smp::CacheAligned::new($value) }; $crate::smp::NR_CPUS])
    };
}
