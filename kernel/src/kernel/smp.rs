// SPDX-License-Identifier: GPL-2.0-only
//! Starting the other CPUs, and the test that they run. Linux counterpart:
//! `kernel/smp.c` (`smp_init` at `:1115`), `bringup_cpu` (`kernel/cpu.c`),
//! and `__cpu_up` with `secondary_start_kernel` (`arch/arm64/kernel/smp.c`).

use crate::kernel::sched::core::init_idle_cpu;
use crate::kernel::sched::idle::{cpu_startup_entry, idle_loops};
use crate::time::sched_clock;
use crate::time::tick_common::tick_init_secondary;
use crate::{pr_err, pr_info};
use foundation::irq::local_irq_enable;
use foundation::smp::{CpuStart, cancel_start, cpu_id, cpu_up, online, park_this_cpu, start_state, this_cpu, try_set_online};
use klib::arch::aarch64::smp::CpuList;

/// How long a CPU may take to come (`msecs_to_jiffies(5000)` in `__cpu_up`).
const START_LIMIT_MS: u64 = 5000;
/// How long a CPU may take for one part of the self-test.
const SELFTEST_LIMIT_MS: u64 = 1000;

/// Waits until `done()`, but not longer than `limit_ms` by the hardware
/// counter, which goes on whatever happens to the ticks. Returns whether it
/// is done.
fn wait_for(limit_ms: u64, done: impl Fn() -> bool) -> bool {
    let start = sched_clock();
    loop {
        if done() {
            return true;
        }
        if sched_clock() - start >= limit_ms * 1_000_000 {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// Starts the CPUs of `cpus` one after the other (Linux `smp_init` →
/// `bringup_nonboot_cpus`). PID 1 calls it on the boot CPU, before anything
/// else. The first one that does not come ends it: that CPU may still read
/// the data which the next one would need. The kernel goes on with those
/// that did come.
pub fn smp_init(cpus: &CpuList) {
    pr_info!("smp: Bringing up secondary CPUs ...");
    for (cpu, &hwid) in cpus.hwid.iter().enumerate().take(cpus.len).skip(1) {
        if !bring_up(cpu, hwid) {
            break;
        }
    }
    let n = online().count();
    pr_info!("smp: Brought up 1 node, {} CPU{}", n, if n == 1 { "" } else { "s" });
}

/// Starts one CPU and waits for it (`__cpu_up`, `smp.c:113-187`). Returns
/// whether it is online. The "Booted" line comes from this CPU, not from the
/// new one, so the lines are in the order of the numbers.
fn bring_up(cpu: usize, hwid: u64) -> bool {
    let Some(idle) = init_idle_cpu(cpu) else {
        pr_err!("SMP: fork_idle() failed for CPU {}", cpu);
        return false;
    };
    if let Err(e) = cpu_up(cpu, hwid, idle, secondary_start_kernel) {
        pr_err!("CPU{}: failed to boot: {:?}", cpu, e);
        return false;
    }
    wait_for(START_LIMIT_MS, || start_state(cpu) != CpuStart::Starting);
    // If the time is over, this and the CPU itself decide together. The CPU
    // may win even now.
    if cancel_start(cpu) != CpuStart::Online {
        pr_err!("CPU{}: failed to come online", cpu);
        return false;
    }
    let (mpidr, midr) = cpu_id(cpu);
    pr_info!("CPU{}: Booted secondary processor {:#012x} [{:#010x}]", cpu, mpidr, midr);
    true
}

/// The first safe code of another CPU, with interrupts masked
/// (`secondary_start_kernel`, `smp.c:197-274`). Its idle task and its run
/// queue are there already: the boot CPU has made them.
fn secondary_start_kernel() -> ! {
    tick_init_secondary();
    #[cfg(feature = "test-smp-late")]
    late::hold();
    if !try_set_online() {
        #[cfg(feature = "test-smp-late")]
        late::saw_cancelled();
        park_this_cpu();
    }
    local_irq_enable();
    cpu_startup_entry()
}

/// Checks that every other online CPU takes its own ticks: they wake it, so
/// its idle loop goes round, twice within a second. Runs in every boot with
/// more than one CPU.
///
/// # Panics
///
/// If a CPU does not answer.
pub fn smp_selftest() {
    for cpu in online().without(this_cpu()).iter() {
        let start = idle_loops(cpu);
        if !wait_for(SELFTEST_LIMIT_MS, || idle_loops(cpu) >= start + 2) {
            panic!("smp self-test: CPU {} takes no ticks", cpu);
        }
    }
    pr_info!("rust_kernel: smp self-test OK ({} CPUs answered)", online().count());
}

/// The scenario `smp-late`: CPU 2 comes after the boot CPU has given it up.
#[cfg(feature = "test-smp-late")]
pub mod late {
    use super::{idle_loops, online, smp_selftest, start_state, this_cpu, wait_for};
    use crate::pr_info;
    use core::sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    };
    use foundation::smp::CpuStart;
    use klib::cpumask::CpuMask;

    const LATE_CPU: usize = 2;
    /// Longer than the boot CPU waits, or the test would be none.
    const HOLD_LIMIT_MS: u64 = 4 * super::START_LIMIT_MS;

    /// The boot CPU lets the late one go on.
    static RELEASED: AtomicBool = AtomicBool::new(false);
    /// The late CPU has seen that it must stay out.
    static SAW_CANCELLED: AtomicBool = AtomicBool::new(false);

    /// On the late CPU, just before it wants to go online.
    pub fn hold() {
        if this_cpu() == LATE_CPU {
            wait_for(HOLD_LIMIT_MS, || RELEASED.load(Acquire));
        }
    }

    /// On the late CPU, before it parks.
    pub fn saw_cancelled() {
        SAW_CANCELLED.store(true, Release);
    }

    /// On the boot CPU, after `smp_init`.
    ///
    /// # Panics
    ///
    /// If the late CPU says nothing, or if anything is as if it were there.
    pub fn check() {
        let two = CpuMask::of(0).with(1);
        assert_eq!(online(), two, "smp late test: before the late CPU goes on");
        RELEASED.store(true, Release);
        if !wait_for(super::SELFTEST_LIMIT_MS, || SAW_CANCELLED.load(Acquire)) {
            panic!("smp late test: CPU {} did not see that it was given up", LATE_CPU);
        }
        // This also gives the late CPU the time to do something wrong.
        smp_selftest();
        assert_eq!(online(), two, "smp late test: after the late CPU went on");
        assert_eq!(start_state(LATE_CPU), CpuStart::Cancelled, "smp late test: the late CPU");
        assert_eq!(start_state(LATE_CPU + 1), CpuStart::Offline, "smp late test: the CPU after it");
        assert_eq!(idle_loops(LATE_CPU), 0, "smp late test: the late CPU got into the scheduler");
        pr_info!("rust_kernel: smp late test OK (CPU {} parked, online: {})", LATE_CPU, online());
    }
}
