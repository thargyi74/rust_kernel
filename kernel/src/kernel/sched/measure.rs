// SPDX-License-Identifier: GPL-2.0-only
//! What the scheduler costs, for `cargo xtask measure` (M7 plan, Task 14): the
//! time of a task switch and of the page table's part in it, from a wake-up to
//! the first instruction of the task, and to the lock of a run queue. Only the
//! feature `measure` calls this. It counts from the start of PID 1's program to
//! the power-off, which prints the table. Linux counterpart: none; `perf sched
//! latency` and the `sched:sched_wakeup` and `sched_switch` events tell the
//! same.
//!
//! Each CPU writes only its own numbers, with interrupts masked, so plain loads
//! and stores are enough. The counter is the same on all CPUs.

use crate::kernel::task::Task;
use crate::pr_info;
use crate::time::tick_common::counter_rate;
use crate::time::sched_clock;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use foundation::mm::user_pt::take_table_ticks;
use foundation::per_cpu;
use foundation::smp::{PerCpu, this_cpu};
use foundation::time::read_counter;
use klib::histogram::{BUCKETS, bucket_of, percentile};

/// What is measured. The numbers are the places in [`NAMES`].
#[derive(Clone, Copy)]
enum Kind {
    /// Two looks at the counter, one after the other.
    Nothing = 0,
    /// From the start of `schedule()` to the end of the switch: with another
    /// page table, so with a flush of the TLB, or with the same one.
    SwitchTable = 1,
    Switch = 2,
    /// The page table's part of it: the load, the flush and the barriers.
    Table = 3,
    /// From a wake-up until the task runs, on the CPU of the waker or on
    /// another one, which had nothing to do or was busy.
    WakeHereIdle = 4,
    WakeHereBusy = 5,
    WakeThereIdle = 6,
    WakeThereBusy = 7,
    /// To get the lock of a run queue, with the wait for its holder.
    RunQueueLock = 8,
}

const NAMES: [&str; 9] = [
    "two looks at the counter",
    "switch with another page table",
    "switch with the same page table",
    "page table and TLB flush in a switch",
    "wake-up, same CPU, idle",
    "wake-up, same CPU, busy",
    "wake-up, other CPU, idle",
    "wake-up, other CPU, busy",
    "run-queue lock",
];

/// All times of one kind, in ticks of the counter.
struct Times {
    counts: [AtomicU32; BUCKETS],
    max: AtomicU32,
    /// `sched_clock()` when the longest one ended.
    max_at: AtomicU64,
}

impl Times {
    const fn new() -> Times {
        Times { counts: [const { AtomicU32::new(0) }; BUCKETS], max: AtomicU32::new(0), max_at: AtomicU64::new(0) }
    }
}

static TIMES: PerCpu<[Times; NAMES.len()]> = per_cpu!([const { Times::new() }; NAMES.len()]);
static COUNTING: AtomicBool = AtomicBool::new(false);
/// When this CPU's last `schedule()` started.
static SWITCH_START: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// The stamp (see [`woken`]) of the task that this CPU has picked last.
static PICKED: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

/// Counts the time from `start` to `end`. The caller has masked IRQs.
fn record(kind: Kind, start: u64, end: u64) {
    record_ticks(kind, end.saturating_sub(start));
}

fn record_ticks(kind: Kind, ticks: u64) {
    if !COUNTING.load(Relaxed) {
        return;
    }
    let times = &TIMES.this()[kind as usize];
    let ticks = u32::try_from(ticks).unwrap_or(u32::MAX);
    let count = &times.counts[bucket_of(ticks)];
    count.store(count.load(Relaxed).saturating_add(1), Relaxed);
    if ticks > times.max.load(Relaxed) {
        times.max.store(ticks, Relaxed);
        times.max_at.store(sched_clock(), Relaxed);
    }
}

/// `schedule()` starts, with IRQs masked.
pub fn switch_starts() {
    take_table_ticks();
    SWITCH_START.this().store(read_counter(), Relaxed);
}

/// `schedule()` has picked `next`, under the lock of the run queue.
pub fn picked(next: &Task) {
    PICKED.this().store(next.woken.load(Relaxed), Relaxed);
    next.woken.store(0, Relaxed);
}

/// The switch is over, on the stack of the task that runs now, with IRQs
/// masked.
pub fn switch_ends() {
    let now = read_counter();
    record(Kind::Nothing, now, read_counter());
    let start = SWITCH_START.this().load(Relaxed);
    match take_table_ticks() {
        0 => record(Kind::Switch, start, now),
        ticks => {
            record(Kind::SwitchTable, start, now);
            record_ticks(Kind::Table, ticks);
        }
    }
    let stamp = PICKED.this().load(Relaxed);
    PICKED.this().store(0, Relaxed);
    let kind = match stamp & 7 {
        1 => Kind::WakeHereIdle,
        2 => Kind::WakeHereBusy,
        3 => Kind::WakeThereIdle,
        4 => Kind::WakeThereBusy,
        // It was not asleep.
        _ => return,
    };
    record(kind, stamp >> 3, now);
}

/// This CPU wakes `t`, and queues it on CPU `to`, which is `idle` or not. Under
/// the lock of the queue that `t` belonged to. The stamp is the time, and the
/// kind of the wake-up in its 3 low bits.
pub fn woken(t: &Task, to: usize, idle: bool) {
    let kind = match (to == this_cpu(), idle) {
        (true, true) => 1,
        (true, false) => 2,
        (false, true) => 3,
        (false, false) => 4,
    };
    t.woken.store((read_counter() << 3) | kind, Relaxed);
}

/// This CPU has the lock of a run queue, for which it asked at `start`. IRQs
/// were masked all the time.
pub fn run_queue_locked(start: u64) {
    record(Kind::RunQueueLock, start, read_counter());
}

/// From now on, the times count.
pub fn start() {
    COUNTING.store(true, Relaxed);
}

/// Ends the count, and prints a line for each kind of time.
pub fn report() {
    COUNTING.store(false, Relaxed);
    let rate = u128::from(counter_rate());
    let ns = |ticks: u32| u128::from(ticks) * 1_000_000_000 / rate;
    pr_info!("measure: {:<37}{:>9}{:>10}{:>10}{:>12}", "times in ns", "count", "median", "95%", "max");
    for (kind, name) in NAMES.iter().enumerate() {
        let all = move || TIMES.iter().map(move |times| &times[kind]);
        let counts: [u64; BUCKETS] =
            core::array::from_fn(|i| all().map(|times| u64::from(times.counts[i].load(Relaxed))).sum());
        let (Some(median), Some(high)) = (percentile(&counts, 50), percentile(&counts, 95)) else {
            pr_info!("measure: {:<37}{:>9}", name, 0);
            continue;
        };
        let (mut max, mut cpu, mut at) = (0, 0, 0);
        for (i, times) in all().enumerate() {
            if times.max.load(Relaxed) > max {
                (max, cpu, at) = (times.max.load(Relaxed), i, times.max_at.load(Relaxed));
            }
        }
        // A bucket's end can lie above the longest time.
        let (median, high) = (median.min(max), high.min(max));
        let total: u64 = counts.iter().sum();
        pr_info!(
            "measure: {:<37}{:>9}{:>10}{:>10}{:>12} (CPU {}, at {} ms)",
            name, total, ns(median), ns(high), ns(max), cpu, at / 1_000_000
        );
    }
}
