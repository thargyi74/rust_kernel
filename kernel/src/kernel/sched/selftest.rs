// SPDX-License-Identifier: GPL-2.0-only
//! Scheduler self-tests, run at boot. Linux counterpart: none exactly;
//! like the boot-time checks of `lib/locking-selftest.c`, run on the real
//! code.

use crate::pr_info;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use foundation::irq::{local_irq_disable, local_irq_restore, local_irq_save};
use foundation::sync::SpinLock;
use foundation::task::{Thread, current, kernel_thread, set_user_tls, switch_to, user_tls};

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
    let a = kernel_thread(thread_a, 0).unwrap_or_else(|| panic!("context switch self-test: no stack for thread A"));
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
