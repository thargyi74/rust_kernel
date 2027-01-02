// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `lib/locking-selftest.c`, much smaller: it runs before
//! the other CPUs start, so it checks the lock's own logic, not contention.

use crate::pr_info;
use foundation::irq::{irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save};
use foundation::sync::{SpinLock, locks_held};

/// Checks `SpinLock` once the MMU is on.
pub fn locking_selftest() {
    let lock = SpinLock::new(0u32);
    {
        let mut guard = lock.lock();
        assert!(lock.try_lock().is_none(), "spinlock self-test: try_lock took a held lock");
        assert_eq!(locks_held(), 1, "spinlock self-test: a failed try_lock counts as a held lock");
        *guard = 42;
    }
    assert_eq!(locks_held(), 0, "spinlock self-test: an unlocked lock counts as held");
    let value = *lock.try_lock().expect("spinlock self-test: dropping the guard did not unlock");
    assert_eq!(value, 42, "spinlock self-test: value changed under the lock was lost");

    // More cycles than a 16-bit ticket holds, so both tickets wrap.
    const CYCLES: u32 = 70_000;
    let counter = SpinLock::new(0u32);
    for _ in 0..CYCLES {
        *counter.lock() += 1;
    }
    assert_eq!(*counter.lock(), CYCLES, "spinlock self-test: lost an update");
    // The same with `try_lock`, which fails once in each cycle. If a failed
    // one left its ticket behind, or a wrap carried from one half of the word
    // into the other, the lock would not look free in the next cycle.
    for i in 0..CYCLES {
        let mut guard = counter.try_lock().unwrap_or_else(|| panic!("spinlock self-test: stuck in cycle {i}"));
        assert!(counter.try_lock().is_none(), "spinlock self-test: try_lock took a held lock in cycle {i}");
        *guard += 1;
    }
    assert_eq!(*counter.lock(), 2 * CYCLES, "spinlock self-test: lost an update of try_lock");
    assert_eq!(locks_held(), 0, "spinlock self-test: the count of held locks is wrong");

    // lock_irqsave masks IRQs and the unlock restores the saved state, also
    // when nested. Safe to unmask here: the interrupt controller is still off
    // from reset, so no interrupt can arrive yet.
    local_irq_enable();
    {
        let _g = lock.lock_irqsave();
        assert!(irqs_disabled(), "spinlock self-test: lock_irqsave left IRQs on");
    }
    assert!(!irqs_disabled(), "spinlock self-test: unlock did not restore IRQs");
    let outer = local_irq_save();
    {
        let _g = lock.lock_irqsave();
    }
    assert!(irqs_disabled(), "spinlock self-test: a nested lock_irqsave turned IRQs on");
    local_irq_restore(outer);
    assert!(!irqs_disabled(), "spinlock self-test: local_irq_restore lost the saved state");
    local_irq_disable(); // the boot runs with IRQs off until time_init (Task 7)
    pr_info!("rust_kernel: spinlock self-test OK");
}
