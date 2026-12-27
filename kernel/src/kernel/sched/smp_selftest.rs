// SPDX-License-Identifier: GPL-2.0-only
//! Scheduler self-tests for several CPUs, for the scenarios `smp` and
//! `smp-8`. Linux counterpart: none exactly; the forced races are the
//! ones that `try_to_wake_up` (`kernel/sched/core.c:4274`) explains in its
//! comments.
//!
//! A race that comes once in many boots is no test. So [`in_switch`],
//! [`in_move`] and [`in_wake`] hold a CPU in the middle of a switch, of a move
//! and of a wake-up, until another CPU has done what must not go wrong there.
//! Every wait has a limit by the hardware counter, and nobody waits with a run
//! queue locked.

use super::core::{
    cond_resched, current, current_runtime_ns, loads, moves_left, schedule, set_cpus_allowed_current,
    set_current_state, times_queued, wake_up_process,
};
use super::idle::idle_loops;
use super::kernel_thread_on;
use crate::kernel::exit::{do_exit, kernel_wait};
use crate::kernel::locking::mutex::Mutex;
use crate::kernel::smp::Deadline;
use crate::kernel::task::{Pid, Task, TaskState};
use crate::pr_info;
use crate::time::tick_common::jiffies;
use crate::time::timer::sleep_until;
use alloc::sync::Arc;
use core::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use foundation::smp::{online, reschedules, this_cpu};
use foundation::sync::SpinLock;
use klib::cpumask::CpuMask;
use klib::process::WaitFor;
use klib::sched::balance::select_cpu_wake;
use klib::time::HZ;

/// How long a CPU waits for the next step of another one.
const LIMIT_MS: u64 = 5000;

/// Runs them all. From PID 1, on CPU 0.
///
/// # Panics
///
/// If one fails, or with fewer than four CPUs.
pub fn smp_sched_selftest() {
    assert!(online().count() >= 4, "smp scheduler self-test: it needs four CPUs, online: {}", online());
    lock_selftest();
    wake_selftest();
    // Before the pairs that move: they may meet the same races by chance.
    forced_wake_selftest();
    moving_wake_selftest();
    balance_selftest();
    pull_selftest();
    mutex_selftest();
}

/// Starts `f(arg)` as a child of the running task, on the CPUs of `cpus`.
fn start(cpus: CpuMask, f: fn(usize), arg: usize, comm: &str) -> Pid {
    kernel_thread_on(cpus, f, arg, comm, current().pid)
        .unwrap_or_else(|e| panic!("smp scheduler self-test: no thread {comm}: {e}"))
}

/// Waits until `n` children have exited, all with 0.
fn reap(n: usize) {
    for _ in 0..n {
        match kernel_wait(WaitFor::Any) {
            Ok((_, 0)) => {}
            other => panic!("smp scheduler self-test: kernel_wait gave {other:?}"),
        }
    }
}

/// Sleeps for `ticks` ticks. PID 1 waits like this, because a busy one would
/// take CPU 0 from the threads that it watches.
fn sleep_ticks(ticks: u64) {
    let end = jiffies() + ticks;
    loop {
        // Before the look at the time, so that a tick after it still wakes
        // us.
        set_current_state(TaskState::Interruptible);
        if jiffies() >= end {
            set_current_state(TaskState::Running);
            return;
        }
        // No signal ends this: the loop looks at the time again.
        let _ = sleep_until(Some(end));
    }
}

/// One more, for a counter with one writer.
fn count(n: &AtomicU32) {
    n.store(n.load(Relaxed) + 1, Relaxed);
}

/// Waits until `step` is `want`. Acquire: then this CPU sees all that the
/// other one wrote before the step.
fn wait_for(step: &AtomicU32, want: u32, test: &str) {
    if !Deadline::after_ms(LIMIT_MS).wait_until(|| step.load(Acquire) == want) {
        panic!("{test}: CPU {} waited in vain for step {want}, it is still {}", this_cpu(), step.load(Relaxed));
    }
}

