// SPDX-License-Identifier: GPL-2.0-only
//! Signals (M6 plan, Tasks 10-12): `kill`, the mask, the default actions.
//! Each step prints `sigtest: <what> OK`, or `sigtest: FAIL step N` and
//! returns N. With `argv[1] == "quiet"` it prints only failures. Linux
//! counterpart: none (`tools/testing/selftests/signal` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use sys::{
    EAGAIN, EINVAL, ESRCH, Line, O_NONBLOCK, SIG_BLOCK, SIG_DFL, SIG_IGN, SIG_UNBLOCK, SIGCHLD, SIGKILL, SIGTERM,
    SIGTRAP, SIGTSTP, SIGUSR1, kill, sigbit,
};

/// How long a child runs that a signal must end: so long that the test sees
/// it, and yet the program ends if the signal never comes.
const LONG_MS: u64 = 5_000;
/// How long the `vfork` child of step 6 still runs after its parent's death.
const ORPHAN_MS: u64 = 60;
/// No process has this PID.
const NO_PID: i32 = 30_000;

/// Whether to print the OK lines.
static LOUD: AtomicBool = AtomicBool::new(true);

fn ok(what: &[u8]) {
    if LOUD.load(Relaxed) {
        Line::new().push(b"sigtest: ").push(what).push(b" OK\n").print();
    }
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    if args.arg(1) == Some(b"quiet") {
        LOUD.store(false, Relaxed);
    }
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"sigtest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn me() -> i32 {
    sys::getpid() as i32
}

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID, or a negative errno.
fn spawn(child: impl FnOnce() -> i32) -> i32 {
    match sys::fork() {
        0 => sys::exit(child()),
        pid => pid as i32,
    }
}

/// Reaps child `pid`; its wait status, or -1.
fn status_of(pid: i32) -> i32 {
    let mut status = -1;
    if pid > 0 && sys::wait4(pid, &mut status, 0) == i64::from(pid) { status } else { -1 }
}

/// Whether `child`, run in a child process, exits with code 0.
fn passes(child: impl FnOnce() -> bool) -> bool {
    status_of(spawn(|| i32::from(!child()))) == 0
}

/// A pipe, as its read end and its write end.
fn pipe(flags: u32) -> Option<(u32, u32)> {
    let mut fds = [0; 2];
    (sys::pipe2(&mut fds, flags) == 0).then_some((fds[0] as u32, fds[1] as u32))
}

/// Reads one byte; `None` at the end of the file or for an error.
fn read_byte(fd: u32) -> Option<u8> {
    let mut byte = [0u8; 1];
    (sys::read(fd, &mut byte) == 1).then_some(byte[0])
}

/// What a nonblocking `read` of one byte gives, once it is not `-EAGAIN`.
fn poll_byte(fd: u32) -> i64 {
    loop {
        let r = sys::read(fd, &mut [0u8; 1]);
        if r != -EAGAIN {
            return r;
        }
        sys::sched_yield();
    }
}

extern "C" fn kill_myself(_: u64) -> ! {
    kill(me(), SIGKILL);
    sys::exit(1)
}

/// Writes a byte to fd `out`, goes on for a while, and writes another one.
extern "C" fn outlive_the_parent(out: u64) -> ! {
    sys::write(out as u32, b"1");
    sys::spin_ms(ORPHAN_MS);
    sys::write(out as u32, b"2");
    sys::exit(0)
}

fn run() -> Result<(), u8> {
    sending()
}

/// Steps 1-7: sending, the mask and the default actions.
fn sending() -> Result<(), u8> {
    let child = spawn(|| {
        sys::spin_ms(LONG_MS);
        1
    });
    check(child > 0 && kill(child, SIGTERM) == 0 && status_of(child) == SIGTERM, 1)?;
    ok(b"a default signal kills a child");

    // 265 is 9 in its low 8 bits.
    for sig in [65, -1, 265] {
        check(kill(me(), sig) == -EINVAL && sys::tkill(me(), sig) == -EINVAL, 2)?;
    }
    check(kill(NO_PID, SIGTERM) == -ESRCH && kill(NO_PID, 0) == -ESRCH && kill(me(), 0) == 0, 2)?;
    check(sys::tkill(0, 0) == -EINVAL && sys::tkill(me(), 0) == 0, 2)?;
    ok(b"kill checks its arguments");

    let ignored = || {
        let set = sys::sigaction_raw(SIGUSR1, &[SIG_IGN, 0, 0, 0]) == 0 && sys::sigaction_get(SIGUSR1)[0] == SIG_IGN;
        let kept = sys::sigaction_get(SIGTSTP)[0] == SIG_DFL;
        set && kept && [SIGUSR1, SIGCHLD as i32, SIGTSTP].iter().all(|&sig| kill(me(), sig) == 0)
    };
    check(passes(ignored), 3)?;
    // Nobody can change what these two do.
    check(sys::sigaction_raw(SIGKILL, &[SIG_IGN, 0, 0, 0]) == -EINVAL, 3)?;
    ok(b"ignored signals do nothing");

    let (from, to) = pipe(0).ok_or(4)?;
    let child = spawn(|| {
        sys::sigprocmask(SIG_BLOCK, sigbit(SIGTERM));
        kill(me(), SIGTERM);
        sys::write(to, b"w");
        sys::sigprocmask(SIG_UNBLOCK, sigbit(SIGTERM));
        1
    });
    sys::close(to);
    check(read_byte(from) == Some(b'w') && status_of(child) == SIGTERM, 4)?;
    sys::close(from);
    let child = spawn(|| {
        sys::sigprocmask(SIG_BLOCK, sigbit(SIGKILL) | sigbit(SIGUSR1));
        if sys::blocked() == sigbit(SIGUSR1) {
            kill(me(), SIGKILL);
        }
        1
    });
    check(status_of(child) == SIGKILL, 4)?;
    ok(b"a blocked signal waits");

    check(kill(1, SIGKILL) == 0 && kill(1, 0) == 0, 5)?;
    ok(b"PID 1 survives SIGKILL");

    let mut stack = [0u8; 16 * 1024];
    let child = sys::vfork_run(kill_myself, 0, &mut stack);
    check(status_of(child as i32) == SIGKILL, 6)?;
    // This process kills its child, which sleeps in `vfork`. The grandchild
    // goes on in the memory of its dead parent.
    let (from, to) = pipe(O_NONBLOCK).ok_or(6)?;
    let parent = spawn(|| {
        sys::vfork_run(outlive_the_parent, u64::from(to), &mut stack);
        1
    });
    sys::close(to);
    check(poll_byte(from) == 1 && kill(parent, SIGKILL) == 0 && status_of(parent) == SIGKILL, 6)?;
    // Still nothing new to read: the grandchild has not finished.
    check(sys::read(from, &mut [0u8; 1]) == -EAGAIN, 6)?;
    check(poll_byte(from) == 1 && poll_byte(from) == 0, 6)?;
    sys::close(from);
    ok(b"vfork and SIGKILL");

    let child = spawn(|| {
        sys::breakpoint();
        1
    });
    check(status_of(child) == SIGTRAP, 7)?;
    ok(b"brk gives SIGTRAP");
    Ok(())
}
