// SPDX-License-Identifier: GPL-2.0-only
//! One address space on two CPUs (M7 plan, Task 11). After `vfork`, parent
//! and child share one, and each may run on its own CPU. Three cases:
//!
//! 1. The child unmaps a page and exits. The parent's CPU must not know the
//!    page any more.
//! 2. The child uses a page and exits. The parent unmaps the page and moves to
//!    the child's CPU. That CPU must not know the page any more.
//! 3. The parent is killed. The child, now the only user of the memory, execs.
//!    No CPU may use the old memory any more.
//!
//! As PID 1 in the scenario `gate` it runs them 100, 50 and 20 times, on CPUs
//! 0 and 1, and powers the machine off. The kernel of that scenario holds the
//! processes at the right places, and checks every step
//! (`kernel/src/kernel/sched/gate.rs`). With `argv[1] == "quiet"` it runs each
//! case once, on CPU 0 and with any kernel, and prints only failures: that is
//! for the leak self-test and says nothing about two CPUs. `load` is the same,
//! for `loadtest`, with more time. With `argv[1] == "child"` it is the new
//! program of case 3. A case that fails prints `vforksmp: FAIL step N`, with
//! its number; step 0 is all the rest.
//! Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicI64, Ordering::Relaxed};
use sys::{
    AT_FDCWD, ECHILD, EFAULT, Line, MAP_ANONYMOUS, MAP_PRIVATE, NR_GATE, O_RDONLY, PROT_READ, PROT_WRITE, SIGKILL,
    WNOHANG,
};

/// How often `gate` runs each case.
const ROUNDS: [u64; 3] = [100, 50, 20];

/// What `NR_GATE` does (`kernel/src/kernel/sched/gate.rs`).
const OP_BEGIN: u64 = 1;
const OP_ASLEEP: u64 = 2;
const OP_END: u64 = 3;
const OP_REPORT: u64 = 4;
const OP_LEAK_START: u64 = 5;
const OP_LEAK_END: u64 = 6;

const PAGE: u64 = 4096;
/// A TLB finds a page by the low bits of its number. QEMU's has 256 places at
/// first, and no less than 64 later. Page P gets a place that no page of the
/// program (from 0 up) or of its stack (from the last one down) has: 160 of
/// 256 is 32 of 64 and of 128. Otherwise P could be pushed out of the TLB, and
/// a missing flush would do no harm that can be seen.
const PLACES: u64 = 256;
const PLACE: u64 = 160;
/// So many pages have every place, and one to spare below P.
const REGION: u64 = (PLACES + 1) * PAGE;
/// Where in page P the reads go. If the page is free by then, by mistake,
/// they should harm nobody: the kernel's own marks are at the start of a page.
const OFFSET: u64 = 0x808;

/// Case 3's pipe: the first two free fds.
const PIPE: [i32; 2] = [3, 4];
/// How long the child of case 3 waits for its parent's end.
const LIMIT_MS: u64 = 5000;

/// The CPU on which the last child of case 1 or 2 ran.
static CHILD_CPU: AtomicI64 = AtomicI64::new(-1);

/// How to run a round.
#[derive(Clone, Copy)]
struct Mode {
    /// Ask for CPUs 0 and 1, not only for CPU 0.
    two_cpus: bool,
    /// The kernel holds the processes and checks the steps.
    held: bool,
}

impl Mode {
    /// Asks for the CPUs of `mask`.
    fn cpus(self, mask: u64) -> bool {
        sys::sched_setaffinity(if self.two_cpus { mask } else { 1 }) == 0
    }

    /// Tells the kernel, if it takes part.
    fn gate(self, op: u64, a: u64, b: u64) -> bool {
        !self.held || sys::syscall3(NR_GATE, op, a, b) == 0
    }

    /// Whether `cpu` is right: only a held round has fixed places.
    fn on(self, cpu: i64, want: i64) -> bool {
        !self.held || cpu == want
    }
}

/// The stack of a `vfork` child.
const STACK: usize = 16 * 1024;

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    let result = match args.arg(1) {
        Some(b"child") => return i32::from(sys::write(PIPE[1] as u32, b"c") != 1),
        mode @ Some(b"quiet" | b"load") => {
            sys::set_mode(mode);
            quiet()
        }
        _ => gate(),
    };
    let code = match result {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"vforksmp: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step) + 1
        }
    };
    if sys::getpid() == 1 {
        let e = sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
        Line::new().push(b"vforksmp: FAIL: reboot gave ").int(e).push(b"\n").print();
    }
    code
}