// --- A held lock, and `try_lock` ---

/// Each round takes two tickets.
const LOCK_ROUNDS: u32 = 32;
/// How many tickets a lock has.
const TICKETS: u32 = 1 << 16;
static CONTENDED: SpinLock<u32> = SpinLock::new(0);
/// `4 * round` and: 1, the lock is held; 2, `try_lock` has failed; 3, the lock
/// is free; 4, it was taken again.
static LOCK_STEP: AtomicU32 = AtomicU32::new(0);
const LOCK_TEST: &str = "spinlock contention self-test";

/// CPU 1 holds a lock until CPU 2 has failed to take it with `try_lock`, which
/// must not wait. Then the lock is free, and CPU 2 must get it. The tickets
/// wrap in the middle of the rounds.
fn lock_selftest() {
    start(CpuMask::of(1), lock_holder, 0, "lock-holder");
    start(CpuMask::of(2), lock_trier, 0, "lock-trier");
    reap(2);
    assert_eq!(*CONTENDED.lock(), 2 * LOCK_ROUNDS, "{LOCK_TEST}: lost an update");
    pr_info!("rust_kernel: {} OK ({} rounds, over the wrap of the tickets)", LOCK_TEST, LOCK_ROUNDS);
}

fn lock_holder(_: usize) {
    for _ in 0..TICKETS - LOCK_ROUNDS {
        drop(CONTENDED.lock());
    }
    for round in 0..LOCK_ROUNDS {
        let mut held = CONTENDED.lock();
        *held += 1;
        LOCK_STEP.store(4 * round + 1, Release);
        wait_for(&LOCK_STEP, 4 * round + 2, LOCK_TEST);
        drop(held);
        LOCK_STEP.store(4 * round + 3, Release);
        wait_for(&LOCK_STEP, 4 * round + 4, LOCK_TEST);
    }
    do_exit(0)
}

fn lock_trier(_: usize) {
    for round in 0..LOCK_ROUNDS {
        wait_for(&LOCK_STEP, 4 * round + 1, LOCK_TEST);
        assert!(CONTENDED.try_lock().is_none(), "{LOCK_TEST}: round {round}: took the lock of another CPU");
        LOCK_STEP.store(4 * round + 2, Release);
        wait_for(&LOCK_STEP, 4 * round + 3, LOCK_TEST);
        match CONTENDED.try_lock() {
            Some(mut held) => *held += 1,
            None => panic!("{LOCK_TEST}: round {round}: the lock is not free again"),
        }
        LOCK_STEP.store(4 * round + 4, Release);
    }
    do_exit(0)
}

// --- Wake-ups between CPUs ---

const PAIRS: usize = 4;
/// How many turns each thread has.
const TURNS: u32 = 10_000;
/// How long a pair may stand still.
const STUCK_TICKS: u64 = 5 * HZ;
/// The threads: pair `p` is `2 * p` and `2 * p + 1`.
static PLAYERS: [SpinLock<Option<Arc<Task>>>; 2 * PAIRS] = [const { SpinLock::new(None) }; 2 * PAIRS];
/// Each pair's turn number. The first thread has the even ones.
static TURN: [AtomicU32; PAIRS] = [const { AtomicU32::new(0) }; PAIRS];
/// How many turns each thread had. One writer each.
static HAD: [AtomicU32; 2 * PAIRS] = [const { AtomicU32::new(0) }; 2 * PAIRS];

/// The CPU of a thread: the two of a pair are neighbours, and each of the
/// four CPUs has two threads.
fn cpu_of_player(i: usize) -> usize {
    (i / 2 + i % 2) % 4
}

