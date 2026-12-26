// SPDX-License-Identifier: GPL-2.0-only
//! A lock whose holder may sleep. Linux counterpart: `kernel/locking/mutex.c`
//! (`mutex_lock` at `:314`, `mutex_unlock` at `:576`), without its spinning
//! and its handing over: every waiter is woken, and the first one to look
//! gets the lock.
//!
//! It is for work that a [`SpinLock`] may not cover, because a page fault or
//! a `schedule()` can be in the middle of it: a copy to user memory. Take it
//! before any `SpinLock`, never under one.
//!
//! It holds no data, as in Linux: a lock that hands out `&mut` needs `unsafe`,
//! and that lives in `foundation` only. What it guards says so in a comment.

use crate::kernel::sched::core::{current, schedule};
use crate::kernel::sched::wait::{WaitQueue, wake_all};
use crate::kernel::task::TaskState;
use foundation::sync::{SpinLock, locks_held};

pub struct Mutex {
    /// A leaf lock.
    state: SpinLock<MutexState>,
}

struct MutexState {
    locked: bool,
    waiters: WaitQueue,
}

impl Mutex {
    pub const fn new() -> Mutex {
        Mutex { state: SpinLock::new(MutexState { locked: false, waiters: WaitQueue::new() }) }
    }

    /// Waits until the lock is free, and takes it. A signal does not end the
    /// wait (`mutex_lock`, not `mutex_lock_interruptible`): no holder waits
    /// for a person or for another program, so it is short.
    ///
    /// # Panics
    ///
    /// If the caller holds a `SpinLock`: it might sleep with it
    /// (`might_sleep`).
    pub fn lock(&self) -> MutexGuard<'_> {
        let held = locks_held();
        if held != 0 {
            panic!("BUG: Mutex::lock may sleep, and {held} spinlocks are held");
        }
        // It takes the run-queue lock, so before the lock of the state.
        let me = current();
        loop {
            let mut state = self.state.lock();
            if !state.locked {
                state.locked = true;
                // A signal may have woken it, so it may still be there.
                state.waiters.remove(&me);
                return MutexGuard { mutex: self };
            }
            // Under the lock, as `kernel::sched::wait` explains. Without
            // memory for an entry nobody would wake this task. Then it does
            // not sleep: it lets others run, and looks again.
            if state.waiters.add(&me).is_ok() {
                me.set_state(TaskState::Interruptible);
            }
            drop(state);
            schedule();
        }
    }
}

impl Default for Mutex {
    fn default() -> Mutex {
        Mutex::new()
    }
}

/// The lock is held while this lives. Its drop gives the lock back and wakes
/// who waits for it. Drop it with no `SpinLock` held.
#[must_use]
pub struct MutexGuard<'a> {
    mutex: &'a Mutex,
}

impl Drop for MutexGuard<'_> {
    fn drop(&mut self) {
        let waiters = {
            let mut state = self.mutex.state.lock();
            state.locked = false;
            state.waiters.take()
        };
        wake_all(waiters);
    }
}
