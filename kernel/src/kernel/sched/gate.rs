// SPDX-License-Identifier: GPL-2.0-only
//! The scenario `gate`: may two CPUs use one address space? (M7 plan,
//! Task 11; study note 07, "When may a page table be loaded?".) Linux
//! counterpart: none. Of the rules that it tests, Linux has the flush on every
//! CPU (`flush_tlb_page`, `arch/arm64/include/asm/tlbflush.h:645`). A dead
//! process's table may stay loaded there, because the CPU counts as a user of
//! it (`exit_mm`, `kernel/exit.c:558`); our `do_exit` unloads it.
//!
//! Only `vfork` gives one address space to two processes. `vforksmp` runs as
//! PID 1 and makes three races, each many times. A race that comes by chance
//! is no test. So the hooks here hold a CPU at the right place until the
//! other CPU has done what must not go wrong. Each case is a list of
//! [`Event`]s: an event at another place in the order, by another process or
//! on another CPU ends the test with a panic. So a round counts only if the
//! race was really there. Whether the race did harm is for `vforksmp` to see.
//!
//! Nobody waits with a spinlock held. The time limits only find a hang; they
//! never decide what came first.
//!
//! All of this is dead code in a kernel without the feature `test-smp-gate`.

use super::core::{current, sys_sched_yield};
use super::idle::wait_all_idle;
use super::selftest::Live;
use crate::kernel::pid::TASKLIST;
use crate::kernel::smp::Deadline;
use crate::kernel::task::{Pid, Task, TaskState};
use crate::mm::mmap::{AddressSpace, SharedMm, current_mm};
use crate::pr_info;
use alloc::sync::{Arc, Weak};
use core::fmt;
use core::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use foundation::mm::user_pt::user_table_loaded;
use foundation::per_cpu;
use foundation::smp::{PerCpu, this_cpu};
use foundation::sync::{SpinLock, locks_held};
use klib::arch::native::syscall::{NR_MUNMAP, NR_READ};
use klib::cpumask::CpuMask;
use klib::mm::addr::PAGE_SIZE;
use klib::process::INIT_PID;
use klib::uapi::errno::{EFAULT, EINVAL};

/// The system call with which `vforksmp` runs a round. Linux has no such
/// number ("gate" in ASCII), and neither has a kernel without the feature.
pub const NR_GATE: u64 = 0x6761_7465;

/// What the call does, its first argument (`user/src/bin/vforksmp.rs`).
const OP_BEGIN: u64 = 1;
const OP_ASLEEP: u64 = 2;
const OP_END: u64 = 3;
const OP_REPORT: u64 = 4;
const OP_LEAK_START: u64 = 5;
const OP_LEAK_END: u64 = 6;

/// The CPUs of the test: the parent's and the child's.
const PARENT_CPU: usize = 0;
const CHILD_CPU: usize = 1;
/// What `vforksmp` and its children may ask for in this kernel.
const GATE_CPUS: CpuMask = CpuMask::of(PARENT_CPU).with(CHILD_CPU);

/// How long one process waits for the next step of another one.
const LIMIT_MS: u64 = 5000;

/// What happens in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// The parent has called `vfork`: there is a child, not queued yet.
    Vfork,
    /// A `read` has put a byte into page P, so this CPU's TLB knows it.
    Touch,
    /// `munmap` has removed page P.
    Unmap,
    /// The child has given up its share of the space (`mm_release`).
    Release,
    /// The parent is in the run queue of the child's CPU, and that queue is
    /// not locked any more.
    Moved,
    /// The child's CPU has gone from the child to the parent, with no other
    /// task in between.
    Switch,
    /// The parent sleeps until its child is done.
    Asleep,
    /// The parent is dead, its child belongs to `init`, and its CPU has not
    /// left it yet.
    Reparent,
    /// The child has a new program, and the old space is gone.
    Freed,
    /// The parent has tried again to `read` into page P. Its CPU has not
    /// switched since [`Touch`](Event::Touch) or [`Switch`](Event::Switch).
    Probe,
}

/// The processes of a round. In cases 1 and 2 the controller is the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Controller,
    Parent,
    Child,
}

/// An event, who does it, and on which CPU.
type Step = (Event, Who, usize);

struct Case {
    name: &'static str,
    /// Where it runs, for the report. The steps have checked it.
    place: &'static str,
    steps: &'static [Step],
}

const PARENT_TO_CHILD: usize = 1;
const CHILD_TO_PARENT: usize = 2;
const PARENT_DIES: usize = 3;

