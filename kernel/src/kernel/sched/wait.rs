// SPDX-License-Identifier: GPL-2.0-only
//! Tasks that sleep until something happens. Linux counterpart:
//! `kernel/sched/wait.c` and `include/linux/wait.h`.
//!
//! Linux links wait entries that live on the sleepers' stacks. Ours is a
//! list on the heap, because freeing a stopped thread's stack skips the
//! destructors on it. The links are weak: a strong one would close a cycle,
//! pipe → task → fd table → pipe (M5 plan, Decision 9).
//!
//! A queue has no lock of its own. It lies under the lock of what it waits
//! for, together with the condition, so no wake-up is lost:
//!
//! ```text
//! let me = current();                      // takes RQ, so before the lock
//! lock; while the condition is false {
//!     queue.add(&me); me.set_state(Interruptible);
//!     unlock; schedule(); lock;            // a wake-up makes it Running
//!     queue.remove(&me);                   // something else may have woken it
//! }
//! ```
//!
//! The waker changes the condition and `take`s the queue under the lock,
//! and calls [`wake_all`] after it.

use super::core::wake_up_process;
use crate::kernel::task::Task;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use klib::uapi::errno::ENOMEM;

/// The tasks that wait for one thing.
#[derive(Default)]
pub struct WaitQueue {
    waiters: Vec<Weak<Task>>,
}

impl WaitQueue {
    /// A queue with nobody in it.
    pub const fn new() -> WaitQueue {
        WaitQueue { waiters: Vec::new() }
    }

    /// Adds `t`, unless it is there already. `-ENOMEM` if there is no
    /// memory; then `t` must not sleep.
    pub fn add(&mut self, t: &Arc<Task>) -> Result<(), i64> {
        if !self.waiters.iter().any(|w| is(w, t)) {
            self.waiters.try_reserve(1).map_err(|_| -ENOMEM)?;
            self.waiters.push(Arc::downgrade(t));
        }
        Ok(())
    }

    /// Removes `t`, if a waker has not done so.
    pub fn remove(&mut self, t: &Arc<Task>) {
        self.waiters.retain(|w| !is(w, t));
    }

    /// Empties the queue, and returns who was in it, for [`wake_all`].
    pub fn take(&mut self) -> Vec<Weak<Task>> {
        core::mem::take(&mut self.waiters)
    }
}

/// Whether `w` points at `t`.
fn is(w: &Weak<Task>, t: &Arc<Task>) -> bool {
    core::ptr::eq(w.as_ptr(), Arc::as_ptr(t))
}

/// Wakes each of `waiters` that still exists (`wake_up_interruptible_all`).
/// Call it with no lock held.
pub fn wake_all(waiters: Vec<Weak<Task>>) {
    for t in waiters.iter().filter_map(Weak::upgrade) {
        wake_up_process(&t);
    }
}
