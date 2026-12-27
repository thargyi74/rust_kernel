// SPDX-License-Identifier: GPL-2.0-only
//! Scheduler self-tests, run at boot. Linux counterpart: none exactly;
//! like the boot-time checks of `lib/locking-selftest.c`, run on the real
//! code.

use super::core::{cond_resched, current, current_runtime_ns};
use super::idle::wait_all_idle;
use super::kernel_thread;
use crate::drivers::tty::tty_io::nr_tty_waiters;
use crate::fs::file_table::nr_files;
use crate::fs::pipe::nr_pipes;
use crate::fs::ramfs::scratch_usage;
use crate::kernel::exit::{do_exit, kernel_wait};
use crate::kernel::pid::TASKLIST;
use crate::kernel::task::Pid;
use crate::kernel::umh::call_usermodehelper;
use crate::mm::mmap::nr_address_spaces;
use crate::pr_info;
use crate::time::tick_common::jiffies;
use crate::time::timer::nr_sleepers;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use foundation::irq::{local_irq_disable, local_irq_restore, local_irq_save};
use foundation::mm::{heap, nr_free_pages, nr_kernel_tables};
use foundation::sync::SpinLock;
use foundation::task::{Thread, set_user_tls, switch_to, user_tls};
use klib::mm::slab::SIZE_CLASSES;
use klib::process::{INIT_PID, WaitFor, exit_status};
use klib::uapi::errno::ECHILD;

/// The boot thread, for thread A to switch back to.
static IDLE: SpinLock<Option<Arc<Thread>>> = SpinLock::new(None);
/// How far thread A got: 1 after its first run, 2 after its second. One
/// writer, thread A: a load and a store.
static A_STEP: AtomicU32 = AtomicU32::new(0);

const IDLE_TLS: u64 = 0x1111;
const A_TLS: u64 = 0x2222;

/// Switches from the boot thread to a new thread A and back, twice, and
/// checks that each thread keeps its own `TPIDR_EL0`. Then drops A while it
/// is stopped, which frees its stack. Needs `task::init_idle`.
pub fn context_switch_selftest() {
    let flags = local_irq_save();
    set_user_tls(IDLE_TLS);
    *IDLE.lock() = Some(foundation::task::current());
    let a = foundation::task::kernel_thread(thread_a, 0).unwrap_or_else(|| panic!("context switch self-test: no stack for thread A"));
    switch_to(a.clone());
    assert_eq!(A_STEP.load(Relaxed), 1, "context switch self-test: thread A did not run");
    assert_eq!(user_tls(), IDLE_TLS, "context switch self-test: idle lost its TLS");
    switch_to(a.clone());
    assert_eq!(A_STEP.load(Relaxed), 2, "context switch self-test: thread A did not run again");
    assert_eq!(user_tls(), IDLE_TLS, "context switch self-test: idle lost its TLS");
    pr_info!("rust_kernel: context switch self-test OK (4 switches, TLS kept)");
    *IDLE.lock() = None;
    // The last count of A: its stack goes, and A never runs again.
    drop(a);
    local_irq_restore(flags);
}

/// Thread A: starts with TLS 0 and IRQs on (from `schedule_tail`).
fn thread_a(_: usize) {
    assert_eq!(user_tls(), 0, "context switch self-test: a new thread's TLS is not 0");
    set_user_tls(A_TLS);
    A_STEP.store(1, Relaxed);
    local_irq_disable();
    back_to_idle();
    assert_eq!(user_tls(), A_TLS, "context switch self-test: thread A lost its TLS");
    A_STEP.store(2, Relaxed);
    back_to_idle();
    panic!("context switch self-test: thread A ran a third time");
}

/// Switches to the boot thread. The `IDLE` guard is dropped first: no
/// thread switches while it holds a `SpinLock`.
fn back_to_idle() {
    let idle = IDLE.lock().clone();
    switch_to(idle.unwrap_or_else(|| panic!("context switch self-test: no idle thread")));
}