const NR_CASES: usize = 3;

/// Case 1, 2 and 3.
static CASES: [Case; NR_CASES] = [
    // The parent never sleeps, so its CPU never loads another table: only the
    // child's `munmap` can take page P out of that CPU's TLB.
    Case {
        name: "parent to child",
        place: "parent on CPU 0, child on CPU 1",
        steps: &[
            (Event::Touch, Who::Parent, PARENT_CPU),
            (Event::Vfork, Who::Parent, PARENT_CPU),
            (Event::Unmap, Who::Child, CHILD_CPU),
            (Event::Release, Who::Child, CHILD_CPU),
            (Event::Probe, Who::Parent, PARENT_CPU),
        ],
    },
    // The child's CPU goes straight to the parent, which has the same table.
    // If the child had left it loaded, nothing would be flushed there.
    Case {
        name: "child to parent",
        place: "child on CPU 1, parent from CPU 0 to CPU 1",
        steps: &[
            (Event::Vfork, Who::Parent, PARENT_CPU),
            (Event::Touch, Who::Child, CHILD_CPU),
            (Event::Release, Who::Child, CHILD_CPU),
            (Event::Unmap, Who::Parent, PARENT_CPU),
            (Event::Moved, Who::Parent, PARENT_CPU),
            (Event::Switch, Who::Child, CHILD_CPU),
            (Event::Probe, Who::Parent, CHILD_CPU),
        ],
    },
    // The child frees the table while the dead parent's CPU has not switched.
    Case {
        name: "parent dies first",
        place: "parent on CPU 0, child on CPU 1",
        steps: &[
            (Event::Vfork, Who::Parent, PARENT_CPU),
            (Event::Asleep, Who::Controller, PARENT_CPU),
            (Event::Reparent, Who::Parent, PARENT_CPU),
            (Event::Freed, Who::Child, CHILD_CPU),
        ],
    },
];

/// The round that runs.
struct Round {
    /// 1, 2 or 3.
    case: usize,
    /// Which round of the case, from 1.
    number: u64,
    /// Which round of the whole boot, from 1.
    serial: u64,
    /// Page P; 0 in case 3, which has none.
    page: u64,
    controller: Pid,
    /// 0 until the process is there.
    parent: Pid,
    child: Pid,
    /// The address space of both.
    space: Weak<SpinLock<AddressSpace>>,
    /// How many steps are done.
    done: usize,
    /// [`SWITCHES`] of the probe's CPU, when its TLB got page P.
    switches: u64,
}

impl fmt::Display for Round {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "gate: case {}, round {} (controller PID {}, parent PID {}, child PID {}, {} of {} steps done)",
            self.case,
            self.number,
            self.controller,
            self.parent,
            self.child,
            self.done,
            self.steps().len()
        )
    }
}

impl Round {
    fn steps(&self) -> &'static [Step] {
        CASES[self.case - 1].steps
    }

    fn pid_of(&self, who: Who) -> Pid {
        match who {
            Who::Controller => self.controller,
            Who::Parent => self.parent,
            Who::Child => self.child,
        }
    }

    /// Whether `event` is the next one.
    fn next_is(&self, event: Event) -> bool {
        self.steps().get(self.done).is_some_and(|step| step.0 == event)
    }

    /// [`PHASE`] once `done` steps of this round are done.
    fn phase(&self, done: usize) -> u64 {
        self.serial * PHASES_PER_ROUND + done as u64
    }

    /// Records `event`, which PID `pid` has just done on this CPU.
    ///
    /// # Panics
    ///
    /// If it is not the next step of the case.
    fn step(&mut self, event: Event, pid: Pid) {
        let cpu = this_cpu();
        let Some(&(want, who, on)) = self.steps().get(self.done) else {
            panic!("{self}: {event:?} by PID {pid} on CPU {cpu} after the last step");
        };
        let by = self.pid_of(who);
        if (event, pid, cpu) != (want, by, on) {
            panic!("{self}: {event:?} by PID {pid} on CPU {cpu}, not {want:?} by PID {by} on CPU {on}");
        }
        self.done += 1;
        PHASE.store(self.phase(self.done), Release);
    }
}

