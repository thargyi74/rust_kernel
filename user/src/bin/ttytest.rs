// SPDX-License-Identifier: GPL-2.0-only
//! The terminal (M6 plan, Task 16): lines and their editing, Ctrl-D, a line
//! that is too long, raw mode, keys that come early, the `ioctl`s and
//! nonblocking reads; `ppoll` on it, and `nanosleep` (Task 17); sessions,
//! process groups and Ctrl-C (Task 22). It runs as PID 1 (`rdinit=/ttytest`),
//! and somebody must type: `cargo xtask test` does it in the scenario `tty`,
//! one answer for each `ttytest: ready N`. With `argv[1] == "load"` six other
//! programs are busy all the time (M7 plan, Task 13; scenario `tty-load`): then
//! it has more patience, and waits for no child without a limit. Each step prints
//! `ttytest: <what> OK`, or `ttytest: FAIL step N`; then it powers the machine
//! off. Linux counterpart: none (`tools/testing/selftests/tty` has a few
//! checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use sys::{
    AT_FDCWD, EAGAIN, EBADF, ECHO, EFAULT, EINTR, EINVAL, EIO, ENOTTY, EPERM, ESRCH, F_GETFL, F_SETFL, ICANON, ISIG,
    Line, O_NONBLOCK, O_RDONLY, POLLIN, POLLOUT, PollFd, SIG_BLOCK, SIG_DFL, SIGCHLD, SIGHUP, SIGINT, SIGKILL,
    SIGTTOU, TCGETS, TCSETS, TCSETSF, TIOCSCTTY, TIOCSPGRP, TIOCSTI, nanosleep, ppoll, tcgetpgrp, tcsetpgrp, WNOHANG,
};

/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// How many letters of a line the terminal keeps.
const LONGEST: usize = 4095;
/// How long step 6 lets keys come in before it looks.
const EARLY_MS: u64 = 100;
/// How long the child of step 10 runs, so that its parent surely sleeps when
/// it ends.
const CHILD_MS: u64 = 40;
/// How long a child runs that a signal must end.
const LONG_MS: u64 = 5_000;
/// No process has this PID.
const NO_PID: i32 = 30_000;
/// How long the sleep of 30 ms in step 10 may take, and the same under load.
const SLEEP_LIMIT_MS: u64 = 100;
const SLEEP_LIMIT_LOAD_MS: u64 = 1_000;
/// Under load: how many programs are busy, and how long this one waits for a
/// child.
const BUSY: usize = 6;
const CHILD_LIMIT_MS: u64 = 20_000;

/// How many `SIGCHLD`s have come.
static CHILDREN: AtomicU32 = AtomicU32::new(0);

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
    let result = if sys::under_load() { run_under_load() } else { run() };
    if let Err(step) = result {
        Line::new().push(b"ttytest: FAIL step ").num(u64::from(step)).push(b"\n").print();
    }
    let e = sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
    Line::new().push(b"ttytest: FAIL: reboot gave ").int(e).push(b"\n").print();
    1
}

fn run() -> Result<(), u8> {
    let normal = sys::tcgets(0).map_err(|_| 0)?;
    lines()?;
    long_line()?;
    raw_mode(&normal)?;
    keys_typed_early(&normal)?;
    ioctl_errors(&normal)?;
    nonblocking()?;
    poll_the_terminal(&normal)?;
    sleeping()?;
    job_control(&normal)
}

/// All steps, while [`BUSY`] other programs never stop. Each of them is in a
/// process group of its own, which is never in front of the terminal. Step 0 is
/// their start and their end.
fn run_under_load() -> Result<(), u8> {
    let mut fds = [-1; 2];
    check(sys::pipe2(&mut fds, 0) == 0, 0)?;
    let (from, to) = (fds[0] as u32, fds[1] as u32);
    let busy: [i32; BUSY] = core::array::from_fn(|_| {
        spawn(|| {
            if sys::setpgid(0, 0) == 0 {
                sys::write(to, b"r");
            }
            sys::close(from);
            sys::close(to);
            loop {
                sys::spin_ms(LONG_MS);
            }
        })
    });
    // Step 7 wants fd 3, so both ends are closed again.
    check(busy.iter().all(|&pid| pid > 0) && sys::close(to) == 0, 0)?;
    for _ in 0..BUSY {
        check(sys::read(from, &mut [0; 1]) == 1, 0)?;
    }
    check(sys::close(from) == 0, 0)?;

    run()?;

    // None has ended before: a zombie would give its own status.
    let stopped = busy.map(|pid| sys::kill(pid, SIGKILL) == 0 && status_of(pid) == SIGKILL);
    check(stopped == [true; BUSY], 0)?;
    ok(b"6 other programs were busy all the time");
    Ok(())
}