/// A thread that may move does it itself, too, after so many turns.
const MOVE_EVERY: u32 = 100;
/// How often each thread woke up on another CPU than it fell asleep on. One
/// writer each.
static WOKE_ELSEWHERE: [AtomicU32; 2 * PAIRS] = [const { AtomicU32::new(0) }; 2 * PAIRS];

/// Four pairs of threads, each thread held on one CPU, and the two of a pair
/// on different ones.
fn wake_selftest() {
    wake_pass(false);
    pr_info!("rust_kernel: wake-up self-test OK ({} pairs, {} turns)", PAIRS, turns_had());
}

/// The same pairs, but all may run anywhere: wake-ups, idle CPUs that take
/// work, and threads that move themselves meet by chance.
fn moving_wake_selftest() {
    wake_pass(true);
    let elsewhere: u32 = WOKE_ELSEWHERE.iter().map(|n| n.load(Relaxed)).sum();
    assert!(elsewhere > 0, "wake-up self-test: no thread ever woke up on another CPU");
    pr_info!(
        "rust_kernel: wake-up self-test OK ({} pairs that move, {} turns), {} times on another CPU",
        PAIRS,
        turns_had(),
        elsewhere
    );
}

fn turns_had() -> u32 {
    HAD.iter().map(|had| had.load(Relaxed)).sum()
}

/// The threads of each pair pass a turn back and forth; who has no turn
/// sleeps. One lost wake-up, and the pair stands still for good.
fn wake_pass(moves: bool) {
    for n in TURN.iter().chain(&HAD) {
        n.store(0, Relaxed);
    }
    for i in 0..2 * PAIRS {
        if moves {
            start(online(), moving_player, i, "wake-pair");
        } else {
            start(CpuMask::of(cpu_of_player(i)), player, i, "wake-pair");
        }
    }
    let mut seen = [(0, jiffies()); PAIRS];
    loop {
        sleep_ticks(HZ / 10);
        for (p, (last, since)) in seen.iter_mut().enumerate() {
            let turn = TURN[p].load(Relaxed);
            if turn != *last {
                (*last, *since) = (turn, jiffies());
            } else if turn < 2 * TURNS && jiffies() - *since >= STUCK_TICKS {
                let at = |i: usize| PLAYERS[i].lock().as_ref().map(|t| (t.state(), t.cpu()));
                let (a, b) = (at(2 * p), at(2 * p + 1));
                panic!("wake-up self-test: no progress: pair {p} stands still at turn {turn}: {a:?} and {b:?}");
            }
        }
        if seen.iter().all(|&(turn, _)| turn == 2 * TURNS) {
            break;
        }
    }
    reap(2 * PAIRS);
    for (i, had) in HAD.iter().enumerate() {
        assert_eq!(had.load(Relaxed), TURNS, "wake-up self-test: the turns of thread {i}");
        let task = PLAYERS[i].lock().take();
        drop(task);
    }
    assert_eq!(moves_left(), 0, "wake-up self-test: tasks that never arrived");
}

fn player(i: usize) {
    play(i, false)
}

fn moving_player(i: usize) {
    play(i, true)
}

fn play(i: usize, moves: bool) -> ! {
    *PLAYERS[i].lock() = Some(current());
    let turn = &TURN[i / 2];
    let other = loop {
        let other = PLAYERS[i ^ 1].lock().clone();
        if let Some(other) = other {
            break other;
        }
        cond_resched();
    };
    for n in 0..TURNS {
        let now = loop {
            // Before the look at the turn, so that a wake-up after it is not
            // lost.
            set_current_state(TaskState::Interruptible);
            let now = turn.load(Acquire);
            if now as usize % 2 == i % 2 {
                break now;
            }
            let cpu = this_cpu();
            schedule();
            if this_cpu() != cpu {
                count(&WOKE_ELSEWHERE[i]);
            }
        };
        set_current_state(TaskState::Running);
        if moves && n.is_multiple_of(MOVE_EVERY) {
            // The other one may still be in its wake-up of this thread.
            set_cpus_allowed_current(CpuMask::of((n / MOVE_EVERY) as usize % 4));
            set_cpus_allowed_current(online());
        }
        count(&HAD[i]);
        turn.store(now + 1, Release);
        wake_up_process(&other);
    }
    // `do_exit` never returns, so nothing drops it there.
    drop(other);
    do_exit(0)
}

