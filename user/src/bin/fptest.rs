// SPDX-License-Identifier: GPL-2.0-only
//! The FP/SIMD registers of a process (M6 plan, Task 6): `v0`-`v31`, `FPSR`
//! and `FPCR` survive system calls, preemption and a failed `execve`, a
//! `fork` child gets a copy, and a new program starts with zeros. Each step
//! prints `fptest: <what> OK`, or `fptest: FAIL step N` and returns N. With
//! `argv[1] == "quiet"` it prints only failures; with `argv[1] == "zero"` it
//! only checks for zeros (step 5 execs it so). Linux counterpart: none
//! (`tools/testing/selftests/arm64/fp` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use sys::{ENOENT, ENOEXEC, Line, fp_check, fp_check_for, fp_fill};

/// How long the two processes of step 4 each check their registers: many
/// ticks of 4 ms.
const PREEMPT_MS: u64 = 60;

/// Whether to print the OK lines.
static LOUD: AtomicBool = AtomicBool::new(true);

fn ok(what: &[u8]) {
    if LOUD.load(Relaxed) {
        Line::new().push(b"fptest: ").push(what).push(b" OK\n").print();
    }
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    // Before anything else can change a register.
    let zero = fp_check(0);
    match args.arg(1) {
        Some(b"zero") => return i32::from(!zero),
        Some(b"quiet") => LOUD.store(false, Relaxed),
        _ => {}
    }
    match run(zero) {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"fptest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID; `None` if the fork failed.
fn spawn(child: fn() -> i32) -> Option<i32> {
    match sys::fork() {
        0 => sys::exit(child()),
        pid if pid > 0 => Some(pid as i32),
        _ => None,
    }
}

/// Whether child `pid` exits with code 0.
fn exits_0(pid: i32) -> bool {
    let mut status = -1;
    sys::wait4(pid, &mut status, 0) == i64::from(pid) && status == 0
}

/// The address of a NUL-ended byte string, for `execve`.
fn addr(s: &[u8]) -> u64 {
    s.as_ptr() as u64
}

/// Execs `path` with `argv` and returns the error.
fn exec(path: &[u8], argv: &[u64]) -> i64 {
    let envp = [0u64];
    sys::execve(addr(path), argv.as_ptr() as u64, envp.as_ptr() as u64)
}

fn run(zero: bool) -> Result<(), u8> {
    check(zero, 1)?;
    ok(b"a new program starts with zeros");

    fp_fill(3);
    check(sys::getpid() > 0 && fp_check(3), 2)?;
    check(sys::sched_yield() == 0 && fp_check(3), 2)?;
    ok(b"a system call keeps the registers");

    // 3. The child runs while the parent waits, so each one's values are
    // out of the CPU while the other's are in.
    fp_fill(4);
    let child = spawn(|| {
        if !fp_check(4) {
            return 1;
        }
        fp_fill(5);
        sys::sched_yield();
        i32::from(!fp_check(5))
    })
    .ok_or(3)?;
    check(exits_0(child) && fp_check(4), 3)?;
    ok(b"a fork child starts with the parent's values, and changes stay separate");

    // 4. Both on CPU 0, or nothing would switch them out.
    check(sys::sched_setaffinity(1) == 0, 4)?;
    let checker = |child: fn() -> i32| spawn(child).ok_or(4u8);
    let a = checker(|| {
        fp_fill(1);
        i32::from(!fp_check_for(1, PREEMPT_MS))
    })?;
    let b = checker(|| {
        fp_fill(2);
        i32::from(!fp_check_for(2, PREEMPT_MS))
    })?;
    let (a, b) = (exits_0(a), exits_0(b));
    check(a && b, 4)?;
    ok(b"two processes keep their own values under preemption");

    fp_fill(6);
    let argv = [addr(b"fptest\0"), addr(b"zero\0"), 0];
    check(exec(b"/nope\0", &argv) == -ENOENT && fp_check(6), 5)?;
    check(exec(b"/junk\0", &argv) == -ENOEXEC && fp_check(6), 5)?;
    let child = spawn(|| {
        fp_fill(7);
        let argv = [addr(b"fptest\0"), addr(b"zero\0"), 0];
        exec(b"/fptest\0", &argv);
        100
    })
    .ok_or(5)?;
    check(exits_0(child), 5)?;
    ok(b"a failed exec keeps them; a new program does not see them");
    Ok(())
}