/// The round that runs. A leaf lock.
static ROUND: SpinLock<Option<Round>> = SpinLock::new(None);
/// More than any case has steps.
const PHASES_PER_ROUND: u64 = 16;
/// How far the test is: the round's serial number, times
/// [`PHASES_PER_ROUND`], and the steps done. It only grows, so nobody takes
/// the step of an old round for one of this round. Written under [`ROUND`].
static PHASE: AtomicU64 = AtomicU64::new(0);
/// How many rounds of each case are complete. Only the controller writes it.
static WINDOWS: [AtomicU64; NR_CASES] = [const { AtomicU64::new(0) }; NR_CASES];
/// How often each CPU has switched to another task. Only that CPU writes it,
/// with interrupts masked.
static SWITCHES: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// PID 1 is about to become the program of the boot command line.
static LAUNCHED: AtomicBool = AtomicBool::new(false);
/// What was alive before the first round.
static BEFORE: SpinLock<Option<Live>> = SpinLock::new(None);

/// From PID 1, before it starts the program of the boot command line,
/// `vforksmp`. From now on a process may ask for two CPUs: every one is PID 1
/// or a descendant of it. The self-tests' programs have ended by now, so
/// they had CPU 0 only.
pub fn launch() {
    LAUNCHED.store(true, Release);
}

/// The CPUs that a process may ask for in this kernel: before [`launch`] only
/// CPU 0, so that nothing but `vforksmp` runs on two.
pub fn user_cpus() -> CpuMask {
    if LAUNCHED.load(Acquire) { GATE_CPUS } else { CpuMask::of(PARENT_CPU) }
}

/// Whether the running task is `who` in a round of `case`.
fn is(case: usize, who: Who) -> bool {
    let pid = current().pid;
    ROUND.lock().as_ref().is_some_and(|r| r.case == case && r.pid_of(who) == pid)
}

/// Records what the running task has just done.
fn record(event: Event) {
    let pid = current().pid;
    if let Some(round) = ROUND.lock().as_mut() {
        round.step(event, pid);
    }
}

/// Holds the running task here until `event` of this round is done. The
/// round cannot end meanwhile, because this task is a part of it.
///
/// # Panics
///
/// After [`LIMIT_MS`], or if a spinlock is held.
fn hold_until(event: Event) {
    assert_eq!(locks_held(), 0, "gate: a CPU is held with a spinlock");
    let phase = ROUND.lock().as_ref().and_then(|r| {
        let at = r.steps().iter().position(|step| step.0 == event)?;
        Some(r.phase(at + 1))
    });
    let Some(phase) = phase else { panic!("gate: no round has the step {event:?}") };
    if !Deadline::after_ms(LIMIT_MS).wait_until(|| PHASE.load(Acquire) >= phase) {
        let (pid, cpu) = (current().pid, this_cpu());
        let round = ROUND.lock().take();
        match round {
            Some(round) => panic!("{round}: PID {pid} on CPU {cpu} waits in vain for {event:?}"),
            None => panic!("gate: PID {pid} on CPU {cpu} waits for {event:?}, but the round is over"),
        }
    }
}

/// In `vfork`, before the child is queued: this may be the round's `vfork`.
pub fn vfork_starts(child: &Task) {
    let me = current().pid;
    let my_parent = TASKLIST.lock().parent(me);
    let child_mm: Option<SharedMm> = child.mm.lock().clone();
    let (Some(my_mm), Some(child_mm)) = (current_mm(), child_mm) else { return };
    let mut guard = ROUND.lock();
    let Some(round) = guard.as_mut() else { return };
    let ours = match round.case {
        // The controller's child, which it makes for this.
        PARENT_DIES => round.parent == 0 && my_parent == Some(round.controller),
        _ => me == round.controller,
    };
    if !ours {
        return;
    }
    round.parent = me;
    round.child = child.pid;
    assert!(Arc::ptr_eq(&my_mm, &child_mm), "{round}: vfork has copied the address space");
    round.space = Arc::downgrade(&my_mm);
    round.step(Event::Vfork, me);
}

/// In `vfork`, once the child is queued. Case 1 holds the parent until the
/// child is done, so that it never has to sleep.
pub fn vfork_started() {
    if is(PARENT_TO_CHILD, Who::Parent) {
        hold_until(Event::Release);
    }
}

/// In `vfork`, once the parent does not wait for its child any more. In case 2
/// the child has woken it from inside `mm_release`, a little before the child
/// can say so.
pub fn vfork_ends() {
    if is(CHILD_TO_PARENT, Who::Parent) {
        hold_until(Event::Release);
    }
}

/// In `do_exit`, just before the task gives up its share of the address space.
/// The rounds only see whether the table is out of use before the last
/// `schedule()`. This sees whether it is before the share is gone. It looks at
/// all exits outside the rounds, so that a patch which breaks the rule in one
/// case gets as far as that case.
pub fn exit_unloaded() {
    if ROUND.lock().is_none() && user_table_loaded() {
        let (pid, cpu) = (current().pid, this_cpu());
        panic!("gate: PID {pid} gives up its address space, but CPU {cpu} still has a user table loaded");
    }
}

