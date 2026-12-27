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
use foundation::smp::{
    CpuStart, Ipi, cancel_start, cpu_id, cpu_up, online, park_this_cpu, reschedules, send_ipi, start_state, this_cpu,
    try_set_online,
};
use klib::arch::aarch64::smp::CpuList;

/// How long a CPU may take to come (`msecs_to_jiffies(5000)` in `__cpu_up`).
const START_LIMIT_MS: u64 = 5000;
/// How long a CPU may take for one part of the self-test.
const SELFTEST_LIMIT_MS: u64 = 1000;
/// How many interrupts each CPU gets in the self-test.
const SELFTEST_IPIS: u64 = 100;

/// The end of a waiting time, by the hardware counter, which goes on whatever
/// happens to the ticks.
#[derive(Clone, Copy)]
pub struct Deadline(u64);

impl Deadline {
    pub fn after_ms(ms: u64) -> Deadline {
        Deadline(sched_clock() + ms * 1_000_000)
    }

    /// Waits until `done()`, or until the time is over. Returns whether it is
    /// done. It does not sleep.
    pub fn wait_until(self, done: impl Fn() -> bool) -> bool {
        loop {
            if done() {
                return true;
            }
            if sched_clock() >= self.0 {
                return false;
            }
            core::hint::spin_loop();
        }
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
    Deadline::after_ms(START_LIMIT_MS).wait_until(|| start_state(cpu) != CpuStart::Starting);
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
/// its idle loop goes round, twice within a second. Then that it takes 100
/// interrupts from this CPU, each one after the last has come, also within a
/// second. Runs in every boot with more than one CPU.
///
/// # Panics
///
/// If a CPU does not answer.
pub fn smp_selftest() {
    for cpu in online().without(this_cpu()).iter() {
        let start = idle_loops(cpu);
        if !Deadline::after_ms(SELFTEST_LIMIT_MS).wait_until(|| idle_loops(cpu) >= start + 2) {
            panic!("smp self-test: CPU {} takes no ticks", cpu);
        }
        let deadline = Deadline::after_ms(SELFTEST_LIMIT_MS);
        for n in 0..SELFTEST_IPIS {
            let taken = reschedules(cpu);
            send_ipi(cpu, Ipi::Reschedule);
            if !deadline.wait_until(|| reschedules(cpu) > taken) {
                panic!("smp self-test: CPU {} took {} of {} interrupts", cpu, n, SELFTEST_IPIS);
            }
        }
    }
    pr_info!("rust_kernel: smp self-test OK ({} CPUs answered)", online().count());
}

/// The scenario `smp-late`: CPU 2 comes after the boot CPU has given it up.
#[cfg(feature = "test-smp-late")]
pub mod late {
    use super::{
        Deadline, Ipi, SELFTEST_LIMIT_MS, idle_loops, online, reschedules, send_ipi, smp_selftest, start_state, this_cpu,
    };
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
            Deadline::after_ms(HOLD_LIMIT_MS).wait_until(|| RELEASED.load(Acquire));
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
        if !Deadline::after_ms(SELFTEST_LIMIT_MS).wait_until(|| SAW_CANCELLED.load(Acquire)) {
            panic!("smp late test: CPU {} did not see that it was given up", LATE_CPU);
        }
        // This also gives the late CPU the time to do something wrong. The
        // interrupt that it should not get is asked for, too.
        send_ipi(LATE_CPU, Ipi::Reschedule);
        smp_selftest();
        assert_eq!(online(), two, "smp late test: after the late CPU went on");
        assert_eq!(start_state(LATE_CPU), CpuStart::Cancelled, "smp late test: the late CPU");
        assert_eq!(start_state(LATE_CPU + 1), CpuStart::Offline, "smp late test: the CPU after it");
        assert_eq!(idle_loops(LATE_CPU), 0, "smp late test: the late CPU got into the scheduler");
        assert_eq!(reschedules(LATE_CPU), 0, "smp late test: the late CPU took an interrupt");
        pr_info!("rust_kernel: smp late test OK (CPU {} parked, online: {})", LATE_CPU, online());
    }
}

/// The scenario `smp-panic-off`: CPU 1 panics while CPU 0 powers the machine
/// off. The report must still come.
#[cfg(feature = "test-smp-panic-off")]
pub mod panic_off {
    use super::{Deadline, this_cpu};
    use crate::kernel::reboot::kernel_power_off;
    use crate::kernel::sched::kernel_thread_on;
    use core::sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    };
    use foundation::irq::local_irq_disable;
    use klib::cpumask::CpuMask;

    /// If one waits in vain the test goes on, and the scenario misses a line.
    const MEET_LIMIT_MS: u64 = 5000;
    /// How long after the start of the power-off the panic comes.
    const LATER_MS: u64 = 50;

    /// CPU 1 has masked its interrupts, so CPU 0 cannot stop it.
    static MASKED: AtomicBool = AtomicBool::new(false);
    /// CPU 0 is about to power off.
    static POWER_OFF: AtomicBool = AtomicBool::new(false);

