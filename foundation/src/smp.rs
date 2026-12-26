// SPDX-License-Identifier: GPL-2.0-only
//! Several CPUs: which one runs this code, and data that each CPU has for
//! itself. Linux counterpart: `include/linux/smp.h` (`smp_processor_id`),
//! `include/linux/percpu-defs.h` and `kernel/smp.c`.
//!
//! Linux keeps the address of a CPU's data in `TPIDR_EL1`. We keep the
//! CPU's number there, and [`PerCpu`] is an ordinary array: no `unsafe`,
//! and a wrong number is a panic, not a wild pointer.

use crate::arch;
use crate::mm::mmu_enabled;
use core::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Relaxed, Release},
};
use klib::cpumask::CpuMask;
pub use klib::cpumask::NR_CPUS;

/// The number of the CPU that runs this code (`smp_processor_id`): 0 is
/// the boot CPU.
///
/// A thread changes its CPU only inside `task::switch_to`: the kernel is
/// not preempted. So the number holds until the caller switches threads,
/// and code that does must ask again.
pub fn this_cpu() -> usize {
    arch::this_cpu()
}

/// The CPUs that run. Only the boot CPU, until the others are started.
pub fn online() -> CpuMask {
    CpuMask::of(0)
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

/// Stops this CPU for good, with interrupts masked (`local_cpu_stop`,
/// `arch/arm64/kernel/smp.c`). It takes no lock and prints nothing.
fn stop_this_cpu() -> ! {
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