fn quiet() -> Result<(), u8> {
    let mut stack = [0u8; STACK];
    every_case(Mode { two_cpus: false, held: false }, &mut stack)
}

/// The scenario `gate`.
fn gate() -> Result<(), u8> {
    let mut stack = [0u8; STACK];
    use_stack();
    check(sys::sched_setaffinity(3) == 0 && sys::sched_getaffinity() == 3, 0)?;
    // Once without the kernel's help, so that all that is kept for later, in
    // the kernel and in this program, is there before the leak check starts.
    every_case(Mode { two_cpus: true, held: false }, &mut stack)?;
    say(0, b"every case once, not held");

    let mode = Mode { two_cpus: true, held: true };
    check(mode.gate(OP_LEAK_START, 0, 0), 0)?;
    for _ in 0..ROUNDS[0] {
        parent_to_child(mode, &mut stack)?;
    }
    check(mode.gate(OP_REPORT, 1, ROUNDS[0]), 0)?;
    say(ROUNDS[0], b"the parent cannot use a page that the child has unmapped");
    for _ in 0..ROUNDS[1] {
        child_to_parent(mode, &mut stack)?;
    }
    check(mode.gate(OP_REPORT, 2, ROUNDS[1]), 0)?;
    say(ROUNDS[1], b"on the child's CPU, the parent cannot use a page that it has unmapped");
    for _ in 0..ROUNDS[2] {
        parent_dies_first(mode, &mut stack)?;
    }
    check(mode.gate(OP_REPORT, 3, ROUNDS[2]), 0)?;
    say(ROUNDS[2], b"the parent is killed, and the child execs");
    check(mode.gate(OP_LEAK_END, 0, 0), 0)?;
    Line::new().push(b"vforksmp: all OK\n").print();
    Ok(())
}

/// Prints an OK line, with the number of rounds if it is not 0.
fn say(rounds: u64, what: &[u8]) {
    let mut line = Line::new();
    line.push(b"vforksmp: ");
    if rounds != 0 {
        line.num(rounds).push(b" rounds: ");
    }
    line.push(what).push(b" OK\n").print();
}

/// Uses more of the stack than anything later, so that no new stack page
/// comes between the two leak samples.
#[inline(never)]
fn use_stack() {
    let mut deep = [1u8; STACK];
    core::hint::black_box(&mut deep);
}

fn every_case(mode: Mode, stack: &mut [u8]) -> Result<(), u8> {
    parent_to_child(mode, stack)?;
    child_to_parent(mode, stack)?;
    parent_dies_first(mode, stack)
}

/// Maps a region and chooses page P in it: `(region, page)`.
fn map_page() -> Option<(u64, u64)> {
    let region = sys::mmap(0, REGION, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, 0);
    let first = u64::try_from(region).ok()? / PAGE + 1;
    // From the second page on, the first one with the right place.
    let page = first + (PLACE + PLACES - first % PLACES) % PLACES;
    Some((region as u64, page * PAGE))
}

/// Lets the kernel write one byte into page P: 1, or what `read` gives. The
/// file is open for this read only, so it is never at its end.
fn read_into(page: u64) -> i64 {
    let fd = sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0);
    let Ok(file) = u32::try_from(fd) else { return fd };
    let result = sys::read_raw(file, page + OFFSET, 1);
    sys::close(file);
    result
}

/// Reaps child `pid`; its wait status, or -1.
fn status_of(pid: i64) -> i32 {
    let mut status = -1;
    if pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid { status } else { -1 }
}

/// Case 1's child.
extern "C" fn unmaps(page: u64) -> ! {
    CHILD_CPU.store(sys::getcpu(), Relaxed);
    sys::exit(i32::from(sys::munmap(page, PAGE) != 0))
}

/// Case 1. The kernel holds the parent inside `vfork` until the child has let
/// go of the memory, so the parent never sleeps, and its CPU never loads
/// another page table.
fn parent_to_child(mode: Mode, stack: &mut [u8]) -> Result<(), u8> {
    check(mode.cpus(1), 1)?;
    let (region, page) = map_page().ok_or(1)?;
    check(mode.gate(OP_BEGIN, 1, page) && mode.cpus(3), 1)?;
    check(read_into(page) == 1, 1)?;
    let pid = sys::vfork_run(unmaps, page, stack);
    let probe = read_into(page);
    check(pid > 0 && probe == -EFAULT, 1)?;
    check(status_of(pid) == 0 && mode.on(CHILD_CPU.load(Relaxed), 1), 1)?;
    check(mode.gate(OP_END, 1, 0) && sys::munmap(region, REGION) == 0, 1)
}