fn ok(what: &[u8]) {
    Line::new().push(b"ttytest: ").push(what).push(b" OK\n").print();
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

/// Asks for the keys of step `what`.
fn ready(what: &[u8]) {
    Line::new().push(b"ttytest: ready ").push(what).push(b"\n").print();
}

/// One `read` from the terminal must give exactly `want`.
fn read_gives(want: &[u8], step: u8) -> Result<(), u8> {
    let mut buf = [0; 64];
    let n = sys::read(0, &mut buf);
    check(n == want.len() as i64 && buf[..want.len()] == *want, step)
}

/// Steps 1-3: a line comes whole, with its corrections made; Ctrl-D ends a
/// read without a new line, and alone it is the end of the file.
fn lines() -> Result<(), u8> {
    ready(b"1");
    read_gives(b"abc\n", 1)?;
    ok(b"a line");
    ready(b"2");
    read_gives(b"abc\n", 2)?;
    ok(b"erase");
    ready(b"3");
    read_gives(b"xy", 3)?;
    ready(b"3b");
    read_gives(b"", 3)?;
    ok(b"Ctrl-D");
    Ok(())
}

/// Step 4: of a line of 5,000 letters the first 4,095 are kept, and its end.
/// The next line is a clean one.
fn long_line() -> Result<(), u8> {
    ready(b"4");
    let mut buf = [0; 1000];
    let mut done = 0;
    while done <= LONGEST {
        let n = usize::try_from(sys::read(0, &mut buf)).map_err(|_| 4)?;
        check(n > 0 && done + n <= LONGEST + 1, 4)?;
        for (i, &b) in buf[..n].iter().enumerate() {
            let at = done + i;
            // The same rule as `LONG_LINE` in `xtask/src/scenarios.rs`.
            let want = if at == LONGEST { b'\n' } else { b'a' + (at % 26) as u8 };
            check(b == want, 4)?;
        }
        done += n;
    }
    ready(b"4b");
    read_gives(b"ok\n", 4)?;
    ok(b"5,000 letters");
    Ok(())
}

/// `termios` without the flags `off` in `c_lflag`, its fourth word.
fn without(termios: &[u8; 36], off: u32) -> [u8; 36] {
    let mut new = *termios;
    for (byte, off) in new[12..16].iter_mut().zip(off.to_le_bytes()) {
        *byte &= !off;
    }
    new
}

/// Step 5: one key is enough, and Ctrl-C is a byte like any other. The
/// scenario checks that nothing is echoed.
fn raw_mode(normal: &[u8; 36]) -> Result<(), u8> {
    check(sys::tcsets(0, TCSETS, &without(normal, ICANON | ECHO | ISIG)) == 0, 5)?;
    ready(b"5");
    read_gives(b"q", 5)?;
    ready(b"5b");
    read_gives(b"\x03", 5)?;
    ok(b"raw mode");
    Ok(())
}

/// Step 6: half a line typed while the program is busy, in line mode, can be
/// read once the terminal is in raw mode.
fn keys_typed_early(normal: &[u8; 36]) -> Result<(), u8> {
    check(sys::tcsets(0, TCSETS, normal) == 0, 6)?;
    ready(b"6");
    sys::spin_ms(EARLY_MS);
    check(sys::tcsets(0, TCSETS, &without(normal, ICANON | ECHO)) == 0, 6)?;
    // On a slow machine the last keys may still be on their way.
    let mut buf = [0; 4];
    let mut done = 0;
    while done < buf.len() {
        let n = sys::read(0, &mut buf[done..]);
        check(n > 0, 6)?;
        done += n as usize;
    }
    check(&buf == b"half", 6)?;
    ok(b"keys typed early");
    Ok(())
}

/// Step 7: requests that must fail, and settings that come back as they were
/// written.
fn ioctl_errors(normal: &[u8; 36]) -> Result<(), u8> {
    // Refused before it looks at the address.
    check(sys::ioctl_raw(0, TIOCSTI, UNMAPPED) == -ENOTTY, 7)?;
    let file = sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0);
    check(file == 3 && sys::tcgets(3) == Err(-ENOTTY), 7)?;
    check(sys::close(3) == 0 && sys::tcgets(60) == Err(-EBADF), 7)?;
    check(sys::ioctl_raw(0, TCGETS, UNMAPPED) == -EFAULT, 7)?;
    check(sys::ioctl_raw(0, TCSETS, UNMAPPED) == -EFAULT, 7)?;
    check(sys::window_size(0) == Ok([0; 8]), 7)?;
    let raw = without(normal, ICANON | ECHO);
    check(sys::tcgets(0) == Ok(raw), 7)?;
    check(sys::tcsets(0, TCSETSF, normal) == 0 && sys::tcgets(0) == Ok(*normal), 7)?;
    ok(b"ioctl errors");
    Ok(())
}

