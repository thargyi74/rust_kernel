// SPDX-License-Identifier: GPL-2.0-only
//! EEVDF, the fair scheduling class's pick, on a plain list. Linux
//! counterpart: `kernel/sched/fair.c` (`avg_vruntime`, `entity_eligible`,
//! `pick_eevdf`, `update_curr`, `update_deadline`, `place_entity`,
//! `update_entity_lag`, `yield_task_fair`).
//!
//! Every task has a virtual run time `v`, which grows by real run time
//! scaled by `1024 / weight`. `V` is the weighted average of the queued
//! `v`. A task is *eligible* when `v <= V`: it has had no more than its
//! share. Each task asks for a slice; its *deadline* is `v` plus the slice
//! in virtual time. The pick is the eligible task with the earliest
//! deadline. A task that leaves the queue keeps its *lag* `V - v`, and gets
//! it back when it returns.
//!
//! Linux keeps the tasks in an rbtree with running sums. With a few tasks
//! a list is enough: every call scans it (M4 plan, Decision 5). All the
//! tasks are in the list, the running one too; Linux keeps the running one
//! out of the tree but in the sums, which is the same thing for `V`.
//!
//! The times are `u64` nanoseconds that start at 0, so they do not wrap as
//! Linux's may; a placement before 0 is clamped to 0.

use crate::sched::{BASE_SLICE_NS, NICE_0_WEIGHT, TICK_NSEC};
use alloc::vec::Vec;

/// One task's EEVDF state (Linux `struct sched_entity`, cut down).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entity {
    /// From [`crate::sched::nice_to_weight`].
    pub weight: u64,
    /// Virtual run time, in virtual nanoseconds.
    pub vruntime: u64,
    /// `vruntime` at which the current slice ends.
    pub deadline: u64,
    /// `V - vruntime` when it left the queue, clamped.
    pub vlag: i64,
    /// The slice it asks for, in real nanoseconds.
    pub slice: u64,
    /// Real run time so far, in nanoseconds.
    pub sum_exec_runtime: u64,
}

impl Entity {
    /// A new task's entity: the base slice, everything else 0.
    pub fn new(weight: u64) -> Entity {
        Entity { weight, vruntime: 0, deadline: 0, vlag: 0, slice: BASE_SLICE_NS, sum_exec_runtime: 0 }
    }
}

