// SPDX-License-Identifier: GPL-2.0-only
//! Pipes from user space: `pipe2`, blocking and `O_NONBLOCK` reads and
//! writes, EOF, `-EPIPE`, what a failed `pipe2` leaves behind, a program
//! with its output on a pipe, and atomic writes (M5 plan, Tasks 11-12; step
//! 10 is M5's exit test); small `writev`s and `ppoll` (M6 plan, Tasks 14
//! and 17); `readv` and `sendfile` (M7 leftovers plan, Task 2). Each step
//! prints `pipetest: <what> OK`, or
//! `pipetest: FAIL step N` and returns N. With `argv[1] == "quiet"` it
//! prints only failures; with `load` it says on fd 2 what works, for
//! `loadtest`. It must start with only fds 0-2 open; each step
//! starts and ends that way too, so a new pipe is always fds 3 and 4.
//! Linux counterpart: none (`tools/testing/selftests` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{
    AT_FDCWD, EAGAIN, EBADF, EFAULT, EINVAL, EMFILE, EPIPE, Line, MESSAGE_LEN, O_APPEND, O_CLOEXEC, O_NONBLOCK,
    O_RDONLY, POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, PollFd, SEEK_CUR, SEEK_SET, SIG_DFL, SIG_IGN, SIGPIPE, close,
    dup3, lseek, message_byte, piece, piece_mut, pipe2, pipe2_raw, ppoll, read, readv, sched_yield, sendfile, spin_ms,
    write, writev,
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


