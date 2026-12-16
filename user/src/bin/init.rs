// SPDX-License-Identifier: GPL-2.0-only
//! `/init`, PID 1 (M4 plan, Task 17): runs each test program as its child,
//! reaps it and any orphan it has adopted, prints how each one ended, and
//! powers the machine off with `reboot`. With `argv[1] == "exit"` it exits
//! at once, which the kernel must refuse (the `init-exit` scenario).
//! Linux counterpart: none in the kernel tree; it is what `kernel_init`
//! execs (`init/main.c:1554-1628`).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::Line;

/// `ECHILD` (`errno-base.h:14`).
const ECHILD: i64 = 10;

/// A child's exit code when its `execve` fails (a shell's "command not
/// found").
const EXEC_FAILED: i32 = 127;

/// The programs, in the order they run: the path, then `argv`. Every
/// string ends in a NUL, as `execve` wants.
const PROGRAMS: [(&[u8], &[&[u8]]); 5] = [
    (b"/hello\0", &[b"hello\0"]),
    (b"/fault\0", &[b"fault\0", b"kernel\0"]),
    (b"/fault\0", &[b"fault\0", b"stack\0"]),
    (b"/undef\0", &[b"undef\0"]),
    (b"/forktest\0", &[b"forktest\0"]),
];

/// The most `argv` strings a program in `PROGRAMS` has.
const MAX_ARGS: usize = 3;
/// The most of `init`'s own environment strings passed on to a child.
const MAX_ENV: usize = 8;

fn main(args: &sys::Args) -> i32 {
    if args.arg(1) == Some(b"exit") {
        return 3;
    }
    // Each child gets `init`'s own environment (`HOME=/`, `TERM=linux`).
    let mut envp = [0u64; MAX_ENV + 1];
    for (i, slot) in envp.iter_mut().take(MAX_ENV).enumerate() {
        match args.env(i) {
            // The kernel's copy of the string, which ends in a NUL.
            Some(s) => *slot = s.as_ptr() as u64,
            None => break,
        }
    }
    for (path, argv) in PROGRAMS {
        if !run(path, argv, &envp) {
            return 1;
        }
    }
    // An orphan that exits after the last program is still ours to reap.
    if !reap_orphans() {
        return 1;
    }
    let e = sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
    Line::new().push(b"init: FAIL: reboot gave ").int(e).push(b"\n").print();
    1
}

/// Forks a child that execs `path` with `argv` and `envp` (or exits 127),
/// then waits until that child is reaped, reporting any orphan reaped on
/// the way. False if a call failed.
fn run(path: &[u8], argv: &[&[u8]], envp: &[u64]) -> bool {
    let name = argv[0].strip_suffix(b"\0").unwrap_or(argv[0]);
    let mut argp = [0u64; MAX_ARGS + 1];
    for (slot, arg) in argp.iter_mut().zip(argv) {
        *slot = arg.as_ptr() as u64;
    }
    let pid = sys::fork();
    if pid == 0 {
        sys::execve(path.as_ptr() as u64, argp.as_ptr() as u64, envp.as_ptr() as u64);
        sys::exit(EXEC_FAILED);
    }
    if pid < 0 {
        Line::new().push(b"init: FAIL: fork gave ").int(pid).push(b"\n").print();
        return false;
    }
    loop {
        let mut status = 0i32;
        let r = sys::wait4(-1, &mut status, 0);
        if r == pid {
            report(name, pid, status);
            return true;
        }
        if r > 0 {
            Line::new().push(b"init: reaped orphan [").int(r).push(b"]\n").print();
            continue;
        }
        Line::new().push(b"init: FAIL: wait4 gave ").int(r).push(b"\n").print();
        return false;
    }
}

/// Prints how child `name[pid]` ended, from its wait status: an exit code
/// in bits 8-15, or the killing signal in bits 0-6 (`exit.c:1096`).
fn report(name: &[u8], pid: i64, status: i32) {
    let mut line = Line::new();
    line.push(b"init: ").push(name).push(b"[").int(pid);
    let signal = status & 0x7f;
    if signal == 0 {
        line.push(b"] exited with code ").int(i64::from((status >> 8) & 0xff));
    } else {
        line.push(b"] killed by signal ").int(i64::from(signal));
    }
    line.push(b"\n").print();
}

/// Reaps every child left (orphans `init` adopted) until `-ECHILD`.
/// False if `wait4` gave any other error.
fn reap_orphans() -> bool {
    loop {
        let mut status = 0i32;
        let r = sys::wait4(-1, &mut status, 0);
        if r > 0 {
            Line::new().push(b"init: reaped orphan [").int(r).push(b"]\n").print();
        } else if r == -ECHILD {
            return true;
        } else {
            Line::new().push(b"init: FAIL: wait4 gave ").int(r).push(b"\n").print();
            return false;
        }
    }
}