/// Real time `delta` as virtual time for `weight`: `delta * 1024 / weight`
/// (`calc_delta_fair`, `fair.c:303-309`), in `u128`, so it cannot
/// overflow on the way; the result saturates at `u64::MAX`. A weight of 0
/// counts as 1.
pub fn calc_delta_fair(delta: u64, weight: u64) -> u64 {
    let v = u128::from(delta) * u128::from(NICE_0_WEIGHT) / u128::from(weight.max(1));
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Starts a new slice if `e` has used up its current one (`update_deadline`,
/// `fair.c:1289-1312`): the new deadline is one slice of virtual time
/// after `vruntime`. Returns whether it did.
fn update_deadline(e: &mut Entity) -> bool {
    if e.vruntime < e.deadline {
        return false;
    }
    e.deadline = e.vruntime.saturating_add(calc_delta_fair(e.slice, e.weight));
    true
}

/// `v - lag`, clamped to `0..=u64::MAX`.
fn minus_lag(v: u64, lag: i128) -> u64 {
    u64::try_from((i128::from(v) - lag).max(0)).unwrap_or(u64::MAX)
}

/// The sums `V` and eligibility need: the smallest `v` (`v0`),
/// `Σ (v_i - v0) * w_i` and `Σ w_i` (Linux `avg_vruntime` keeps the last
/// two as it goes, relative to `zero_vruntime`).
#[derive(Clone, Copy)]
struct Sums {
    v0: u64,
    key: i128,
    load: i128,
}

impl Sums {
    /// `v0 + (v - v0) * load <= v0 + key`, cross-multiplied
    /// (`vruntime_eligible`, `fair.c:922-949`).
    fn eligible(&self, vruntime: u64) -> bool {
        self.key >= i128::from(vruntime - self.v0) * self.load
    }

    /// `V`, rounded down.
    fn avg(&self) -> u64 {
        self.v0 + u64::try_from(self.key / self.load.max(1)).unwrap_or(0)
    }
}

/// The fair run queue: `(item, entity)` pairs in the order they came.
pub struct FairQueue<T> {
    entries: Vec<(T, Entity)>,
    /// `V` as last worked out by a change to the queue: what `V` is while
    /// the queue is empty (Linux's `zero_vruntime`).
    last_v: u64,
}

impl<T> Default for FairQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FairQueue<T> {
    /// An empty queue, with `V = 0`.
    pub const fn new() -> Self {
        FairQueue { entries: Vec::new(), last_v: 0 }
    }

    /// An empty queue with room for `n` items: up to so many it allocates
    /// nothing.
    pub fn with_capacity(n: usize) -> Self {
        FairQueue { entries: Vec::with_capacity(n), last_v: 0 }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The `i`-th item and its entity.
    pub fn get(&self, i: usize) -> Option<(&T, &Entity)> {
        self.entries.get(i).map(|(t, e)| (t, e))
    }

    /// The index of the first item for which `f` is true.
    pub fn position(&self, mut f: impl FnMut(&T) -> bool) -> Option<usize> {
        self.entries.iter().position(|(t, _)| f(t))
    }

    fn sums(&self) -> Option<Sums> {
        let v0 = self.entries.iter().map(|(_, e)| e.vruntime).min()?;
        let (mut key, mut load) = (0i128, 0i128);
        for (_, e) in &self.entries {
            key += i128::from(e.vruntime - v0) * i128::from(e.weight);
            load += i128::from(e.weight);
        }
        Some(Sums { v0, key, load })
    }

    /// `V`, the weighted average `v` of the queue (`avg_vruntime`,
    /// `fair.c:749`), rounded down; for an empty queue, the last `V`.
    pub fn avg_vruntime(&self) -> u64 {
        self.sums().map_or(self.last_v, |s| s.avg())
    }

    /// Whether the `i`-th entity is eligible: `v <= V`, with no rounding
    /// (`entity_eligible`, `fair.c:967`). `false` for a bad index.
    pub fn eligible(&self, i: usize) -> bool {
        match (self.sums(), self.entries.get(i)) {
            (Some(s), Some((_, e))) => s.eligible(e.vruntime),
            _ => false,
        }
    }

    /// The index to run next (`pick_eevdf`, `fair.c:1187-1256`): the only
    /// entity, or the eligible one with the earliest deadline, the lowest
    /// index on a tie. If none is eligible, which only rounding can cause,
    /// the earliest deadline. `None` for an empty queue.
    pub fn pick(&self) -> Option<usize> {
        if self.entries.len() == 1 {
            return Some(0);
        }
        let s = self.sums()?;
        let deadline = |&i: &usize| self.entries[i].1.deadline;
        let all = 0..self.entries.len();
        all.clone()
            .filter(|&i| s.eligible(self.entries[i].1.vruntime))
            .min_by_key(deadline)
            .or_else(|| all.min_by_key(deadline))
    }

    /// Charges `delta_exec` nanoseconds of run time to the `i`-th entity
    /// (`update_curr`, `fair.c:2223`), and starts its next slice if this
    /// one is used up. Returns `true` then: it should give way.
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn update_curr(&mut self, i: usize, delta_exec: u64) -> bool {
        let e = &mut self.entries[i].1;
        e.sum_exec_runtime = e.sum_exec_runtime.saturating_add(delta_exec);
        e.vruntime = e.vruntime.saturating_add(calc_delta_fair(delta_exec, e.weight));
        let ended = update_deadline(e);
        self.last_v = self.avg_vruntime();
        ended
    }

    /// `sched_yield` for the `i`-th entity (`yield_task_fair`,
    /// `fair.c:10377-10414`): if it is eligible, it gives up the rest of
    /// its slice and gets a new deadline.
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn yield_entity(&mut self, i: usize) {
        if !self.eligible(i) {
            return;
        }
        let e = &mut self.entries[i].1;
        e.vruntime = e.deadline;
        update_deadline(e);
        self.last_v = self.avg_vruntime();
    }

    /// Queues `item` (`place_entity`, `fair.c:6383`): its `v` is `V` minus
    /// its lag, the lag first scaled by `(W + w) / W` so that `V - v` is
    /// still the lag once it is in (W is the queue's weight before it).
    /// Its deadline is one slice later; half a slice for a new task
    /// (`initial`), so that it starts soon.
    pub fn enqueue(&mut self, item: T, mut se: Entity, initial: bool) {
        let v = self.avg_vruntime();
        let mut lag = i128::from(se.vlag);
        if let Some(s) = self.sums()
            && lag != 0
        {
            lag += lag * i128::from(se.weight) / s.load.max(1);
        }
        se.vruntime = minus_lag(v, lag);
        let mut vslice = calc_delta_fair(se.slice, se.weight);
        if initial {
            vslice /= 2;
        }
        se.deadline = se.vruntime.saturating_add(vslice);
        self.entries.push((item, se));
        self.last_v = self.avg_vruntime();
    }

    /// Takes the `i`-th entity out, with its lag `V - v` (`V` with it still
    /// in) clamped to one base slice plus a tick of virtual time
    /// (`update_entity_lag`, `fair.c:862-903`; Linux clamps to the queue's
    /// largest slice, which is the base slice for us).
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn dequeue(&mut self, i: usize) -> (T, Entity) {
        let v = self.avg_vruntime();
        self.last_v = v;
        let e = &mut self.entries[i].1;
        let limit = i128::from(calc_delta_fair(BASE_SLICE_NS + TICK_NSEC, e.weight));
        let vlag = (i128::from(v) - i128::from(e.vruntime)).clamp(-limit, limit);
        e.vlag = i64::try_from(vlag).unwrap_or(if vlag < 0 { i64::MIN } else { i64::MAX });
        self.entries.remove(i)
    }

    /// Queues `item` with `se` as it is, without placing it (tests only).
    #[cfg(test)]
    fn push_raw(&mut self, item: T, se: Entity) {
        self.entries.push((item, se));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::{BASE_SLICE_NS, TICK_NSEC};

    /// An entity of `weight` at `vruntime`, with `deadline`.
    fn se(weight: u64, vruntime: u64, deadline: u64) -> Entity {
        Entity { vruntime, deadline, ..Entity::new(weight) }
    }

    fn index_of(q: &FairQueue<u32>, id: u32) -> usize {
        q.position(|&t| t == id).unwrap()
    }

    #[test]
    fn calc_delta_fair_scales_by_weight() {
        assert_eq!(calc_delta_fair(700_000, 1024), 700_000);
        assert_eq!(calc_delta_fair(700_000, 2048), 350_000);
        assert_eq!(calc_delta_fair(u64::MAX / 2, 1024), u64::MAX / 2);
    }

    #[test]
    fn a_new_entity_has_the_base_slice() {
        let e = Entity::new(1024);
        assert_eq!((e.weight, e.slice, e.vruntime, e.deadline, e.vlag, e.sum_exec_runtime), (1024, BASE_SLICE_NS, 0, 0, 0, 0));
    }

    #[test]
    fn average_and_eligibility() {
        let mut q = FairQueue::new();
        // The eligible one has the later deadline.
        q.push_raw(1, se(1024, 100, 10_000));
        q.push_raw(2, se(3072, 300, 400));
        assert_eq!(q.avg_vruntime(), 250);
        assert!(q.eligible(index_of(&q, 1)));
        assert!(!q.eligible(index_of(&q, 2)));
        assert_eq!(q.pick(), Some(index_of(&q, 1)));
    }

    #[test]
    fn pick_of_one_and_of_none() {
        let mut q = FairQueue::new();
        assert_eq!(q.pick(), None);
        q.push_raw(7, se(1024, 100, 800_000));
        assert_eq!(q.pick(), Some(0));
    }

    #[test]
    fn earliest_deadline_wins_and_ties_go_to_the_lowest_index() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 100, 900));
        q.push_raw(2, se(1024, 100, 500));
        q.push_raw(3, se(1024, 100, 500));
        assert_eq!(q.pick(), Some(index_of(&q, 2)));
    }

    #[test]
    fn new_task_gets_v_and_half_a_slice() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 5000, 705_000));
        q.enqueue(2, Entity::new(1024), true);
        let (_, e) = q.get(index_of(&q, 2)).unwrap();
        assert_eq!(e.vruntime, 5000);
        assert_eq!(e.deadline, 5000 + 350_000);
    }

    #[test]
    fn update_curr_ends_the_slice() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 0, 700_000));
        assert!(q.update_curr(0, 4_000_000));
        let (_, e) = q.get(0).unwrap();
        assert_eq!((e.vruntime, e.deadline, e.sum_exec_runtime), (4_000_000, 4_700_000, 4_000_000));
        assert!(!q.update_curr(0, 100_000));
        let (_, e) = q.get(0).unwrap();
        assert_eq!((e.vruntime, e.deadline), (4_100_000, 4_700_000));
    }

    #[test]
    fn lag_is_clamped() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 0, 700_000));
        q.push_raw(2, se(1024, 100_000_000, 100_700_000));
        let (id, e) = q.dequeue(index_of(&q, 1));
        assert_eq!(id, 1);
        assert_eq!(e.vlag, (BASE_SLICE_NS + TICK_NSEC) as i64);
        assert_eq!(e.vlag, 4_700_000);
        let (_, e) = q.dequeue(0);
        assert_eq!(e.vlag, 0);
        assert!(q.is_empty());
    }

    #[test]
    fn lag_survives_sleep() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(3121, 1_000_000, 2_000_000));
        q.push_raw(2, se(1024, 2_000_000, 3_000_000));
        q.push_raw(3, se(1024, 3_000_000, 4_000_000));
        let v = q.avg_vruntime();
        let (id, e) = q.dequeue(index_of(&q, 1));
        let lag = e.vlag;
        assert_eq!(lag, v as i64 - 1_000_000);
        q.enqueue(id, e, false);
        let (_, e) = q.get(index_of(&q, 1)).unwrap();
        let after = q.avg_vruntime() as i64 - e.vruntime as i64;
        assert!((after - lag).abs() <= 1, "lag {lag} became {after}");
    }

    #[test]
    fn an_empty_queue_keeps_the_last_average() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 9_000_000, 9_700_000));
        let (id, e) = q.dequeue(0);
        assert_eq!(q.avg_vruntime(), 9_000_000);
        q.enqueue(id, e, false);
        assert_eq!(q.get(0).unwrap().1.vruntime, 9_000_000);
    }

    #[test]
    fn a_queue_with_room_does_not_grow() {
        let mut q = FairQueue::with_capacity(32);
        let room = q.entries.capacity();
        assert!(room >= 32);
        for id in 0..32 {
            q.enqueue(id, Entity::new(1024), true);
        }
        assert_eq!((q.len(), q.entries.capacity()), (32, room));
    }

    /// Runs `ticks` ticks of 4 ms on two entities of the given weights, the
    /// one `pick` chooses getting each tick, and returns their run times.
    fn share(w1: u64, w2: u64, ticks: u32) -> (u64, u64) {
        let mut q = FairQueue::new();
        q.enqueue(1, Entity::new(w1), true);
        q.enqueue(2, Entity::new(w2), true);
        for _ in 0..ticks {
            let i = q.pick().unwrap();
            q.update_curr(i, TICK_NSEC);
        }
        let run = |id| q.get(index_of(&q, id)).unwrap().1.sum_exec_runtime;
        (run(1), run(2))
    }

    #[test]
    fn two_nice_0_tasks_share_equally() {
        let (a, b) = share(1024, 1024, 1000);
        assert_eq!(a + b, 1000 * TICK_NSEC);
        assert!(a.abs_diff(b) <= TICK_NSEC, "{a} vs {b}");
    }

    #[test]
    fn weight_sets_the_share() {
        let (light, heavy) = share(1024, 3121, 1000);
        let ratio = heavy as f64 / light as f64;
        let want = 3121.0 / 1024.0;
        assert!((ratio - want).abs() / want < 0.05, "ratio {ratio}, want {want}");
    }

    #[test]
    fn yield_moves_the_deadline() {
        let mut q = FairQueue::new();
        q.push_raw(1, se(1024, 1000, 701_000));
        q.push_raw(2, se(1024, 1000, 901_000));
        q.yield_entity(0);
        let (_, e) = q.get(0).unwrap();
        assert_eq!((e.vruntime, e.deadline), (701_000, 1_401_000));
        // Not eligible now (it is ahead of the average): a second yield
        // changes nothing.
        assert!(!q.eligible(0));
        q.yield_entity(0);
        assert_eq!(q.get(0).unwrap().1.vruntime, 701_000);
    }
}
