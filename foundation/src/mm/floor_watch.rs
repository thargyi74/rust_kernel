// SPDX-License-Identifier: GPL-2.0-only
//! Watches the pages that go to user programs, for the scenario `reserve-smp`:
//! none may go while only the kernel's reserve is left (M7 plan, Decision 11).
//! It does not ask the check in [`alloc_user_page`](super::alloc_user_page):
//! it looks at how many pages are free after each allocation. So it also sees
//! a page that goes when that check is missing. Linux counterpart: none.
//!
//! [`record`] runs under the allocator's lock, so plain loads and stores are
//! enough. It prints nothing there; [`check`] does, after the lock.

use crate::per_cpu;
use crate::smp::PerCpu;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How many pages each CPU has asked for, for a user program.
static TRIED: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// How many of them it did not get.
static REFUSED: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// The fewest free pages right after one went to a user program.
static LOWEST: AtomicU64 = AtomicU64::new(u64::MAX);

/// A page that went to a user program when it should not.
#[must_use]
pub(super) struct TooLow {
    free: u64,
    floor: u64,
}

/// One allocation for a user program is over: `free` pages are left, `floor`
/// must be, and a page was `taken` or not.
pub(super) fn record(free: u64, floor: u64, taken: bool) -> Option<TooLow> {
    let count = |n: &AtomicU64| n.store(n.load(Relaxed) + 1, Relaxed);
    count(TRIED.this());
    if !taken {
        count(REFUSED.this());
        return None;
    }
    if free < LOWEST.load(Relaxed) {
        LOWEST.store(free, Relaxed);
    }
    (free < floor).then_some(TooLow { free, floor })
}

/// # Panics
///
/// If a page went to a user program below the floor.
pub(super) fn check(seen: Option<TooLow>) {
    if let Some(TooLow { free, floor }) = seen {
        panic!("BUG: a user page was taken from the kernel's reserve: {free} pages are free, {floor} must stay");
    }
}

/// How many pages `cpu` has asked for so far.
pub fn tried(cpu: usize) -> u64 {
    TRIED.of(cpu).load(Relaxed)
}

/// How many requests of all CPUs were refused so far.
pub fn refused() -> u64 {
    REFUSED.iter().map(|n| n.load(Relaxed)).sum()
}

/// The fewest free pages right after one went to a user program.
pub fn lowest() -> u64 {
    LOWEST.load(Relaxed)
}
