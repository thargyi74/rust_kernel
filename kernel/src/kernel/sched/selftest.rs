// SPDX-License-Identifier: GPL-2.0-only
//! Scheduler self-tests, run at boot. Linux counterpart: none exactly;
//! like the boot-time checks of `lib/locking-selftest.c`, run on the real
//! code.

use super::core::{cond_resched, current_runtime_ns, schedule, set_current_state};
use super::kernel_thread;
use crate::kernel::task::TaskState;
use crate::pr_info;
use crate::time::tick_common::jiffies;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use foundation::irq::{local_irq_disable, local_irq_restore, local_irq_save};
use foundation::sync::SpinLock;
use foundation::task::{Thread, current, set_user_tls, switch_to, user_tls};

/// The boot thread, for thread A to switch back to.
static IDLE: SpinLock<Option<Arc<Thread>>> = SpinLock::new(None);
/// How far thread A got: 1 after its first run, 2 after its second. One
/// writer, thread A: a load and a store.
static A_STEP: AtomicU32 = AtomicU32::new(0);

const IDLE_TLS: u64 = 0x1111;
const A_TLS: u64 = 0x2222;

/// Switches from the boot thread to a new thread A and back, twice, and
/// checks that each thread keeps its own `TPIDR_EL0`. Then drops A while it
/// is stopped, which frees its stack. Needs `task::init_idle`.
pub fn context_switch_selftest() {
    let flags = local_irq_save();
    set_user_tls(IDLE_TLS);
    *IDLE.lock() = Some(current());
    let a = foundation::task::kernel_thread(thread_a, 0).unwrap_or_else(|| panic!("context switch self-test: no stack for thread A"));
    switch_to(a.clone());
    assert_eq!(A_STEP.load(Relaxed), 1, "context switch self-test: thread A did not run");
    assert_eq!(user_tls(), IDLE_TLS, "context switch self-test: idle lost its TLS");
    switch_to(a.clone());
    assert_eq!(A_STEP.load(Relaxed), 2, "context switch self-test: thread A did not run again");
    assert_eq!(user_tls(), IDLE_TLS, "context switch self-test: idle lost its TLS");
    pr_info!("rust_kernel: context switch self-test OK (4 switches, TLS kept)");
    *IDLE.lock() = None;
    // The last count of A: its stack goes, and A never runs again.
    drop(a);
    local_irq_restore(flags);
}

/// Thread A: starts with TLS 0 and IRQs on (from `schedule_tail`).
fn thread_a(_: usize) {
    assert_eq!(user_tls(), 0, "context switch self-test: a new thread's TLS is not 0");
    set_user_tls(A_TLS);
    A_STEP.store(1, Relaxed);
    local_irq_disable();
    back_to_idle();
    assert_eq!(user_tls(), A_TLS, "context switch self-test: thread A lost its TLS");
    A_STEP.store(2, Relaxed);
    back_to_idle();
    panic!("context switch self-test: thread A ran a third time");
}

/// Switches to the boot thread. The `IDLE` guard is dropped first: no
/// thread switches while it holds a `SpinLock`.
fn back_to_idle() {
    let idle = IDLE.lock().clone();
    switch_to(idle.unwrap_or_else(|| panic!("context switch self-test: no idle thread")));
}

/// How long each scheduler self-test thread spins, in jiffies.
const SPIN_JIFFIES: u64 = 50;
/// `jiffies()` when the scheduler self-test started.
static SPIN_START: AtomicU64 = AtomicU64::new(0);
/// Each spinning thread's run time, in nanoseconds. One writer each.
static SPIN_RUNTIME: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Runs two kernel threads that spin for `SPIN_JIFFIES` ticks of wall time,
/// and checks that the tick and EEVDF shared the CPU between them: each
/// got at least 40% of the total. Needs `sched_init`.
pub fn sched_selftest() {
    SPIN_START.store(jiffies(), Relaxed);
    for (i, name) in ["sched-a", "sched-b"].into_iter().enumerate() {
        kernel_thread(spin, i, name).unwrap_or_else(|e| panic!("scheduler self-test: {name}: {e}"));
    }
    // The boot thread is idle: it runs again only once the queue is empty,
    // that is, once both threads sleep.
    schedule();
    let (a, b) = (SPIN_RUNTIME[0].load(Relaxed), SPIN_RUNTIME[1].load(Relaxed));
    let sum = a + b;
    if a * 10 < sum * 4 || b * 10 < sum * 4 {
        panic!("scheduler self-test: unfair share (sched-a {a} ns, sched-b {b} ns)");
    }
    pr_info!("rust_kernel: scheduler self-test OK (sched-a {} ms, sched-b {} ms)", a / 1_000_000, b / 1_000_000);
}

/// A scheduler self-test thread: spins, giving way when the tick asks,
/// until `SPIN_JIFFIES` have passed; records its run time; sleeps for good.
fn spin(i: usize) {
    while jiffies() < SPIN_START.load(Relaxed) + SPIN_JIFFIES {
        cond_resched();
    }
    SPIN_RUNTIME[i].store(current_runtime_ns(), Relaxed);
    set_current_state(TaskState::Interruptible);
    schedule();
    panic!("scheduler self-test: a sleeping thread ran again");
}