    /// From PID 1, on CPU 0. It does not come back.
    pub fn run() {
        kernel_thread_on(CpuMask::of(1), give_up_late, 0, "smp-panic-off", 0)
            .unwrap_or_else(|e| panic!("smp-panic-off: no thread for CPU 1: {e}"));
        Deadline::after_ms(MEET_LIMIT_MS).wait_until(|| MASKED.load(Acquire));
        POWER_OFF.store(true, Release);
        kernel_power_off()
    }

    fn give_up_late(_: usize) {
        local_irq_disable();
        MASKED.store(true, Release);
        Deadline::after_ms(MEET_LIMIT_MS).wait_until(|| POWER_OFF.load(Acquire));
        Deadline::after_ms(LATER_MS).wait_until(|| false);
        panic!("smp-panic-off: CPU {} gives up", this_cpu());
    }
}

/// The scenarios `smp-panic`, `smp-panic-two` and `smp-panic-console`: a panic
/// while the other CPUs print, panic too, or never end a message.
#[cfg(any(feature = "test-smp-panic", feature = "test-smp-panic-two", feature = "test-smp-panic-console"))]
pub mod panics {
    use super::{Deadline, this_cpu};
    use crate::kernel::sched::kernel_thread_on;
    use crate::pr_info;
    use core::sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    };
    use foundation::per_cpu;
    use foundation::smp::PerCpu;
    use klib::cpumask::CpuMask;

    /// How long the CPUs wait for each other. If they wait in vain the panic
    /// comes all the same, and the scenario misses their lines.
    const MEET_LIMIT_MS: u64 = 5000;

    /// This CPU has printed, or is ready to panic.
    static READY: PerCpu<AtomicBool> = per_cpu!(AtomicBool::new(false));

    fn wait_for_cpus(cpus: CpuMask) {
        Deadline::after_ms(MEET_LIMIT_MS).wait_until(|| cpus.iter().all(|cpu| READY.of(cpu).load(Acquire)));
    }

    /// Waits for 0.1 ms.
    fn pause() {
        Deadline(super::sched_clock() + 100_000).wait_until(|| false);
    }

    /// Prints for ever. The short pause lets the other CPUs print, too: the
    /// console's turn goes to whoever comes first.
    fn work(_: usize) {
        loop {
            pr_info!("smp-panic: CPU {} works", this_cpu());
            READY.this().store(true, Release);
            pause();
        }
    }

    /// Prints dots and never comes back, so the message that it is a part of
    /// never ends. Interrupts are masked for 5 ms at a time: so this CPU
    /// stops a little late, and prints on after the panic has asked it to.
    #[cfg(feature = "test-smp-panic-console")]
    struct Endless;

    #[cfg(feature = "test-smp-panic-console")]
    impl core::fmt::Display for Endless {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            READY.this().store(true, Release);
            loop {
                let flags = foundation::irq::local_irq_save();
                for _ in 0..50 {
                    let _ = f.write_str(".");
                    pause();
                }
                foundation::irq::local_irq_restore(flags);
            }
        }
    }

    #[cfg(feature = "test-smp-panic-console")]
    fn keep_console(_: usize) {
        pr_info!("smp-panic: CPU {} never ends this line {}", this_cpu(), Endless);
    }

    /// Panics once the CPUs of the mask `others` are ready.
    #[cfg(any(feature = "test-smp-panic", feature = "test-smp-panic-console"))]
    fn give_up(others: usize) {
        wait_for_cpus(CpuMask::from_bits(others as u64));
        panic!("smp-panic: CPU {} gives up", this_cpu());
    }

    /// Meets the CPUs of the mask `all`, then panics together with one.
    #[cfg(feature = "test-smp-panic-two")]
    fn give_up_together(all: usize) {
        // First those that print, so that the last step is a short one.
        wait_for_cpus(CpuMask::from_bits(all as u64).without(1).without(2));
        READY.this().store(true, Release);
        wait_for_cpus(CpuMask::from_bits(all as u64));
        panic!("smp-panic-two: CPU {} gives up", this_cpu());
    }

    fn start(cpu: usize, f: fn(usize), arg: usize) {
        kernel_thread_on(CpuMask::of(cpu), f, arg, "smp-panic", 0)
            .unwrap_or_else(|e| panic!("smp-panic: no thread for CPU {cpu}: {e}"));
    }

    /// From PID 1, on CPU 0. It does not come back.
    pub fn run() {
        #[cfg(feature = "test-smp-panic")]
        {
            start(2, give_up, CpuMask::of(0).with(1).with(3).bits() as usize);
            start(1, work, 0);
        }
        #[cfg(feature = "test-smp-panic-two")]
        {
            let all = CpuMask::of(0).with(1).with(2).with(3).bits() as usize;
            start(1, give_up_together, all);
            start(2, give_up_together, all);
        }
        #[cfg(feature = "test-smp-panic-console")]
        {
            start(1, keep_console, 0);
            start(2, give_up, CpuMask::of(1).bits() as usize);
        }
        start(3, work, 0);
        work(0);
    }
}
