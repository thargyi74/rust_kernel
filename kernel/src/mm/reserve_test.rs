// SPDX-License-Identifier: GPL-2.0-only
//! The scenario `reserve-smp`: two programs that fork at the same time may not
//! take the kernel's memory reserve (M7 plan, Task 12). Linux counterpart:
//! none.
//!
//! `memtest reserve` runs as PID 1. In each round it starts two parents, on
//! CPUs 0 and 1, that fill so much memory that one copy fits, and not two.
//! This file holds the two inside `fork`, after both have passed the early
//! check and before either has taken a page. So both copies start with the
//! same free pages, and only the check of each single page can stop them.
//! `foundation::mm::floor_watch` looks at the free pages after each one.
//!
//! Nobody waits here with a spinlock held. The time limit only finds a hang.

use crate::kernel::sched::core::current;
use crate::kernel::sched::selftest::Live;
use crate::kernel::smp::Deadline;
use crate::mm::mmap::SharedMm;
use crate::pr_info;
use core::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use foundation::mm::{floor_watch, nr_free_pages, user_floor};
use foundation::smp::this_cpu;
use foundation::sync::{SpinLock, locks_held};
use klib::cpumask::CpuMask;
use klib::uapi::errno::EINVAL;

/// The system call with which `memtest` takes part. Linux has no such number
/// ("resv" in ASCII), and neither has a kernel without the feature.
pub const NR_RESERVE: u64 = 0x7265_7376;

/// What the call does, its first argument (`user/src/bin/memtest.rs`).
const OP_START: u64 = 1;
const OP_JOIN: u64 = 2;
const OP_END: u64 = 3;
const OP_REPORT: u64 = 4;

/// How long a parent waits for the other one, which may have to fill or to
/// copy a third of the memory meanwhile.
const LIMIT_MS: u64 = 60_000;

/// How far a parent is. 0: it is not there yet.
/// It has filled its memory, and will call `fork` next.
const JOINED: u32 = 1;
/// It has passed the last early check in `fork`.
const CHECKED: u32 = 2;
/// The free pages have been compared with the two copies.
const MEASURED: u32 = 3;
/// Its copy is there, or was refused.
const COPIED: u32 = 4;

/// One of the two parents. Only that parent writes it, and [`end`] once both
/// are gone.
struct Parent {
    pid: AtomicU32,
    at: AtomicU32,
    /// How many pages its copy takes.
    copy: AtomicU64,
    /// How many pages its CPU had asked for before the copy.
    tried: AtomicU64,
}

/// The parents, on CPU 0 and on CPU 1.
static PARENTS: [Parent; 2] = [const {
    Parent { pid: AtomicU32::new(0), at: AtomicU32::new(0), copy: AtomicU64::new(0), tried: AtomicU64::new(0) }
}; 2];
/// How many rounds are complete since [`OP_START`], and how many pages had
/// been refused before the round. Only PID 1 writes them.
static ROUNDS: AtomicU64 = AtomicU64::new(0);
static REFUSED_BEFORE: AtomicU64 = AtomicU64::new(0);
/// What was alive after the warm-up round.
static BEFORE: SpinLock<Option<Live>> = SpinLock::new(None);

/// The system call [`NR_RESERVE`]: `(op, a)`.
/// - `OP_START`: the warm-up round is over; from now on the rounds count.
/// - `OP_JOIN`: the caller is the parent on this CPU, and will call `fork`
///   next. It comes back once the other one is as far.
/// - `OP_END`: both parents are reaped, so the round must be complete.
/// - `OP_REPORT`: `a` rounds must be complete, with nothing more alive than
///   after the warm-up; prints them.
///
/// It returns 0, or `-EINVAL` for a call that makes no sense. A test that goes
/// wrong is a panic.
pub fn sys_reserve(args: [u64; 6]) -> i64 {
    let [op, a, ..] = args;
    match op {
        OP_START => {
            ROUNDS.store(0, Relaxed);
            let now = Live::settled();
            *BEFORE.lock() = Some(now);
        }
        OP_JOIN => return join(),
        OP_END => end(),
        OP_REPORT => report(a),
        _ => return -EINVAL,
    }
    0
}

fn join() -> i64 {
    let (me, cpu) = (current(), this_cpu());
    let Some(parent) = PARENTS.get(cpu).filter(|_| me.allowed() == CpuMask::of(cpu)) else { return -EINVAL };
    assert_eq!(parent.at.load(Relaxed), 0, "reserve: two parents on CPU {cpu}");
    parent.pid.store(me.pid, Relaxed);
    drop(me);
    meet(cpu, JOINED);
    0
}