/// Step 8.
fn nonblocking() -> Result<(), u8> {
    let flags = sys::fcntl(0, F_GETFL, 0);
    check(flags >= 0 && sys::fcntl(0, F_SETFL, flags as u32 | O_NONBLOCK) == 0, 8)?;
    let mut buf = [0; 8];
    check(sys::read(0, &mut buf) == -EAGAIN, 8)?;
    check(sys::fcntl(0, F_SETFL, flags as u32) == 0, 8)?;
    ok(b"a nonblocking read gives -EAGAIN");
    Ok(())
}

/// Step 9: a time limit ends `ppoll`, not too early; and so does a key.
fn poll_the_terminal(normal: &[u8; 36]) -> Result<(), u8> {
    check(sys::tcsets(0, TCSETS, &without(normal, ICANON | ECHO)) == 0, 9)?;
    let mut fds = [PollFd::new(0, POLLIN)];
    let start = sys::read_cntvct();
    check(ppoll(&mut fds, Some(50)) == 0 && fds[0].revents == 0, 9)?;
    check(sys::ms_since(start) >= 50, 9)?;
    // Output never has to wait.
    let mut out = [PollFd::new(1, POLLIN | POLLOUT)];
    check(ppoll(&mut out, None) == 1 && out[0].revents == POLLOUT, 9)?;
    ready(b"9");
    check(ppoll(&mut fds, None) == 1 && fds[0].revents == POLLIN, 9)?;
    // It is still there: `ppoll` only looks.
    check(ppoll(&mut fds, Some(0)) == 1, 9)?;
    read_gives(b"k", 9)?;
    check(sys::tcsets(0, TCSETS, normal) == 0, 9)?;
    ok(b"ppoll on the terminal");
    Ok(())
}

extern "C" fn on_child(_: i32, _: u64, _: u64) {
    CHILDREN.store(CHILDREN.load(Relaxed) + 1, Relaxed);
}

/// Step 10: a sleep is not too short, and a handler ends it.
fn sleeping() -> Result<(), u8> {
    let mut rem = [-1; 2];
    let start = sys::read_cntvct();
    check(nanosleep(0, 30_000_000, &mut rem) == 0, 10)?;
    let limit = if sys::under_load() { SLEEP_LIMIT_LOAD_MS } else { SLEEP_LIMIT_MS };
    check((30..=limit).contains(&sys::ms_since(start)), 10)?;
    check(nanosleep(0, 1_000_000_000, &mut rem) == -EINVAL && nanosleep(-1, 0, &mut rem) == -EINVAL, 10)?;
    check(rem == [-1; 2], 10)?;

    check(sys::sigaction(SIGCHLD as i32, sys::handler(on_child), 0, 0) == 0, 10)?;
    let pid = sys::fork();
    if pid == 0 {
        sys::spin_ms(sys::patience(CHILD_MS));
        sys::exit(0);
    }
    check(pid > 0 && nanosleep(10, 0, &mut rem) == -EINTR, 10)?;
    check(CHILDREN.load(Relaxed) == 1 && rem[0] == 9 && (0..1_000_000_000).contains(&rem[1]), 10)?;
    let mut status = -1;
    check(wait(pid as i32, &mut status) == pid && status == 0, 10)?;
    check(sys::sigaction(SIGCHLD as i32, SIG_DFL, 0, 0) == 0, 10)?;
    ok(b"nanosleep");
    Ok(())
}

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID, or a negative errno.
fn spawn(child: impl FnOnce() -> i32) -> i32 {
    match sys::fork() {
        0 => sys::exit(child()),
        pid => pid as i32,
    }
}

/// `wait4` for child `pid`, or for any one with -1. Under load it gives up
/// after [`CHILD_LIMIT_MS`], with 0: then the test fails, and does not hang.
fn wait(pid: i32, status: &mut i32) -> i64 {
    if !sys::under_load() {
        return sys::wait4(pid, status, 0);
    }
    let start = sys::read_cntvct();
    loop {
        let reaped = sys::wait4(pid, status, WNOHANG);
        if reaped != 0 || sys::ms_since(start) > CHILD_LIMIT_MS {
            return reaped;
        }
        nanosleep(0, 1_000_000, &mut [0; 2]);
    }
}

