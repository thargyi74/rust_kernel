// SPDX-License-Identifier: GPL-2.0-only
//! `vfork` (M6 plan, Task 9): the child runs in its parent's memory, and the
//! parent sleeps until the child has a new program or has ended. Each step
//! prints `vforktest: <what> OK`, or `vforktest: FAIL step N` and returns N.
//! With `argv[1] == "quiet"` it prints only failures; with `load` it says on
//! fd 2 what works, for `loadtest`; with `argv[1] == "wait"` it only waits for
//! its starter's word and exits 5 (step 2 execs it so, and `sigtest`).
//! Linux counterpart: none (`tools/testing/selftests/exec` and `clone3` have
//! similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use sys::{
    AT_FDCWD, CLONE_FS, CLONE_VFORK, CLONE_VM, EINVAL, ENOENT, Line, O_CLOEXEC, O_RDONLY, POLLIN, PollFd, SIGCHLD,
    VFORK, WAIT_FD, WNOHANG,
};

/// How long a child spins before it writes: many ticks of 4 ms, so a parent
/// that does not sleep runs first.
const SPIN_MS: u64 = 20;
/// How long the program that step 2 execs waits for a word that does not come.
/// It would not come if the parent slept until the program's end.
const WAIT_LIMIT_MS: u64 = 20_000;
/// Past the program and far below the stack: no area holds it.
const UNMAPPED: u64 = 0x50_0000;
const PAGE: u64 = 4096;

/// What the last child wrote.
static VALUE: AtomicU64 = AtomicU64::new(0);

fn ok(what: &[u8]) {
    sys::report_ok(b"vforktest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    match args.arg(1) {
        Some(b"wait") => {
            sys::ppoll(&mut [PollFd::new(WAIT_FD as i32, POLLIN)], Some(WAIT_LIMIT_MS));
            return 5;
        }
        mode => sys::set_mode(mode),
    }
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"vforktest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

/// Reaps child `pid`; its wait status, or -1.
fn status_of(pid: i64) -> i32 {
    let mut status = -1;
    if pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid { status } else { -1 }
}

extern "C" fn write_late(value: u64) -> ! {
    sys::spin_ms(SPIN_MS);
    VALUE.store(value, Relaxed);
    sys::exit(3)
}

extern "C" fn exec_nothing(value: u64) -> ! {
    let none = [0u64];
    let error = sys::execve(c"/nope".as_ptr() as u64, none.as_ptr() as u64, none.as_ptr() as u64);
    if error != -ENOENT {
        sys::exit(1);
    }
    sys::spin_ms(SPIN_MS);
    VALUE.store(value, Relaxed);
    sys::exit(7)
}

extern "C" fn write_and_fault(value: u64) -> ! {
    VALUE.store(value, Relaxed);
    sys::fill(UNMAPPED, 1, 1, 1);
    sys::exit(1)
}

/// Puts `/etc/message` on fd 0, in the child's own table.
extern "C" fn replace_fd_0(_: u64) -> ! {
    let closed = sys::close(0) == 0;
    let opened = sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0) == 0;
    let mut byte = [0u8; 1];
    let read = sys::read(0, &mut byte) == 1 && byte[0] == sys::message_byte(0);
    sys::exit(i32::from(!(closed && opened && read)))
}

fn run() -> Result<(), u8> {
    let mut stack = [0u8; 16 * 1024];

    // The value first: `wait4` would hide a parent that ran too early.
    let pid = sys::vfork_run(write_late, 1, &mut stack);
    check(pid > 0 && VALUE.load(Relaxed) == 1, 1)?;
    check(status_of(pid) == 3 << 8, 1)?;
    ok(b"the child's write is seen, and the parent did not run early");

    // The program gets only `WAIT_FD` of this pipe.
    let mut fds = [0; 2];
    check(sys::pipe2(&mut fds, O_CLOEXEC) == 0, 2)?;
    let (word, tell) = (fds[0] as u32, fds[1] as u32);
    check(sys::dup3(word, WAIT_FD, 0) == i64::from(WAIT_FD), 2)?;
    let argv = [c"vforktest".as_ptr().cast(), c"wait".as_ptr().cast(), core::ptr::null()];
    let pid = sys::vfork_exec(c"/vforktest", &argv);
    let mut status = -1;
    check(pid > 0 && sys::wait4(pid as i32, &mut status, WNOHANG) == 0, 2)?;
    check(sys::write(tell, b"g") == 1, 2)?;
    check(status_of(pid) == 5 << 8 && VALUE.load(Relaxed) == 1, 2)?;
    check([word, tell, WAIT_FD].iter().all(|&fd| sys::close(fd) == 0), 2)?;
    ok(b"exec releases the parent");

    let pid = sys::vfork_run(exec_nothing, 2, &mut stack);
    check(pid > 0 && VALUE.load(Relaxed) == 2, 3)?;
    check(status_of(pid) == 7 << 8, 3)?;
    check(status_of(sys::vfork_exec(c"/nope", &argv)) == 127 << 8, 3)?;
    ok(b"a failed exec keeps the parent asleep");

    // The child's end must not take the shared memory with it: old pages
    // and new ones still work.
    let pid = sys::vfork_run(write_and_fault, 4, &mut stack);
    check(pid > 0 && VALUE.load(Relaxed) == 4, 4)?;
    check(status_of(pid) == 11, 4)?;
    let heap = sys::brk(0);
    check(sys::brk(heap + PAGE) == heap + PAGE && sys::filled(heap, PAGE, 1, 0), 4)?;
    sys::fill(heap, PAGE, 1, 0x44);
    check(sys::filled(heap, PAGE, 1, 0x44) && sys::brk(heap) == heap, 4)?;
    ok(b"a child killed by a fault wakes the parent");

    // Fd 0 is the console, open for writing too; the child's file is not.
    let pid = sys::vfork_run(replace_fd_0, 0, &mut stack);
    check(status_of(pid) == 0 && sys::write(0, b"") == 0, 5)?;
    ok(b"fds are separate");

    for flags in [CLONE_VM, CLONE_VM | SIGCHLD, CLONE_VFORK | SIGCHLD, VFORK | CLONE_FS] {
        check(sys::clone(flags) == -EINVAL, 6)?;
    }
    ok(b"other flag words give -EINVAL");
    Ok(())
}