// --- Three races, forced ---

const FORCED_ROUNDS: u32 = 100;
const FORCED_TEST: &str = "forced wake-up self-test";

/// The steps of a round. [`STEP`] holds `STEPS * round` plus one of them.
const STEPS: u32 = 16;
/// The sleeper is about to sleep: hold CPU 0 in the switch away from it.
const ARM_SWITCH: u32 = 1;
/// CPU 0 stands in that switch.
const IN_SWITCH: u32 = 2;
/// CPU 2 has woken the sleeper, and seen on which CPU.
const CHOSEN: u32 = 3;
/// The sleeper is about to sleep: hold the CPU that moves it.
const ARM_MOVE: u32 = 4;
/// CPU 2 has taken the sleeper from CPU 0, and not given it to CPU 1 yet.
const IN_MOVE: u32 = 5;
/// CPU 3 has tried to wake it, too.
const SECOND_WAKE: u32 = 6;
/// The sleeper runs on CPU 0: hold the CPU that wakes it.
const ARM_WAKE: u32 = 7;
/// CPU 2 has read that the sleeper belongs to CPU 0, and not locked its queue
/// yet.
const IN_WAKE: u32 = 8;
/// The sleeper belongs to CPU 1 now, and is about to sleep there.
const MOVED: u32 = 9;
/// CPU 2 has woken it.
const WOKEN_THERE: u32 = 10;

static STEP: AtomicU32 = AtomicU32::new(0);
/// What the sleeper waits for: the step at which it went to sleep.
static WOKEN: AtomicU32 = AtomicU32::new(0);
static SLEEPER: SpinLock<Option<Arc<Task>>> = SpinLock::new(None);
/// Its PID; 0 while there is none.
static SLEEPER_PID: AtomicU32 = AtomicU32::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
/// How often each race was checked. One writer each.
static IN_SWITCH_SEEN: AtomicU32 = AtomicU32::new(0);
static IN_MOVE_SEEN: AtomicU32 = AtomicU32::new(0);
static IN_WAKE_SEEN: AtomicU32 = AtomicU32::new(0);

/// The sleeper may run on CPUs 0 and 1. CPU 0 always has a busy task, so CPU
/// 1, which is idle, is the better place for it.
///
/// - **A wake-up during a switch.** CPU 0 has taken the sleeper out of its
///   queue, but has not saved its registers. CPU 2 wakes it. It must stay on
///   CPU 0: on CPU 1 it would run with old registers, on a stack that CPU 0
///   still uses. For the same reason CPU 1, which looks for work at each tick,
///   must not take it.
/// - **Two wake-ups during a move.** The sleeper is fully asleep, and CPU 2
///   wakes it, for CPU 1. In the middle of the move CPU 3 wakes it again.
///   That must do nothing: the task may be queued only once.
/// - **A wake-up with an old CPU number.** CPU 2 reads that the sleeper belongs
///   to CPU 0. Before it has that queue's lock, the sleeper goes to CPU 1 and
///   says there that it will sleep. CPU 2 must see under the lock that the
///   number is old, and look again: the task is queued on CPU 1.
fn forced_wake_selftest() {
    start(CpuMask::of(0), busy, 0, "wake-busy");
    start(CpuMask::of(2), waker, 0, "wake-first");
    start(CpuMask::of(3), second_waker, 0, "wake-second");
    start(CpuMask::of(0), sleeper, 0, "wake-sleeper");
    reap(4);
    SLEEPER_PID.store(0, Relaxed);
    let task = SLEEPER.lock().take();
    drop(task);
    let [switches, moves, olds] = [&IN_SWITCH_SEEN, &IN_MOVE_SEEN, &IN_WAKE_SEEN].map(|seen| seen.load(Relaxed));
    assert_eq!([switches, moves, olds], [FORCED_ROUNDS; 3], "{FORCED_TEST}: races that were seen");
    assert_eq!(moves_left(), 0, "{FORCED_TEST}: tasks that never arrived");
    pr_info!(
        "rust_kernel: {} OK ({} during a switch, {} during a move, {} with an old CPU number)",
        FORCED_TEST,
        switches,
        moves,
        olds
    );
}