/// Case 2's child.
extern "C" fn uses(page: u64) -> ! {
    CHILD_CPU.store(sys::getcpu(), Relaxed);
    sys::exit(i32::from(read_into(page) != 1))
}

/// Case 2. The kernel holds the dying child on its CPU until the parent waits
/// for that CPU, so nobody else runs there in between.
fn child_to_parent(mode: Mode, stack: &mut [u8]) -> Result<(), u8> {
    check(mode.cpus(1), 2)?;
    let (region, page) = map_page().ok_or(2)?;
    check(mode.gate(OP_BEGIN, 2, page) && mode.cpus(3), 2)?;
    let pid = sys::vfork_run(uses, page, stack);
    check(pid > 0 && sys::munmap(page, PAGE) == 0, 2)?;
    check(mode.cpus(2), 2)?;
    let probe = read_into(page);
    check(probe == -EFAULT && mode.on(sys::getcpu(), 1), 2)?;
    check(mode.cpus(1) && mode.on(sys::getcpu(), 0), 2)?;
    check(status_of(pid) == 0 && mode.on(CHILD_CPU.load(Relaxed), 1), 2)?;
    check(mode.gate(OP_END, 2, 0) && sys::munmap(region, REGION) == 0, 2)
}

/// Case 3's child: says that it runs, waits until its parent has died, and
/// execs. The new program sends the second byte.
extern "C" fn outlives_its_parent(parent: u64) -> ! {
    if sys::write(PIPE[1] as u32, b"r") != 1 {
        sys::exit(2);
    }
    let limit = sys::read_cntfrq() * sys::patience(LIMIT_MS) / 1000;
    let start = sys::read_cntvct();
    while sys::getppid() as u64 == parent {
        if sys::read_cntvct().wrapping_sub(start) > limit {
            sys::exit(3);
        }
        sys::sched_yield();
    }
    let argv = [c"vforksmp".as_ptr() as u64, c"child".as_ptr() as u64, 0];
    sys::execve(c"/vforksmp".as_ptr() as u64, argv.as_ptr() as u64, [0u64].as_ptr() as u64);
    sys::exit(4)
}

/// Case 3's parent. It asks for the second CPU only once `controller` sleeps:
/// while both could run, an idle CPU 1 might take this process.
fn parent_that_dies(mode: Mode, controller: i64, stack: &mut [u8]) -> ! {
    if mode.gate(OP_ASLEEP, controller as u64, 0) && mode.cpus(1) && mode.cpus(3) {
        sys::vfork_run(outlives_its_parent, sys::getpid() as u64, stack);
    }
    // Killed inside `vfork`, or something went wrong.
    sys::exit(1)
}

/// Case 3. The kernel holds the dead parent on its CPU until the child has
/// freed the old memory.
fn parent_dies_first(mode: Mode, stack: &mut [u8]) -> Result<(), u8> {
    check(mode.cpus(1), 3)?;
    let mut fds = [-1; 2];
    check(sys::pipe2(&mut fds, 0) == 0 && fds == PIPE, 3)?;
    check(mode.gate(OP_BEGIN, 3, 0), 3)?;
    let me = sys::getpid();
    let parent = sys::fork();
    if parent == 0 {
        parent_that_dies(mode, me, stack);
    }
    // Without this end a `read` sees it if both processes are gone.
    check(parent > 0 && sys::close(PIPE[1] as u32) == 0, 3)?;
    check(next_byte() == Some(b'r'), 3)?;
    check(mode.gate(OP_ASLEEP, parent as u64, 0), 3)?;
    check(sys::kill(parent as i32, SIGKILL) == 0 && status_of(parent) == SIGKILL, 3)?;
    check(next_byte() == Some(b'c'), 3)?;
    if me == 1 {
        // The child is an orphan, so it is ours now, and the last one.
        let mut status = -1;
        check(sys::wait4(-1, &mut status, 0) > 0 && status == 0, 3)?;
        check(sys::wait4(-1, &mut status, WNOHANG) == -ECHILD, 3)?;
    }
    check(next_byte().is_none() && sys::close(PIPE[0] as u32) == 0, 3)?;
    check(mode.gate(OP_END, 3, 0), 3)
}

/// The next byte from the pipe, or `None` at its end.
fn next_byte() -> Option<u8> {
    let mut byte = [0];
    (sys::read(PIPE[0] as u32, &mut byte) == 1).then_some(byte[0])
}