/// In `do_exit`, after `mm_release`.
pub fn exit_released() {
    if is(PARENT_TO_CHILD, Who::Child) || is(CHILD_TO_PARENT, Who::Child) {
        record(Event::Release);
    }
}

/// In `do_exit`, before the last `schedule()`.
pub fn exit_ends() {
    if is(CHILD_TO_PARENT, Who::Child) {
        hold_until(Event::Moved);
    } else if is(PARENT_DIES, Who::Parent) {
        let child = ROUND.lock().as_ref().map(|r| r.child);
        let its_parent = child.and_then(|child| TASKLIST.lock().parent(child));
        assert_eq!(its_parent, Some(INIT_PID), "gate: the parent is dead, but its child is not init's");
        record(Event::Reparent);
        hold_until(Event::Freed);
    }
}

/// In `exec_file`, before the old address space goes. Case 3 waits here: the
/// child can see its new parent a little before the old one is at its place.
pub fn exec_frees_space() {
    if is(PARENT_DIES, Who::Child) {
        hold_until(Event::Reparent);
    }
}

/// In `exec_file`, once this task has let go of its old address space.
pub fn exec_freed_space() {
    if is(PARENT_DIES, Who::Child) {
        let users = ROUND.lock().as_ref().map(|r| r.space.strong_count());
        assert_eq!(users, Some(0), "gate: the child was not the last user of the old address space");
        record(Event::Freed);
    }
}

/// In `finish_switch`, once PID `pid` is queued on CPU `to` and no run queue
/// is locked. The parent also moves back at the end of a round; that is no
/// step.
pub fn moved(pid: Pid, to: usize) {
    if let Some(round) = ROUND.lock().as_mut()
        && round.case == CHILD_TO_PARENT
        && round.parent == pid
        && to == CHILD_CPU
    {
        round.step(Event::Moved, pid);
    }
}

/// In `__schedule`, on the way from `prev` to `next`, with interrupts masked.
pub fn in_switch(prev: &Task, next: &Task) {
    let switches = SWITCHES.this();
    let count = switches.load(Relaxed) + 1;
    switches.store(count, Relaxed);
    let space = next.mm.lock().as_ref().map(Arc::as_ptr);
    if let Some(round) = ROUND.lock().as_mut()
        && round.case == CHILD_TO_PARENT
        && round.child != 0
        && round.child == prev.pid
    {
        if next.pid != round.parent || space != Some(round.space.as_ptr()) {
            panic!("{round}: CPU {} goes from the child to PID {}, not to the parent", this_cpu(), next.pid);
        }
        round.step(Event::Switch, prev.pid);
        round.switches = count;
    }
}

/// After every system call but `NR_GATE`: a `munmap` of page P, or a `read`
/// into it, by one of the two processes is a step.
pub fn after_syscall(nr: u64, args: &[u64; 6], result: i64) {
    let on_page = |addr: u64, page: u64| page != 0 && addr & !(PAGE_SIZE - 1) == page;
    let pid = current().pid;
    let mut stale = None;
    if let Some(round) = ROUND.lock().as_mut()
        && (pid == round.parent || pid == round.child)
    {
        let switches = SWITCHES.this().load(Relaxed);
        if nr == NR_MUNMAP && on_page(args[0], round.page) {
            assert_eq!(result, 0, "{round}: munmap of page P");
            round.step(Event::Unmap, pid);
        } else if nr == NR_READ && on_page(args[1], round.page) {
            if round.next_is(Event::Touch) {
                assert_eq!(result, 1, "{round}: the first read into page P");
                round.step(Event::Touch, pid);
                round.switches = switches;
            } else {
                round.step(Event::Probe, pid);
                assert_eq!(switches, round.switches, "{round}: CPU {} has switched before the probe", this_cpu());
                if result != -EFAULT {
                    stale = Some((round.case, round.number));
                }
            }
        }
    }
    // Every step was right, so this is the race's harm. `vforksmp` sees it too.
    if let Some((case, number)) = stale {
        pr_info!(
            "gate: case {} ({}), round {}: every step was right, {}; but CPU {} still had page P: read gave {}",
            case,
            CASES[case - 1].name,
            number,
            CASES[case - 1].place,
            this_cpu(),
            result
        );
    }
}