/// How long each scheduler self-test thread spins, in jiffies.
const SPIN_JIFFIES: u64 = 50;
/// `jiffies()` when the scheduler self-test started.
static SPIN_START: AtomicU64 = AtomicU64::new(0);
/// Each spinning thread's run time, in nanoseconds. One writer each.
static SPIN_RUNTIME: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Runs two kernel threads that spin for `SPIN_JIFFIES` ticks of wall time,
/// and checks that the tick and EEVDF shared the CPU between them: each
/// got at least 40% of the total. The caller sleeps in `kernel_wait`
/// until both have exited, and reaps them.
pub fn sched_selftest() {
    SPIN_START.store(jiffies(), Relaxed);
    let mut pids = [0; 2];
    for (i, name) in ["sched-a", "sched-b"].into_iter().enumerate() {
        pids[i] = kernel_thread(spin, i, name, current().pid).unwrap_or_else(|e| panic!("scheduler self-test: {name}: {e}"));
    }
    for _ in pids {
        match kernel_wait(WaitFor::Any) {
            Ok((pid, 0)) if pids.contains(&pid) => {}
            other => panic!("scheduler self-test: kernel_wait gave {other:?}"),
        }
    }
    let (a, b) = (SPIN_RUNTIME[0].load(Relaxed), SPIN_RUNTIME[1].load(Relaxed));
    let sum = a + b;
    if a * 10 < sum * 4 || b * 10 < sum * 4 {
        panic!("scheduler self-test: unfair share (sched-a {a} ns, sched-b {b} ns)");
    }
    pr_info!("rust_kernel: scheduler self-test OK (sched-a {} ms, sched-b {} ms)", a / 1_000_000, b / 1_000_000);
}

/// A scheduler self-test thread: spins, giving way when the tick asks,
/// until `SPIN_JIFFIES` have passed; records its run time; exits.
fn spin(i: usize) {
    while jiffies() < SPIN_START.load(Relaxed) + SPIN_JIFFIES {
        cond_resched();
    }
    SPIN_RUNTIME[i].store(current_runtime_ns(), Relaxed);
    do_exit(0)
}

/// The PID of the exit/wait self-test's orphan, which its parent stores.
static ORPHAN_PID: AtomicU32 = AtomicU32::new(0);

/// From PID 1: three children exit with codes 3, 5 and 9; the third first
/// starts a child of its own, which waits until `init` has adopted it and
/// exits with 7. PID 1 reaps all four with `kernel_wait` until `-ECHILD`.
pub fn exit_wait_selftest() {
    let start = |f: fn(usize), code: usize, name: &str| -> Pid {
        kernel_thread(f, code, name, current().pid).unwrap_or_else(|e| panic!("exit/wait self-test: {name}: {e}"))
    };
    let a = start(exit_with, 3, "exit-a");
    let b = start(exit_with, 5, "exit-b");
    let c = start(exit_parent, 9, "exit-c");
    let mut reaped = Vec::new();
    loop {
        match kernel_wait(WaitFor::Any) {
            Ok(r) => reaped.push(r),
            Err(e) if e == -ECHILD => break,
            Err(e) => panic!("exit/wait self-test: kernel_wait gave {e}"),
        }
    }
    reaped.sort_unstable();
    let d = ORPHAN_PID.load(Relaxed);
    let want = [(a, 0x300), (b, 0x500), (c, 0x900), (d, 0x700)];
    if (a, b, c, d) != (2, 3, 4, 5) || reaped != want {
        panic!("exit/wait self-test: reaped {reaped:x?}, want {want:x?}");
    }
    pr_info!("rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)");
}

/// Exits with `code`.
fn exit_with(code: usize) {
    do_exit(exit_status(code as i32))
}

/// Starts the orphan, then exits with `code`.
fn exit_parent(code: usize) {
    let d = kernel_thread(orphan, 7, "exit-d", current().pid).unwrap_or_else(|e| panic!("exit/wait self-test: exit-d: {e}"));
    ORPHAN_PID.store(d, Relaxed);
    do_exit(exit_status(code as i32))
}

/// Waits until `init` has adopted it, then exits with `code`.
fn orphan(code: usize) {
    let me = current().pid;
    loop {
        let parent = TASKLIST.lock().parent(me);
        if parent == Some(INIT_PID) {
            break;
        }
        cond_resched();
    }
    do_exit(exit_status(code as i32))
}