/// Keeps CPU 0 from being idle.
fn busy(_: usize) {
    while !STOP.load(Acquire) {
        cond_resched();
    }
    do_exit(0)
}

fn sleeper(_: usize) {
    SLEEPER_PID.store(current().pid, Relaxed);
    *SLEEPER.lock() = Some(current());
    for round in 0..FORCED_ROUNDS {
        go_to_cpu_0();
        sleep_once(STEPS * round + ARM_SWITCH);
        go_to_cpu_0();
        sleep_once(STEPS * round + ARM_MOVE);
        assert_eq!(this_cpu(), 1, "{FORCED_TEST}: round {round}: the CPU after the move");
        go_to_cpu_0();
        move_during_wake(STEPS * round);
    }
    STOP.store(true, Release);
    do_exit(0)
}

/// Moves the running task to CPU 0, then allows CPU 1 again.
fn go_to_cpu_0() {
    set_cpus_allowed_current(CpuMask::of(0));
    set_cpus_allowed_current(CpuMask::of(0).with(1));
    assert_eq!(this_cpu(), 0, "{FORCED_TEST}: the CPU of a task that may run on CPU 0 only");
}

/// Sleeps until [`WOKEN`] is `step`. One wake-up must be enough for that, and
/// must run the task once.
fn sleep_once(step: u32) {
    STEP.store(step, Release);
    let mut slept = 0;
    loop {
        set_current_state(TaskState::Interruptible);
        if WOKEN.load(Acquire) == step {
            break;
        }
        schedule();
        slept += 1;
    }
    set_current_state(TaskState::Running);
    assert_eq!(slept, 1, "{FORCED_TEST}: how often the sleeper ran for one wake-up, step {step}");
}

/// The sleeper's part of the third race. It does not sleep in the end: the
/// wake-up comes while it is still queued.
fn move_during_wake(step: u32) {
    STEP.store(step + ARM_WAKE, Release);
    wait_for(&STEP, step + IN_WAKE, FORCED_TEST);
    set_cpus_allowed_current(CpuMask::of(1));
    set_cpus_allowed_current(CpuMask::of(0).with(1));
    set_current_state(TaskState::Interruptible);
    STEP.store(step + MOVED, Release);
    wait_for(&STEP, step + WOKEN_THERE, FORCED_TEST);
    let state = current().state();
    assert_eq!(state, TaskState::Running, "{FORCED_TEST}: step {step}: the state after the wake-up");
}

fn sleeping_task() -> Arc<Task> {
    let task = SLEEPER.lock().clone();
    task.unwrap_or_else(|| panic!("{FORCED_TEST}: no sleeper"))
}

