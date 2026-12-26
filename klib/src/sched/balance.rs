// SPDX-License-Identifier: GPL-2.0-only
//! On which CPU a task runs. Linux counterpart: `kernel/sched/fair.c`
//! (`select_idle_sibling`, `sched_balance_find_dst_cpu`,
//! `sched_balance_newidle`), without its scheduling domains: every CPU of
//! our machine is as near as every other one.

use core::cmp::Reverse;

use crate::cpumask::{CpuMask, NR_CPUS};

/// How many tasks each CPU has to run, with the one that runs now. 0 is
/// an idle CPU. The numbers are read without a lock, so they are hints.
pub type Load = [u32; NR_CPUS];

fn load_of(load: &Load, cpu: usize) -> u32 {
    load.get(cpu).copied().unwrap_or(u32::MAX)
}

/// The CPU for a task that wakes up: its last one if that is idle, because
/// its data may still be in that CPU's cache; else an idle one; else its
/// last one again. If it may not use its last one, the emptiest.
///
/// # Panics
/// If `usable` is empty: then the task could never run again.
pub fn select_cpu_wake(last: usize, usable: CpuMask, load: &Load) -> usize {
    let idle = |cpu: usize| load_of(load, cpu) == 0;
    if usable.contains(last) && idle(last) {
        return last;
    }
    if let Some(cpu) = usable.iter().find(|&cpu| idle(cpu)) {
        return cpu;
    }
    if usable.contains(last) { last } else { emptiest(usable, load) }
}

/// The CPU for a new task: the emptiest one. If several are, `this` one,
/// where its parent runs.
///
/// # Panics
/// If `usable` is empty.
pub fn select_cpu_new(this: usize, usable: CpuMask, load: &Load) -> usize {
    let cpu = emptiest(usable, load);
    if usable.contains(this) && load_of(load, this) == load_of(load, cpu) { this } else { cpu }
}

/// The lowest number among the CPUs with the lowest load.
fn emptiest(usable: CpuMask, load: &Load) -> usize {
    usable.iter().min_by_key(|&cpu| load_of(load, cpu)).expect("a task that may run on no CPU")
}

/// The CPU from which `this` idle CPU should take a task: the fullest one,
/// if it has a task more than the one that it runs.
pub fn busiest(this: usize, online: CpuMask, load: &Load) -> Option<usize> {
    online
        .without(this)
        .iter()
        .filter(|&cpu| load_of(load, cpu) >= 2)
        .min_by_key(|&cpu| Reverse(load_of(load, cpu)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOUR: CpuMask = CpuMask::of(0).with(1).with(2).with(3);

    /// The load of CPUs 0 to 3. The others look idle, and must not matter.
    fn load(four: [u32; 4]) -> Load {
        let mut load = [0; NR_CPUS];
        load[..4].copy_from_slice(&four);
        load
    }

    #[test]
    fn wake_prefers_last_then_idle() {
        assert_eq!(select_cpu_wake(2, FOUR, &load([0, 0, 0, 0])), 2);
        assert_eq!(select_cpu_wake(2, FOUR, &load([1, 0, 1, 0])), 1);
        assert_eq!(select_cpu_wake(2, FOUR, &load([1, 1, 5, 1])), 2, "all are busy");
    }

    #[test]
    fn wake_stays_inside_the_mask() {
        let not_2 = FOUR.without(2);
        assert_eq!(select_cpu_wake(2, not_2, &load([3, 2, 0, 1])), 3, "the emptiest");
        assert_eq!(select_cpu_wake(2, not_2, &load([3, 0, 0, 0])), 1, "the lowest idle one");
        assert_eq!(select_cpu_wake(0, CpuMask::of(0), &load([9, 0, 0, 0])), 0, "held on CPU 0");
    }

    #[test]
    fn new_goes_to_the_emptiest() {
        assert_eq!(select_cpu_new(0, FOUR, &load([2, 1, 1, 0])), 3);
        assert_eq!(select_cpu_new(2, FOUR, &load([1, 1, 1, 1])), 2, "a tie stays here");
        assert_eq!(select_cpu_new(0, FOUR, &load([2, 1, 1, 1])), 1, "a tie of others: the lowest");
        let low = CpuMask::of(0).with(1);
        assert_eq!(select_cpu_new(3, low, &load([2, 1, 0, 0])), 1);
        assert_eq!(select_cpu_new(3, low, &load([1, 1, 1, 1])), 0, "`this` is not allowed");
    }

    #[test]
    fn busiest_needs_two() {
        assert_eq!(busiest(3, FOUR, &load([1, 1, 1, 0])), None);
        assert_eq!(busiest(0, FOUR, &load([1, 3, 3, 0])), Some(1));
        assert_eq!(busiest(0, FOUR, &load([9, 1, 1, 1])), None, "its own load does not count");
        assert_eq!(busiest(0, FOUR.without(2), &load([0, 2, 7, 1])), Some(1), "CPU 2 is offline");
    }

    #[test]
    #[should_panic(expected = "a task that may run on no CPU")]
    fn no_usable_cpu_panics() {
        select_cpu_new(0, CpuMask::EMPTY, &load([0; 4]));
    }
}
