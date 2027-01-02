// SPDX-License-Identifier: GPL-2.0-only
//! A ticket spinlock. Linux counterpart: `include/asm-generic/ticket_spinlock.h:33-69`
//! (arm64 uses a qspinlock; a ticket lock is the simpler fair lock, see the
//! M2 study note).
//!
//! As in Linux, one `u32` holds both 16-bit tickets: the next one to hand
//! out in the high half, and the one being served in the low half. Both wrap
//! at `u16::MAX`. Linux unlocks with a store into the low half alone. Rust's
//! memory model does not allow accesses of two sizes to one atomic, so every
//! access here is to the whole word, and no change of one half may carry
//! into the other.
//!
//! **Never sleep with a lock held.** The task that runs next may want the
//! same lock, or wait for a CPU that does. Each CPU counts the locks that it
//! holds ([`locks_held`]), and `schedule()` panics if there is one.
//!
//! **The interrupt rule.** A lock that any interrupt handler takes must be
//! taken with [`SpinLock::lock_irqsave`] everywhere. Otherwise the handler
//! can interrupt the holder on the same CPU and spin forever on a lock that
//! will never be released. In M3 no interrupt handler takes a lock, so the
//! page allocator and the heap keep [`SpinLock::lock`].

use crate::arch::atomics_ready;
use crate::per_cpu;
use crate::smp::PerCpu;
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

/// One ticket more in the high half. At the wrap the carry leaves the word.
const ONE_TICKET: u32 = 1 << 16;

/// The ticket that the next locker gets.
fn next(tickets: u32) -> u16 {
    (tickets >> 16) as u16
}

/// The ticket being served: the holder's, or [`next`] if the lock is free.
fn owner(tickets: u32) -> u16 {
    tickets as u16
}

/// How many spinlocks each CPU holds. Only code on that CPU changes its
/// number, and no interrupt handler takes a lock, so a plain load and store
/// are enough.
static HELD: PerCpu<AtomicU32> = per_cpu!(AtomicU32::new(0));

/// How many spinlocks this CPU holds (the part of Linux's `preempt_count`
/// that `schedule()` looks at).
pub fn locks_held() -> u32 {
    HELD.this().load(Relaxed)
}

/// A value that one CPU at a time may use, taken in ticket order.
pub struct SpinLock<T> {
    /// Both tickets; see [`next`] and [`owner`].
    tickets: AtomicU32,
    value: UnsafeCell<T>,
}

// SAFETY: the lock gives `&mut T` to one guard at a time, so sharing the
// lock between CPUs only moves `T` between them, which `T: Send` allows.
// (`SpinLock<T>` is `Send` for `T: Send` automatically.)
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        SpinLock { tickets: AtomicU32::new(0), value: UnsafeCell::new(value) }
    }

    /// Takes a ticket and spins until it is served (Linux: `ticket_spin_lock`).
    ///
    /// # Panics
    ///
    /// If the MMU is off: its read-modify-write atomics are unreliable on
    /// the Device memory the CPU sees then (QEMU happens to run them).
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        self.acquire();
        SpinLockGuard { lock: self, _not_send: PhantomData }
    }

    /// Masks interrupts, then takes the lock (Linux: `spin_lock_irqsave`).
    /// The guard unlocks first and then restores the saved interrupt state
    /// (`spin_unlock_irqrestore`). See the interrupt rule above.
    ///
    /// # Panics
    ///
    /// If the MMU is off, as [`lock`](Self::lock).
    pub fn lock_irqsave(&self) -> SpinLockIrqGuard<'_, T> {
        let flags = crate::arch::local_irq_save();
        self.acquire();
        SpinLockIrqGuard { lock: self, flags, _not_send: PhantomData }
    }

    /// Takes a ticket and spins until it is served.
    fn acquire(&self) {
        assert!(atomics_ready(), "SpinLock used before the MMU is on");
        let ticket = next(self.tickets.fetch_add(ONE_TICKET, Relaxed));
        // Acquire: with our turn we see all that the last holder wrote. Other
        // lockers may have changed the word since its unlock; they only add
        // tickets, with read-modify-writes, which keep the order.
        while owner(self.tickets.load(Acquire)) != ticket {
            spin_loop();
        }
        HELD.this().store(locks_held() + 1, Relaxed);
    }

    /// Serves the next ticket (Linux: `ticket_spin_unlock`). Lockers may add
    /// tickets meanwhile, so this tries until none came in between.
    fn unlock(&self) {
        HELD.this().store(locks_held() - 1, Relaxed);
        let mut seen = self.tickets.load(Relaxed);
        loop {
            // Only the low half goes on; its wrap must not carry.
            let served = (seen & !0xffff) | u32::from(owner(seen).wrapping_add(1));
            // Release: what we wrote under the lock comes before it.
            match self.tickets.compare_exchange(seen, served, Release, Relaxed) {
                Ok(_) => return,
                Err(now) => seen = now,
            }
        }
    }

    /// Takes the lock only if it is free (Linux: `ticket_spin_trylock`). It
    /// never waits: it tries once, and if that fails, for whatever reason, it
    /// has taken no ticket.
    ///
    /// # Panics
    ///
    /// If the MMU is off, as [`lock`](Self::lock).
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        assert!(atomics_ready(), "SpinLock used before the MMU is on");
        let seen = self.tickets.load(Relaxed);
        if next(seen) != owner(seen) {
            return None;
        }
        // Free, and still so if the word has not changed: then the next
        // ticket is the one being served. Acquire, as in `acquire`.
        self.tickets.compare_exchange(seen, seen.wrapping_add(ONE_TICKET), Acquire, Relaxed).ok()?;
        HELD.this().store(locks_held() + 1, Relaxed);
        Some(SpinLockGuard { lock: self, _not_send: PhantomData })
    }
}

/// The held lock. It gives access to the value and unlocks when dropped.
/// It is `!Send`: the CPU that locked it unlocks it.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this guard holds the lock, so no other guard exists and
        // nobody else touches the value until it drops.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`; `&mut self` makes this the only borrow.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.unlock();
    }
}

/// The lock held with interrupts masked, from [`SpinLock::lock_irqsave`].
/// Like [`SpinLockGuard`], and `!Send` for the same reason.
pub struct SpinLockIrqGuard<'a, T> {
    lock: &'a SpinLock<T>,
    /// DAIF as it was before `lock_irqsave` masked interrupts.
    flags: u64,
    _not_send: PhantomData<*const ()>,
}

impl<T> Deref for SpinLockIrqGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this guard holds the lock, so no other guard exists and
        // nobody else touches the value until it drops.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockIrqGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`; `&mut self` makes this the only borrow.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockIrqGuard<'_, T> {
    /// Unlocks first, then restores the interrupt state.
    fn drop(&mut self) {
        self.lock.unlock();
        crate::arch::local_irq_restore(self.flags);
    }
}