/// On CPU 2: the first wake-up of each race.
fn waker(_: usize) {
    for round in 0..FORCED_ROUNDS {
        let step = STEPS * round;
        wait_for(&STEP, step + IN_SWITCH, FORCED_TEST);
        let task = sleeping_task();
        assert!(task.thread.on_cpu(), "{FORCED_TEST}: round {round}: CPU 0 has left the sleeper already");
        // Without the rule, the wake-up would choose CPU 1: it is idle, once
        // a thread of the last test has left it.
        let better = || select_cpu_wake(0, task.allowed().and(online()), &loads()) == 1;
        let idle = Deadline::after_ms(LIMIT_MS).wait_until(better);
        assert!(idle, "{FORCED_TEST}: round {round}: CPU 1 is not the better one, loads {:?}", loads());
        WOKEN.store(step + ARM_SWITCH, Release);
        assert!(wake_up_process(&task), "{FORCED_TEST}: round {round}: the sleeper was awake");
        let chosen = task.cpu();
        assert_eq!(chosen, Some(0), "{FORCED_TEST}: round {round}: the CPU of a wake-up during a switch");
        assert!(!wake_up_process(&task), "{FORCED_TEST}: round {round}: it was woken twice");
        // One round of the idle loop may have begun before the wake-up, and
        // the last one may not have reached `schedule()` yet.
        let loops = idle_loops(1);
        let looked = Deadline::after_ms(LIMIT_MS).wait_until(|| idle_loops(1) >= loops + 3);
        assert!(looked, "{FORCED_TEST}: round {round}: CPU 1 does not look for work");
        assert_eq!(task.cpu(), Some(0), "{FORCED_TEST}: round {round}: CPU 1 took it during the switch");
        assert_eq!(times_queued(&task), 1, "{FORCED_TEST}: round {round}: in how many queues it is");
        count(&IN_SWITCH_SEEN);
        STEP.store(step + CHOSEN, Release);

        wait_for(&STEP, step + ARM_MOVE, FORCED_TEST);
        // CPU 0 must have saved its registers.
        let asleep = || task.state() == TaskState::Interruptible && !task.thread.on_cpu() && times_queued(&task) == 0;
        assert!(Deadline::after_ms(LIMIT_MS).wait_until(asleep), "{FORCED_TEST}: round {round}: it does not sleep");
        let interrupts = reschedules(1);
        WOKEN.store(step + ARM_MOVE, Release);
        assert!(wake_up_process(&task), "{FORCED_TEST}: round {round}: the sleeper was awake");
        // A tick would wake CPU 1 too, but later.
        let interrupted = Deadline::after_ms(LIMIT_MS).wait_until(|| reschedules(1) > interrupts);
        assert!(interrupted, "{FORCED_TEST}: round {round}: CPU 1 got a task, but no interrupt");

        wait_for(&STEP, step + ARM_WAKE, FORCED_TEST);
        assert!(wake_up_process(&task), "{FORCED_TEST}: round {round}: the wake-up with an old number did nothing");
        assert_eq!(task.cpu(), Some(1), "{FORCED_TEST}: round {round}: the CPU after that wake-up");
        assert_eq!(times_queued(&task), 1, "{FORCED_TEST}: round {round}: in how many queues it is");
        count(&IN_WAKE_SEEN);
        STEP.store(step + WOKEN_THERE, Release);
    }
    do_exit(0)
}

/// On CPU 3: the second wake-up of the second race.
fn second_waker(_: usize) {
    for round in 0..FORCED_ROUNDS {
        let step = STEPS * round;
        wait_for(&STEP, step + IN_MOVE, FORCED_TEST);
        let task = sleeping_task();
        assert_eq!(task.cpu(), None, "{FORCED_TEST}: round {round}: the CPU of a task that moves");
        assert!(!wake_up_process(&task), "{FORCED_TEST}: round {round}: it was woken twice");
        assert_eq!(times_queued(&task), 0, "{FORCED_TEST}: round {round}: in how many queues it is");
        count(&IN_MOVE_SEEN);
        STEP.store(step + SECOND_WAKE, Release);
    }
    do_exit(0)
}

/// Whether `task` is the sleeper, and the last step was `arm`. Returns the
/// round's first step then.
fn armed(task: &Arc<Task>, arm: u32) -> Option<u32> {
    let step = STEP.load(Acquire);
    if step % STEPS != arm || SLEEPER_PID.load(Relaxed) != task.pid {
        return None;
    }
    Some(step - arm)
}