/// How many measured runs of each program the leak self-test makes.
const LEAK_RUNS: usize = 5;

/// What must not grow when programs come and go. The live counts see what
/// the page count cannot: an object that is smaller than a page.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Live {
    /// Free pages, and the pages that the heap's slabs and the kernel's
    /// tables keep. Those two only follow the busiest moment so far, which
    /// depends on timing: more of them is no leak.
    pages: u64,
    /// The heap's objects of each size class.
    objects: [usize; SIZE_CLASSES.len()],
    files: usize,
    pipes: usize,
    scratch_inodes: usize,
    scratch_bytes: usize,
    /// The process tree, zombies too.
    tasks: usize,
    address_spaces: usize,
    /// Who sleeps with a time limit, and who waits for a key.
    sleepers: usize,
    tty_waiters: usize,
}

impl Live {
    /// What is alive once every other CPU has let go of its last task.
    pub(crate) fn settled() -> Live {
        wait_all_idle();
        Live::now()
    }

    fn now() -> Live {
        let (scratch_inodes, scratch_bytes) = scratch_usage();
        let heap = heap::usage();
        Live {
            pages: nr_free_pages() + heap.slabs.iter().sum::<usize>() as u64 + nr_kernel_tables(),
            objects: heap.objects,
            files: nr_files(),
            pipes: nr_pipes(),
            scratch_inodes,
            scratch_bytes,
            tasks: TASKLIST.lock().len(),
            address_spaces: nr_address_spaces(),
            sleepers: nr_sleepers(),
            tty_waiters: nr_tty_waiters(),
        }
    }
}

/// From PID 1 (M4 plan, Review Focus 4; M5 plan, Decision 12; M6 plan,
/// Task 23): runs the
/// test programs once to warm up (some lists keep the size they once had),
/// records the live counts, runs them `LEAK_RUNS` more times, and checks that
/// nothing changed: fork, exec, exit and wait give back every kernel stack,
/// page table, user page, `Task` and smaller object, and the file calls every
/// open file, pipe and scratch file. So do `vfork`, `munmap`,
/// and a signal that ends a process while it sleeps inside a call.
pub fn leak_selftest() {
    leak_run();
    let before = Live::settled();
    for _ in 0..LEAK_RUNS {
        leak_run();
    }
    let after = Live::settled();
    if after != before {
        panic!("leak self-test: before {LEAK_RUNS} runs {before:?}, after them {after:?}");
    }
    pr_info!(
        "rust_kernel: leak self-test OK ({} runs of forktest, fstest, pipetest, vforktest, vforksmp, memtest, sigtest and smptest; pages, files, pipes, scratch, tasks, address spaces and sleepers unchanged): {} pages free",
        LEAK_RUNS,
        nr_free_pages()
    );
}

/// Runs each program as a child, which must exit 0, then reaps the orphans
/// that `forktest`, `vforksmp` and `sigtest` leave to `init` until none is
/// left.
fn leak_run() {
    const PROGRAMS: [(&[u8], &[&[u8]]); 8] = [
        (b"/forktest", &[b"forktest", b"quiet"]),
        (b"/fstest", &[b"fstest", b"quiet"]),
        (b"/pipetest", &[b"pipetest", b"quiet"]),
        (b"/vforktest", &[b"vforktest", b"quiet"]),
        (b"/vforksmp", &[b"vforksmp", b"quiet"]),
        (b"/memtest", &[b"memtest", b"quiet"]),
        (b"/sigtest", &[b"sigtest", b"quiet"]),
        // The last one: it ends on another CPU, which may still be busy with
        // that when PID 1 has reaped it. So `settled` must wait.
        (b"/smptest", &[b"smptest", b"quiet"]),
    ];
    for (path, argv) in PROGRAMS {
        match call_usermodehelper(path, argv) {
            Ok((_, 0)) => {}
            other => panic!("leak self-test: {} gave {other:x?}", path.escape_ascii()),
        }
    }
    loop {
        match kernel_wait(WaitFor::Any) {
            Ok(_) => {}
            Err(e) if e == -ECHILD => break,
            Err(e) => panic!("leak self-test: kernel_wait gave {e}"),
        }
    }
}