/// The system call [`NR_GATE`], for `vforksmp`: `(op, a, b)`.
/// - `OP_BEGIN`: starts a round of case `a` with page P at `b`. The caller is
///   the controller, on CPU 0.
/// - `OP_ASLEEP`: waits until PID `a` sleeps.
/// - `OP_END`: ends the round of case `a`, which must be complete.
/// - `OP_REPORT`: `b` rounds of case `a` must be complete; prints them.
/// - `OP_LEAK_START` and `OP_LEAK_END`: nothing alive may have been added
///   between the two.
///
/// It returns 0, or `-EINVAL` for a call that makes no sense. A test that goes
/// wrong is a panic.
pub fn sys_gate(args: [u64; 6]) -> i64 {
    let [op, a, b, ..] = args;
    if !LAUNCHED.load(Acquire) {
        return -EINVAL;
    }
    match op {
        OP_BEGIN | OP_END | OP_REPORT => {
            let Some(case) = usize::try_from(a).ok().filter(|case| (1..=NR_CASES).contains(case)) else {
                return -EINVAL;
            };
            match op {
                OP_BEGIN => begin(case, b),
                OP_END => end(case),
                _ => report(case, b),
            }
        }
        OP_ASLEEP => {
            let Some(t) = Pid::try_from(a).ok().and_then(|pid| TASKLIST.lock().get(pid).cloned()) else {
                return -EINVAL;
            };
            wait_asleep(&t);
        }
        OP_LEAK_START => {
            let now = Live::settled();
            *BEFORE.lock() = Some(now);
        }
        OP_LEAK_END => {
            let now = Live::settled();
            let before = BEFORE.lock().take();
            if before.as_ref() != Some(&now) {
                panic!("gate: leak check: before the rounds {before:?}, after them {now:?}");
            }
            pr_info!("gate: leak check OK");
        }
        _ => return -EINVAL,
    }
    0
}

/// Starts a round. The child's CPU must be idle, or the child would start
/// somewhere else: the last round's child may only just have died.
fn begin(case: usize, page: u64) {
    assert_eq!(this_cpu(), PARENT_CPU, "gate: a round starts on the wrong CPU");
    wait_all_idle();
    let me = current().pid;
    let mut guard = ROUND.lock();
    if let Some(round) = guard.as_ref() {
        panic!("{round}: the next one starts before its end");
    }
    let serial = PHASE.load(Relaxed) / PHASES_PER_ROUND + 1;
    *guard = Some(Round {
        case,
        number: WINDOWS[case - 1].load(Relaxed) + 1,
        serial,
        page,
        controller: me,
        parent: if case == PARENT_DIES { 0 } else { me },
        child: 0,
        space: Weak::new(),
        done: 0,
        switches: 0,
    });
    PHASE.store(serial * PHASES_PER_ROUND, Release);
}

/// Ends a round, once its processes have ended and every step is done.
fn end(case: usize) {
    assert_eq!(this_cpu(), PARENT_CPU, "gate: a round ends on the wrong CPU");
    wait_all_idle();
    let Some(round) = ROUND.lock().take() else { panic!("gate: the end of no round") };
    if round.case != case || round.done != round.steps().len() || round.controller != current().pid {
        panic!("{round}: PID {} ends case {case} too early", current().pid);
    }
    let windows = &WINDOWS[case - 1];
    windows.store(windows.load(Relaxed) + 1, Relaxed);
}

/// Prints how many rounds of `case` are complete.
fn report(case: usize, want: u64) {
    let (windows, case) = (WINDOWS[case - 1].load(Relaxed), &CASES[case - 1]);
    assert_eq!(windows, want, "gate: {}: rounds that are complete", case.name);
    pr_info!("gate: {}: {} rounds complete ({})", case.name, windows, case.place);
}

/// Waits until `t` sleeps, and gives it the CPU meanwhile: it may only just be
/// on its way there. If it is the parent of case 3, that is a step.
fn wait_asleep(t: &Task) {
    let asleep = || t.state() == TaskState::Interruptible && !t.thread.on_cpu();
    let limit = Deadline::after_ms(LIMIT_MS);
    if !limit.wait_until(|| asleep() || (sys_sched_yield() == 0 && asleep())) {
        panic!("gate: PID {} does not sleep: {:?}, CPU {:?}", t.pid, t.state(), t.cpu());
    }
    if is(PARENT_DIES, Who::Controller) && ROUND.lock().as_ref().is_some_and(|r| r.parent == t.pid) {
        record(Event::Asleep);
    }
}