/// From `schedule()`, before the switch from `prev` to `next`: `prev` is out
/// of the queue, but its registers are not saved. IRQs are masked, and no
/// lock is held.
pub fn in_switch(prev: &Arc<Task>, next: &Arc<Task>) {
    let Some(step) = armed(prev, ARM_SWITCH) else { return };
    assert_eq!(this_cpu(), 0, "{FORCED_TEST}: the CPU where the sleeper goes to sleep");
    assert_ne!(next.pid, 0, "{FORCED_TEST}: CPU 0 is idle");
    STEP.store(step + IN_SWITCH, Release);
    wait_for(&STEP, step + CHOSEN, FORCED_TEST);
}

/// From `wake_up_process`, in the middle of a move: `task` is in no queue. No
/// run queue is locked.
pub fn in_move(task: &Arc<Task>) {
    let Some(step) = armed(task, ARM_MOVE) else { return };
    STEP.store(step + IN_MOVE, Release);
    wait_for(&STEP, step + SECOND_WAKE, FORCED_TEST);
}

/// From `wake_up_process`, which has read the CPU of `task` and will lock its
/// queue next. No run queue is locked.
pub fn in_wake(task: &Arc<Task>) {
    let Some(step) = armed(task, ARM_WAKE) else { return };
    assert_eq!(task.cpu(), Some(0), "{FORCED_TEST}: the CPU before the move");
    STEP.store(step + IN_WAKE, Release);
    wait_for(&STEP, step + MOVED, FORCED_TEST);
}

// --- Idle CPUs that take work ---

const SPINNERS: usize = 8;
/// A whole second. While the PC stops CPU 0, the task that runs there is
/// charged for that time, and the others lose it; so this must be long.
const BALANCE_TICKS: u64 = 250;
/// The most run time may be this many times the least. With 4 CPUs it is
/// about 5: three tasks get a CPU each, and five stay on CPU 0, because only
/// an idle CPU takes a task.
const MOST_TO_LEAST: u64 = 10;
const BALANCE_TEST: &str = "balance self-test";
static SPIN_STOP: AtomicBool = AtomicBool::new(false);
/// The CPUs that have run a spinner, as [`CpuMask::bits`], for each spinner.
/// One writer each.
static RAN_ON: [AtomicU64; SPINNERS] = [const { AtomicU64::new(0) }; SPINNERS];
/// How long each one ran, in nanoseconds.
static RAN_NS: [AtomicU64; SPINNERS] = [const { AtomicU64::new(0) }; SPINNERS];

/// Tasks that never sleep all start on CPU 0. The idle CPUs must take some of
/// them, each at least one; from then on no CPU may be idle, and no task may
/// starve.
fn balance_selftest() {
    for i in 0..SPINNERS {
        start(CpuMask::of(0), spinner, i, "spinner");
    }
    let begin = jiffies();
    loop {
        sleep_ticks(1);
        // Acquire: then the idle loops from before a CPU's first spinner are
        // counted below.
        let ran_on = CpuMask::from_bits(RAN_ON.iter().fold(0, |bits, ran| bits | ran.load(Acquire)));
        if ran_on == online() {
            break;
        }
        if jiffies() - begin >= STUCK_TICKS {
            panic!("{BALANCE_TEST}: only CPUs {ran_on} have run a task, with loads {:?}", loads());
        }
    }
    let idle = online().iter().map(idle_loops).sum::<u64>();
    sleep_ticks(BALANCE_TICKS);
    let idle = online().iter().map(idle_loops).sum::<u64>() - idle;
    assert_eq!(idle, 0, "{BALANCE_TEST}: idle loops while tasks were waiting, loads {:?}", loads());
    SPIN_STOP.store(true, Release);
    reap(SPINNERS);
    let ran = || RAN_NS.iter().map(|ns| ns.load(Relaxed));
    let (least, most) = (ran().min().unwrap_or(0), ran().max().unwrap_or(0));
    assert!(most < MOST_TO_LEAST * least, "{BALANCE_TEST}: the tasks ran from {least} to {most} ns");
    assert_eq!(moves_left(), 0, "{BALANCE_TEST}: tasks that never arrived");
    pr_info!("rust_kernel: {} OK ({} tasks on {} CPUs)", BALANCE_TEST, SPINNERS, online().count());
}