/// Reaps child `pid`; its wait status, or -1.
fn status_of(pid: i32) -> i32 {
    let mut status = -1;
    if pid > 0 && wait(pid, &mut status) == i64::from(pid) { status } else { -1 }
}

/// Whether `child`, run in a child process, exits with code 0.
fn passes(child: impl FnOnce() -> bool) -> bool {
    status_of(spawn(|| i32::from(!child()))) == 0
}

/// Makes the console the controlling terminal; `arg` 1 asks to steal it.
fn take_terminal(arg: u64) -> i64 {
    sys::ioctl_raw(0, TIOCSCTTY, arg)
}

/// Step 11: who owns the terminal, who is in front, and who gets Ctrl-C.
fn job_control(normal: &[u8; 36]) -> Result<(), u8> {
    let me = sys::getpid();
    // Not a session leader yet.
    check(take_terminal(0) == -EPERM, 11)?;

    // A session leader ends: the group in front gets SIGHUP, and the terminal
    // is free for this process below.
    let leader = spawn(|| {
        let took = sys::setsid() == sys::getpid() && take_terminal(0) == 0;
        let front = spawn(|| {
            sys::spin_ms(sys::patience(LONG_MS));
            1
        });
        i32::from(!(took && sys::setpgid(front, 0) == 0 && tcsetpgrp(0, front) == 0))
    });
    check(status_of(leader) == 0, 11)?;
    // This process has adopted it.
    let mut status = -1;
    check(wait(-1, &mut status) > 0 && status == SIGHUP, 11)?;

    // Fd 0 is still the console, but not the new session's terminal.
    check(sys::setsid() == me && tcgetpgrp(0) == Err(-ENOTTY), 11)?;
    check(tcsetpgrp(0, me as i32) == -ENOTTY, 11)?;
    check(take_terminal(0) == 0 && tcgetpgrp(0) == Ok(me) && take_terminal(0) == 0, 11)?;
    check(passes(|| sys::getsid(0) == me && tcgetpgrp(0) == Ok(me)), 11)?;
    check(tcsetpgrp(0, NO_PID) == -ESRCH && tcsetpgrp(0, 0) == -ESRCH && tcsetpgrp(0, -1) == -EINVAL, 11)?;
    check(sys::ioctl_raw(0, TIOCSPGRP, UNMAPPED) == -EFAULT, 11)?;

    // Ctrl-C ends the group in front, and nobody else. This process proves
    // nothing, because no signal ends PID 1; so there is another one in its
    // group.
    let bystander = spawn(|| {
        sys::spin_ms(sys::patience(LONG_MS));
        1
    });
    let child = spawn(|| {
        while tcgetpgrp(0) != Ok(sys::getpid()) {
            sys::sched_yield();
        }
        ready(b"11");
        sys::read(0, &mut [0; 1]);
        1
    });
    check(sys::setpgid(child, 0) == 0 && tcsetpgrp(0, child) == 0, 11)?;
    check(status_of(child) == SIGINT, 11)?;
    // Time to end, if the signal went to it too.
    sys::spin_ms(sys::patience(CHILD_MS));
    check(sys::wait4(bystander, &mut status, WNOHANG) == 0, 11)?;
    check(sys::kill(bystander, SIGKILL) == 0 && status_of(bystander) == SIGKILL, 11)?;
    // Now this process is behind. To come back it must block SIGTTOU, or
    // ignore it, as a shell does.
    check(tcsetpgrp(0, me as i32) == -ENOTTY && sys::tcsets(0, TCSETS, normal) == -EIO, 11)?;
    check(sys::sigprocmask(SIG_BLOCK, sys::sigbit(SIGTTOU)) == 0, 11)?;
    check(sys::tcsets(0, TCSETS, normal) == 0 && tcsetpgrp(0, me as i32) == 0 && tcgetpgrp(0) == Ok(me), 11)?;

    // A group behind may not read, and another session gets nothing.
    check(passes(|| sys::setpgid(0, 0) == 0 && sys::read(0, &mut [0; 1]) == -EIO), 11)?;
    let other = passes(|| {
        let new = sys::setsid() == sys::getpid();
        new && take_terminal(1) == -EPERM && tcgetpgrp(0) == Err(-ENOTTY) && tcsetpgrp(0, me as i32) == -ENOTTY
    });
    check(other && tcgetpgrp(0) == Ok(me), 11)?;
    ok(b"job control");
    Ok(())
}