fn ok(what: &[u8]) {
    sys::report_ok(b"pipetest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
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
    two_processes()?;
    cat_through_a_pipe()?;
    atomic_writes()?;
    small_writev()?;
    poll_pipes()?;
    readv_from_a_pipe()?;
    sendfile_to_a_pipe()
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

/// Sets what `SIGPIPE` does. By default it would end this program at a write
/// with no reader; ignored, the write gives `-EPIPE`. A child inherits it.
fn on_sigpipe(action: u64) -> bool {
    sys::sigaction(SIGPIPE, action, 0, 0) == 0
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
    check(on_sigpipe(SIG_IGN) && write(W, b"x") == -EPIPE && close(W) == 0, 5)?;
    check(on_sigpipe(SIG_DFL), 5)?;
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

/// Steps 8-9: one process sleeps, and the other one ends the wait. First
/// the parent sleeps and the child closes its end by exiting. But an exit
/// wakes the parent wherever it sleeps, so then the child sleeps: only the
/// close itself can wake it.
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
    check(new_pipe(0), 8)?;
    let child = spawn(|| if close(W) == 0 && gives(b"") { 0 } else { 1 });
    spin_ms(20);
    check(close(W) == 0 && exits_0(child) && close(R) == 0, 8)?;
    ok(b"a blocked reader wakes at EOF");

    // The pipe is full before each child starts, so however long a process
    // waits for the CPU, only the last write can see the reader go.
    let full = [b'f'; 2 * PIPE_BUF];
    check(on_sigpipe(SIG_IGN), 9)?;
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
    check(new_pipe(0) && write(W, &full) == 8192, 9)?;
    let child = spawn(|| if close(R) == 0 && write(W, &[b'x'; 100]) == -EPIPE { 0 } else { 1 });
    spin_ms(20);
    check(close(R) == 0 && exits_0(child) && close(W) == 0, 9)?;
    check(on_sigpipe(SIG_DFL), 9)?;
    ok(b"a blocked writer gets -EPIPE when the reader goes");
    Ok(())
}

/// Step 10: the M5 exit test. The message is larger than the pipe, so both
/// sides must sleep and wake each other.
fn cat_through_a_pipe() -> Result<(), u8> {
    check(new_pipe(O_CLOEXEC), 10)?;
    let child = spawn(|| {
        if dup3(W, 1, 0) != 1 {
            return 1;
        }
        // `cat` exits with 2 if exec left `R` or `W` open.
        let argv = [c"cat".as_ptr() as u64, c"/etc/message".as_ptr() as u64, 0];
        let envp = [0u64];
        sys::execve(c"/cat".as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
        127
    });
    check(close(W) == 0, 10)?;
    let mut buf = [0u8; 100];
    let mut total = 0;
    loop {
        let n = read(R, &mut buf);
        check(n >= 0, 10)?;
        if n == 0 {
            break;
        }
        for &b in &buf[..n as usize] {
            check(b == message_byte(total), 10)?;
            total += 1;
        }
    }
    // EOF came before anybody reaped `cat`: its exit closed the write end.
    check(total == MESSAGE_LEN && exits_0(child) && close(R) == 0, 10)?;
    ok(b"cat /etc/message through a pipe: 12288 bytes, then EOF");
    Ok(())
}

/// How many records each writer of step 11 writes.
const RECORDS: usize = 8;

/// A writer of step 11: `RECORDS` atomic writes, all of `letter`.
fn write_records(letter: u8) -> i32 {
    let record = [letter; PIPE_BUF];
    if close(R) != 0 {
        return 1;
    }
    for _ in 0..RECORDS {
        if write(W, &record) != PIPE_BUF as i64 {
            return 2;
        }
    }
    0
}

/// Step 11: two writers fight for a pipe that is often partly full.
fn atomic_writes() -> Result<(), u8> {
    check(new_pipe(0), 11)?;
    let a = spawn(|| write_records(b'A'));
    let b = spawn(|| write_records(b'B'));
    check(close(W) == 0, 11)?;
    let mut buf = [0u8; 1000];
    let mut total = 0;
    let mut letter = 0;
    // How many records began with `A`, and with `B`.
    let mut records = [0; 2];
    loop {
        let n = read(R, &mut buf);
        check(n >= 0, 11)?;
        if n == 0 {
            break;
        }
        for &byte in &buf[..n as usize] {
            if total % PIPE_BUF == 0 {
                letter = byte;
                check(byte == b'A' || byte == b'B', 11)?;
                records[usize::from(byte - b'A')] += 1;
            }
            check(byte == letter, 11)?;
            total += 1;
        }
        // A wake-up does not preempt: without this the pipe would be empty
        // before a writer ran, and the writers would never meet.
        sched_yield();
    }
    check(records == [RECORDS; 2] && total == 2 * RECORDS * PIPE_BUF, 11)?;
    check(exits_0(a) && exits_0(b) && close(R) == 0, 11)?;
    ok(b"two writers' 4096-byte records stay whole");
    Ok(())
}

/// Step 12: a `writev` of at most `PIPE_BUF` bytes goes in whole or not at
/// all.
fn small_writev() -> Result<(), u8> {
    let big = [b'w'; PIPE_BUF];
    let pieces = |a: usize, b: usize| [piece(&big[..a]), [0, 0], piece(&big[..b])];
    // 50 bytes stay free.
    check(new_pipe(O_NONBLOCK) && write(W, &big) == 4096 && write(W, &big[..4046]) == 4046, 12)?;
    // Piece by piece, the first two would give 40.
    check(writev(W, &pieces(40, 60)) == -EAGAIN && writev(W, &pieces(40, 4056)) == -EAGAIN, 12)?;
    // A larger one may be split.
    check(writev(W, &pieces(40, 4057)) == 40, 12)?;
    // Nothing else went in: 10 bytes are free now.
    check(write(W, &big[..11]) == -EAGAIN && write(W, &big[..10]) == 10 && write(W, b"x") == -EAGAIN, 12)?;
    check(close_both(), 12)?;

    check(new_pipe(O_NONBLOCK), 12)?;
    let mut text = [0u8; 100];
    for (i, b) in text.iter_mut().enumerate() {
        *b = message_byte(i);
    }
    check(writev(W, &[piece(&text[..40]), [0, 0], piece(&text[40..])]) == 100, 12)?;
    let mut buf = [0u8; 200];
    check(read(R, &mut buf) == 100 && buf[..100] == text, 12)?;
    check(writev(W, &[piece(&text[..40]), [0, 0], [UNMAPPED, 60]]) == -EFAULT, 12)?;
    check(read(R, &mut buf) == -EAGAIN && close_both(), 12)?;
    ok(b"a small writev is one record");
    Ok(())
}

/// Whether `ppoll` on `fd`, asked for `events`, says `want` at once.
fn polls(fd: u32, events: i16, want: i16) -> bool {
    let mut fds = [PollFd::new(fd as i32, events)];
    ppoll(&mut fds, Some(0)) == i64::from(want != 0) && fds[0].revents == want
}

/// Waits until the parent sleeps, then writes a byte.
fn write_later() -> i32 {
    if close(R) != 0 {
        return 1;
    }
    spin_ms(20);
    i32::from(write(W, b"x") != 1)
}

/// Step 13: `ppoll` on both ends, its bad arguments, and a wake-up.
fn poll_pipes() -> Result<(), u8> {
    let both = POLLIN | POLLOUT;
    check(new_pipe(0) && polls(R, both, 0) && polls(W, both, POLLOUT), 13)?;
    check(write(W, b"a") == 1 && polls(R, both, POLLIN) && polls(R, 0, 0), 13)?;
    // One byte less than a whole record is free.
    check(write(W, &[b'a'; PIPE_BUF]) == PIPE_BUF as i64 && polls(W, both, 0), 13)?;
    check(read(R, &mut [0]) == 1 && polls(W, both, POLLOUT), 13)?;
    // Four entries at once; a negative fd gives no answer.
    let mut fds = [PollFd::new(R as i32, both), PollFd::new(-1, both), PollFd::new(60, both), PollFd::new(W as i32, both)];
    check(ppoll(&mut fds, None) == 3, 13)?;
    check(fds.map(|fd| fd.revents) == [POLLIN, 0, POLLNVAL, POLLOUT], 13)?;
    // The other side goes: that is said without being asked for.
    check(close(R) == 0 && polls(W, 0, POLLERR) && close(W) == 0, 13)?;
    check(new_pipe(0) && close(W) == 0 && polls(R, 0, POLLHUP) && close(R) == 0, 13)?;

    let mut many = [PollFd::new(-1, both); 65];
    check(ppoll(&mut many, Some(0)) == -EINVAL && ppoll(&mut many[..64], Some(0)) == 0, 13)?;
    check(sys::ppoll_raw(UNMAPPED, 1, 0, 0) == -EFAULT && sys::ppoll_raw(0, 0, UNMAPPED, 0) == -EFAULT, 13)?;
    let blocked = sys::blocked();
    check(sys::ppoll_mask(5, u64::MAX) == 0 && sys::blocked() == blocked, 13)?;

    check(new_pipe(0), 13)?;
    let mut fds = [PollFd::new(R as i32, POLLIN)];
    check(ppoll(&mut fds, Some(5)) == 0, 13)?;
    let child = spawn(write_later);
    check(ppoll(&mut fds, None) == 1 && fds[0].revents == POLLIN && gives(b"x"), 13)?;
    check(exits_0(child) && close_both(), 13)?;
    ok(b"ppoll on pipes");
    Ok(())
}

/// Step 14: a `readv` is one read.
fn readv_from_a_pipe() -> Result<(), u8> {
    let mut buf = [0u8; 13];
    check(new_pipe(0) && write(W, b"abc") == 3, 14)?;
    let (a, b) = buf.split_at_mut(3);
    // The first piece is full, and the pipe is empty: a read of its own for the
    // second piece would wait for ever.
    check(readv(R, &[piece_mut(a), piece_mut(b)]) == 3 && buf[..3] == *b"abc", 14)?;
    // The bytes for a bad piece stay in the pipe.
    check(write(W, b"0123456789") == 10, 14)?;
    check(readv(R, &[piece_mut(&mut buf[..5]), [UNMAPPED, 5]]) == 5 && buf[..5] == *b"01234", 14)?;
    check(gives(b"56789") && close_both(), 14)?;
    ok(b"a readv is one read, and loses no byte");
    Ok(())
}

/// Where step 15 has the message open.
const FILE: u32 = 5;

/// Whether the next `n` bytes from `R` are the message's from `from` on.
fn message_comes(from: usize, n: usize) -> bool {
    let mut buf = [0u8; 2 * PIPE_BUF];
    let whole = read(R, &mut buf[..n]) == n as i64;
    whole && buf[..n].iter().enumerate().all(|(i, &b)| b == message_byte(from + i))
}

/// Step 15: `sendfile` into a pipe goes in whole chunks of `PIPE_BUF` bytes, and
/// the position of the file moves by what went in.
fn sendfile_to_a_pipe() -> Result<(), u8> {
    let filler = [b'-'; PIPE_BUF];
    let position = || lseek(FILE, 0, SEEK_CUR);
    check(new_pipe(O_NONBLOCK), 15)?;
    check(sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0) == i64::from(FILE), 15)?;
    // 5,192 bytes are free: room for one chunk, and not for two.
    check(write(W, &filler[..3000]) == 3000, 15)?;
    check(sendfile(W, FILE, None, MESSAGE_LEN) == 4096 && position() == 4096, 15)?;
    check(read(R, &mut [0u8; 3000]) == 3000 && message_comes(0, 4096), 15)?;
    check(sendfile(W, FILE, None, MESSAGE_LEN) == 8192 && position() == 12_288, 15)?;
    check(message_comes(4096, 8192), 15)?;

    // 100 bytes are free.
    check(write(W, &filler) == 4096 && write(W, &filler[..3996]) == 3996 && lseek(FILE, 0, SEEK_SET) == 0, 15)?;
    check(sendfile(W, FILE, None, 200) == -EAGAIN && position() == 0, 15)?;
    check(sendfile(W, FILE, None, 100) == 100 && position() == 100, 15)?;

    // Nobody reads: `-EPIPE`, and the signal, which ends a child.
    check(close(R) == 0, 15)?;
    let child = spawn(|| {
        sendfile(W, FILE, None, 100);
        0
    });
    let mut status = -1;
    check(child > 0 && sys::wait4(child as i32, &mut status, 0) == child && status == SIGPIPE, 15)?;
    check(on_sigpipe(SIG_IGN) && sendfile(W, FILE, None, 100) == -EPIPE && position() == 100, 15)?;
    check(on_sigpipe(SIG_DFL) && close(W) == 0 && close(FILE) == 0, 15)?;
    ok(b"sendfile into a pipe goes in whole chunks");
    Ok(())
}