fn spinner(i: usize) {
    set_cpus_allowed_current(online());
    while !SPIN_STOP.load(Acquire) {
        let ran_on = RAN_ON[i].load(Relaxed) | CpuMask::of(this_cpu()).bits();
        RAN_ON[i].store(ran_on, Release);
        cond_resched();
    }
    RAN_NS[i].store(current_runtime_ns(), Relaxed);
    do_exit(0)
}

/// How many tasks are held on CPU 1 in [`pull_selftest`]: more than CPU 2 has.
const HELD_THERE: usize = 3;
const PULL_TEST: &str = "pull self-test";
static PULL_STOP: AtomicBool = AtomicBool::new(false);

/// CPU 1 is the fullest one, but all its tasks are held there. The idle CPU 3
/// must not give up: a task that waits on CPU 2 may come.
fn pull_selftest() {
    for _ in 0..HELD_THERE {
        start(CpuMask::of(1), held, 0, "held");
    }
    start(CpuMask::of(2), held, 0, "held");
    start(CpuMask::of(2), wants_cpu_3, 0, "wants-cpu-3");
    reap(HELD_THERE + 2);
    pr_info!("rust_kernel: {} OK (from CPU 2, although CPU 1 is fuller)", PULL_TEST);
}

/// Spins on its CPU until the other task has come to CPU 3.
fn held(_: usize) {
    while !PULL_STOP.load(Acquire) {
        cond_resched();
    }
    do_exit(0)
}

/// Runs on CPU 2 until CPU 3 takes it. It never sleeps, so nothing else moves
/// it.
fn wants_cpu_3(_: usize) {
    set_cpus_allowed_current(CpuMask::of(2).with(3));
    let begin = jiffies();
    while this_cpu() != 3 {
        if jiffies() - begin >= STUCK_TICKS {
            panic!("{PULL_TEST}: CPU 3 takes no task, with loads {:?}", loads());
        }
        cond_resched();
    }
    PULL_STOP.store(true, Release);
    do_exit(0)
}

// --- The mutex ---

/// How many turns the thread of each CPU has.
const MUTEX_TURNS: u32 = 5000;
/// After so many turns the holder sleeps for a tick, with the lock.
const MUTEX_SLEEP_EVERY: u32 = 500;
const MUTEX_TEST: &str = "mutex self-test";
static MUTEX: Mutex = Mutex::new();
/// `MUTEX` guards it. Each turn reads it, lets others run, and writes it: two
/// threads inside at once lose a count.
static GUARDED: AtomicU32 = AtomicU32::new(0);

fn mutex_selftest() {
    let cpus = online();
    for cpu in cpus.iter() {
        start(CpuMask::of(cpu), mutex_user, 0, "mutex-user");
    }
    reap(cpus.count());
    let turns = GUARDED.load(Relaxed);
    assert_eq!(turns, MUTEX_TURNS * cpus.count() as u32, "{MUTEX_TEST}: two threads had the lock at once");
    pr_info!("rust_kernel: {} OK ({} CPUs, {} turns)", MUTEX_TEST, cpus.count(), turns);
}

fn mutex_user(_: usize) {
    for turn in 0..MUTEX_TURNS {
        let guard = MUTEX.lock();
        let n = GUARDED.load(Relaxed);
        if turn.is_multiple_of(MUTEX_SLEEP_EVERY) {
            sleep_ticks(1);
        }
        cond_resched();
        GUARDED.store(n + 1, Relaxed);
        drop(guard);
    }
    do_exit(0)
}