/// If the running task is one of the two parents: its CPU and its entry. A
/// parent never leaves its CPU.
fn this_parent() -> Option<(usize, &'static Parent)> {
    let (pid, cpu) = (current().pid, this_cpu());
    PARENTS.get(cpu).filter(|parent| parent.pid.load(Relaxed) == pid).map(|parent| (cpu, parent))
}

/// The parent on `cpu`, the caller, is at step `at`. Waits until the other one
/// is, too.
///
/// # Panics
///
/// After [`LIMIT_MS`], for example if the other one got `-ENOMEM` from an early
/// check; or if a spinlock is held.
fn meet(cpu: usize, at: u32) {
    assert_eq!(locks_held(), 0, "reserve: a parent waits with a spinlock");
    PARENTS[cpu].at.store(at, Release);
    let other = &PARENTS[1 - cpu].at;
    if !Deadline::after_ms(LIMIT_MS).wait_until(|| other.load(Acquire) >= at) {
        let there = other.load(Relaxed);
        panic!("reserve: CPU {cpu} waits in vain at step {at}: the other parent is at step {there}");
    }
}

/// In `fork`, after the last early check and before the first page of the copy
/// of `mm`.
///
/// # Panics
///
/// If one copy alone does not fit, or if both do: then this is no test.
pub fn before_copy(mm: &SharedMm) {
    let Some((cpu, parent)) = this_parent() else { return };
    let pages = mm.lock().copy_pages() as u64;
    parent.copy.store(pages, Relaxed);
    parent.tried.store(floor_watch::tried(cpu), Relaxed);
    meet(cpu, CHECKED);
    if cpu == 0 {
        // The other one waits below, so nobody takes a page now.
        let spare = nr_free_pages().saturating_sub(user_floor());
        let [a, b] = [0, 1].map(|cpu: usize| PARENTS[cpu].copy.load(Relaxed));
        assert!(a.max(b) <= spare && spare < a + b, "reserve: copies of {a} and {b} pages with {spare} to spare");
        pr_info!(
            "reserve: both early checks passed: {} pages to spare, for a copy of {} and one of {}",
            spare,
            a,
            b
        );
    }
    meet(cpu, MEASURED);
    let now = mm.lock().copy_pages() as u64;
    assert_eq!(now, pages, "reserve: the memory of the parent on CPU {cpu} has changed");
}

/// In `fork`, after the copy, or after it was refused. Both parents keep what
/// they have got until both are here, so the pages of the first copy are not
/// free again for the second one.
///
/// # Panics
///
/// If this parent has not asked for a single page.
pub fn after_copy() {
    let Some((cpu, parent)) = this_parent() else { return };
    let tried = floor_watch::tried(cpu) - parent.tried.load(Relaxed);
    assert!(tried > 0, "reserve: the parent on CPU {cpu} did not try to copy");
    meet(cpu, COPIED);
}

/// Ends a round. The parents are gone.
///
/// # Panics
///
/// If one of them did not get to the end of its copy, or if no page was
/// refused: then the check of a single page was not needed.
fn end() {
    for (cpu, parent) in PARENTS.iter().enumerate() {
        assert_eq!(parent.at.load(Acquire), COPIED, "reserve: the last step of the parent on CPU {cpu}");
    }
    let refused = floor_watch::refused();
    assert!(refused > REFUSED_BEFORE.load(Relaxed), "reserve: two copies fit, although there was no room for them");
    REFUSED_BEFORE.store(refused, Relaxed);
    for parent in &PARENTS {
        parent.pid.store(0, Relaxed);
        parent.at.store(0, Relaxed);
    }
    ROUNDS.store(ROUNDS.load(Relaxed) + 1, Relaxed);
}

fn report(want: u64) {
    let rounds = ROUNDS.load(Relaxed);
    assert_eq!(rounds, want, "reserve: rounds that are complete");
    let (lowest, floor) = (floor_watch::lowest(), user_floor());
    assert!(lowest >= floor, "reserve: only {lowest} pages were free, {floor} must be");
    let now = Live::settled();
    let before = BEFORE.lock().take();
    if before.as_ref() != Some(&now) {
        panic!("reserve: leak check: before the rounds {before:?}, after them {now:?}");
    }
    pr_info!(
        "reserve: {} rounds complete (two copies at once, at least one refused, never less than {} pages free), leak check OK",
        rounds,
        lowest
    );
}
