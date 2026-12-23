// SPDX-License-Identifier: GPL-2.0-only
//! Pipes from user space: `pipe2`, blocking and `O_NONBLOCK` reads and
//! writes, EOF, `-EPIPE`, and what a failed `pipe2` leaves behind (M5 plan,
//! Task 11). Each step prints `pipetest: <what> OK`, or
//! `pipetest: FAIL step N` and returns N. With `argv[1] == "quiet"` it
//! prints only failures. It must start with only fds 0-2 open; each step
//! starts and ends that way too, so a new pipe is always fds 3 and 4.
//! Linux counterpart: none (`tools/testing/selftests` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use sys::{
    AT_FDCWD, EAGAIN, EBADF, EFAULT, EINVAL, EMFILE, EPIPE, Line, O_APPEND, O_NONBLOCK, O_RDONLY, close, dup3, pipe2,
    pipe2_raw, read, spin_ms, write,
};

/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// The first byte of the text: mapped, but read-only.
const TEXT: u64 = 0x40_0000;
/// How many fds a process can have.
const FD_SLOTS: u32 = 64;
/// The largest write that is atomic. A pipe holds two of them.
const PIPE_BUF: usize = 4096;
/// The read end and the write end of every step's pipe.
const R: u32 = 3;
const W: u32 = 4;

/// Whether to print the OK lines.
static LOUD: AtomicBool = AtomicBool::new(true);

fn ok(what: &[u8]) {
    if LOUD.load(Relaxed) {
        Line::new().push(b"pipetest: ").push(what).push(b" OK\n").print();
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
            Line::new().push(b"pipetest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run() -> Result<(), u8> {
    one_process()?;
    failed_pipe2()?;
    two_processes()
}

/// Whether `pipe2(flags)` works and gives fds `R` and `W`.
fn new_pipe(flags: u32) -> bool {
    let mut fds = [-1; 2];
    pipe2(&mut fds, flags) == 0 && fds == [R as i32, W as i32]
}

/// Whether one read of up to 16 bytes from `R` gives exactly `want`.
fn gives(want: &[u8]) -> bool {
    let mut buf = [0xffu8; 16];
    read(R, &mut buf) == want.len() as i64 && &buf[..want.len()] == want
}

/// Closes `R` and `W`, which must both be open.
fn close_both() -> bool {
    close(R) == 0 && close(W) == 0
}

/// Steps 1-5: both ends in one process, so nothing here may block.
fn one_process() -> Result<(), u8> {
    let mut buf = [0u8; 100];
    check(new_pipe(0), 1)?;
    check(write(W, b"hello") == 5 && gives(b"hello"), 1)?;
    check(read(W, &mut buf) == -EBADF && write(R, b"x") == -EBADF, 1)?;
    check(close_both(), 1)?;
    ok(b"pipe2 gives a read end and a write end");

    check(new_pipe(0) && write(W, b"hello") == 5, 2)?;
    check(sys::read_raw(R, UNMAPPED, 5) == -EFAULT && gives(b"hello"), 2)?;
    check(close_both(), 2)?;
    ok(b"read with a bad buffer keeps the data");

    let big = [b'b'; 5000];
    check(new_pipe(O_NONBLOCK) && read(R, &mut buf) == -EAGAIN, 3)?;
    check(write(W, &big[..PIPE_BUF]) == 4096 && write(W, &big[..PIPE_BUF]) == 4096, 3)?;
    check(write(W, b"x") == -EAGAIN, 3)?;
    // One byte free: too little for an atomic write of 4096.
    check(read(R, &mut buf[..1]) == 1 && write(W, &big[..PIPE_BUF]) == -EAGAIN && write(W, b"x") == 1, 3)?;
    // A larger write takes what fits.
    check(read(R, &mut buf) == 100 && write(W, &big) == 100, 3)?;
    check(close_both(), 3)?;
    ok(b"nonblocking empty and full");

    check(new_pipe(0) && write(W, b"end") == 3 && close(W) == 0, 4)?;
    check(gives(b"end") && gives(b"") && gives(b"") && close(R) == 0, 4)?;
    ok(b"EOF after the writer closes");

    check(new_pipe(0) && close(R) == 0, 5)?;
    check(write(W, b"x") == -EPIPE && close(W) == 0, 5)?;
    ok(b"write with no reader gives -EPIPE");
    Ok(())
}

/// Steps 6-7: a `pipe2` that fails takes no fd.
fn failed_pipe2() -> Result<(), u8> {
    check(pipe2_raw(UNMAPPED, 0) == -EFAULT && pipe2_raw(TEXT, 0) == -EFAULT, 6)?;
    let mut fds = [-1; 2];
    check(pipe2(&mut fds, O_APPEND) == -EINVAL && fds == [-1; 2], 6)?;
    check(new_pipe(0) && close_both(), 6)?;
    ok(b"pipe2 with a bad pointer leaks no fd");

    for fd in 4..FD_SLOTS {
        check(dup3(0, fd, 0) == i64::from(fd), 7)?;
    }
    check(pipe2(&mut fds, 0) == -EMFILE, 7)?;
    check(sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0) == 3, 7)?;
    for fd in 3..FD_SLOTS {
        check(close(fd) == 0, 7)?;
    }
    ok(b"pipe2 with one free slot gives -EMFILE");
    Ok(())
}

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID, or a negative errno.
fn spawn(child: fn() -> i32) -> i64 {
    let pid = sys::fork();
    if pid == 0 {
        sys::exit(child());
    }
    pid
}

/// Whether child `pid` ends with exit code 0.
fn exits_0(pid: i64) -> bool {
    let mut status = -1;
    pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid && status == 0
}

/// Steps 8-9: a sleeper that only the other process can wake.
fn two_processes() -> Result<(), u8> {
    check(new_pipe(0), 8)?;
    let child = spawn(|| {
        if close(R) != 0 {
            return 1;
        }
        spin_ms(20);
        // The exit closes `W`.
        if write(W, b"late") == 4 { 0 } else { 2 }
    });
    check(close(W) == 0 && gives(b"late") && gives(b""), 8)?;
    check(exits_0(child) && close(R) == 0, 8)?;
    ok(b"a blocked reader wakes at EOF");

    // The pipe is full before the child starts, so however long this
    // process waits for the CPU, only the write below can see the reader go.
    let full = [b'f'; 2 * PIPE_BUF];
    check(new_pipe(0) && write(W, &full) == 8192, 9)?;
    let child = spawn(|| {
        if close(W) != 0 {
            return 1;
        }
        spin_ms(20);
        // The exit closes `R`.
        0
    });
    check(close(R) == 0 && write(W, &full[..PIPE_BUF]) == -EPIPE, 9)?;
    check(exits_0(child) && close(W) == 0, 9)?;
    ok(b"a blocked writer gets -EPIPE when the reader goes");
    Ok(())
}
