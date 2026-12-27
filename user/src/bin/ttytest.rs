// SPDX-License-Identifier: GPL-2.0-only
//! The terminal (M6 plan, Task 16): lines and their editing, Ctrl-D, a line
//! that is too long, raw mode, keys that come early, the `ioctl`s and
//! nonblocking reads; `ppoll` on it, and `nanosleep` (Task 17); sessions,
//! process groups and Ctrl-C (Task 22). Then, with a child that works as a
//! shell, programs behind that use the terminal, `/dev/tty` and Ctrl-Z (M7
//! leftovers plan, Task 7). It runs as PID 1 (`rdinit=/ttytest`), and somebody
//! must type: `cargo xtask test` does it in the scenario `tty`, one answer for
//! each `ttytest: ready N`.
//!
//! With `argv[1] == "load"` six other programs are busy all the time (M7 plan,
//! Task 13; scenario `tty-load`): then it has more patience, and waits for no
//! child without a limit. With `race` it runs only [`races`], for the scenario
//! `tty-race`.
//!
//! Each step prints `ttytest: <what> OK`, or `ttytest: FAIL step N`; then it
//! powers the machine off. Linux counterpart: none
//! (`tools/testing/selftests/tty` has a few checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use sys::{
    AT_FDCWD, EAGAIN, EBADF, ECHO, EFAULT, EINTR, EINVAL, EIO, ENOTTY, ENXIO, EPERM, ESRCH, F_GETFL, F_SETFL, ICANON,
    ISIG, Line, O_NONBLOCK, O_RDONLY, O_RDWR, POLLIN, POLLOUT, PollFd, SIG_BLOCK, SIG_DFL, SIG_IGN, SIG_SETMASK,
    SIGCHLD, SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGTSTP, SIGTTIN, SIGTTOU, TCGETS, TCSETS, TCSETSF, TIOCSCTTY,
    TIOCSPGRP, TIOCSTI, TOSTOP, WNOHANG, WUNTRACED, nanosleep, ppoll, stopped_by, tcgetpgrp, tcsetpgrp,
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
/// The signals of job control.
const JOB_SIGNALS: [i32; 4] = [SIGTTIN, SIGTTOU, SIGTSTP, SIGCONT];
/// Step 13: how long a program gets to fall asleep in `read`.
const ASLEEP_MS: u64 = 50;
/// Step 17: how many lines are typed, and how many at a time; what a reader
/// tells about anything else; and how long all of it may take.
const LINES: u32 = 40;
const BATCH: u32 = 10;
const BAD_LINE: u8 = 0xff;
const LINES_LIMIT_MS: u64 = 20_000;
/// The scenario `tty-race`: how many rounds of each kind, and how long the
/// reader is in front. By then it has begun a `read`, and the kernel of this
/// scenario makes it wait there for 50 ms.
const RACES: u64 = 10;
const IN_FRONT_NS: i64 = 10_000_000;

/// How many `SIGCHLD`s have come.
static CHILDREN: AtomicU32 = AtomicU32::new(0);

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
    let result = match args.arg(1) {
        Some(b"race") => races(),
        _ if sys::under_load() => run_under_load(),
        _ => run(),
    };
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
    job_control(&normal)?;
    with_a_shell(&normal)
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

/// `termios` with the flags `on` in `c_lflag`.
fn with(termios: &[u8; 36], on: u32) -> [u8; 36] {
    let mut new = *termios;
    for (byte, on) in new[12..16].iter_mut().zip(on.to_le_bytes()) {
        *byte |= on;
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

/// Steps 12-17. PID 1 has no parent that could continue it, so its group cannot
/// be stopped, and neither can those of its children. So it starts a child that
/// works as a shell: that one's children, each in a group of its own, can.
fn with_a_shell(normal: &[u8; 36]) -> Result<(), u8> {
    let shell = spawn(|| shell(normal).err().map_or(0, i32::from));
    check(shell > 0, 12)?;
    // It gives up in time, whatever happens, so there is no limit here.
    let mut status = -1;
    check(sys::wait4(shell, &mut status, 0) == i64::from(shell), 12)?;
    if status != 0 {
        // Its exit code is the step that failed. 12, if a signal has ended it.
        return Err(if status & 0x7f == 0 { (status >> 8) as u8 } else { 12 });
    }
    // `SIGTTOU` is still blocked, since step 11.
    check(tcsetpgrp(0, sys::getpid() as i32) == 0, 17)
}

/// The shell: it puts one program or another in front, and takes the front back.
fn shell(normal: &[u8; 36]) -> Result<(), u8> {
    let me = sys::getpid() as i32;
    check(sys::setpgid(0, 0) == 0 && clean_signals(), 12)?;
    // As every shell does it: else it could not come back from behind.
    check(sys::sigaction(SIGTTOU, SIG_IGN, 0, 0) == 0 && tcsetpgrp(0, me) == 0, 12)?;
    let keys = open_keys().ok_or(12)?;

    read_from_behind(me)?;
    behind_while_asleep(me, keys)?;
    change_from_behind(me, normal)?;
    write_from_behind(me, normal)?;
    dev_tty()?;
    ctrl_z(me)?;
    everything_at_once(me)
}

/// Blocks no signal, and makes the signals of job control do what they do by
/// default. A child inherits both from its parent. So each program that must
/// stop starts with this: otherwise a stop that is missing would look right.
fn clean_signals() -> bool {
    let default = JOB_SIGNALS.iter().all(|&sig| sys::sigaction(sig, SIG_DFL, 0, 0) == 0);
    default && sys::sigprocmask(SIG_SETMASK, 0) == 0
}

/// Whether [`clean_signals`] has worked.
fn signals_are_clean() -> bool {
    sys::blocked() == 0 && JOB_SIGNALS.iter().all(|&sig| sys::sigaction_get(sig)[0] == SIG_DFL)
}

/// The terminal as a file of its own, whose reads never wait. The flag belongs
/// to the open file, and fd 0 is one that all processes share.
fn open_keys() -> Option<u32> {
    u32::try_from(sys::openat(AT_FDCWD, b"/dev/console\0", O_RDONLY | O_NONBLOCK, 0)).ok()
}

/// Starts `program` in a process group of its own, behind the shell, with clean
/// signals. It exits with code 0 if `program` gives `true`.
fn job(program: impl FnOnce() -> bool) -> i32 {
    let pid = spawn(|| {
        let ready = sys::setpgid(0, 0) == 0 && clean_signals() && signals_are_clean();
        i32::from(!(ready && program()))
    });
    // Here too, as a shell does it: the child may start late.
    sys::setpgid(pid, 0);
    pid
}

/// What `wait4` says about the child `pid`, or -1 if it says nothing in time.
fn status_in_time(pid: i32, options: i32) -> i32 {
    let start = sys::read_cntvct();
    let mut status = -1;
    while pid > 0 && sys::ms_since(start) <= sys::patience(LONG_MS) {
        let reaped = sys::wait4(pid, &mut status, options | WNOHANG);
        if reaped != 0 {
            return if reaped == i64::from(pid) { status } else { -1 };
        }
        nanosleep(0, 1_000_000, &mut [0; 2]);
    }
    -1
}

/// Whether the child `pid` stops in time, by `sig`.
fn stops(pid: i32, sig: i32) -> bool {
    status_in_time(pid, WUNTRACED) == stopped_by(sig)
}

/// Whether the child `pid` ends in time, with code 0.
fn succeeds(pid: i32) -> bool {
    status_in_time(pid, 0) == 0
}

/// Puts the stopped child `pid` in front and continues it, as `fg` does.
fn foreground(pid: i32) -> bool {
    pid > 0 && tcsetpgrp(0, pid) == 0 && sys::kill(pid, SIGCONT) == 0
}

/// Waits until this program's group is in front.
fn wait_for_the_front() {
    while tcgetpgrp(0) != Ok(sys::getpid()) {
        sys::sched_yield();
    }
}

/// Whether the next line that can be read from `keys` ([`open_keys`]) is `want`,
/// and comes in time.
fn line_in_time(keys: u32, want: &[u8]) -> bool {
    let start = sys::read_cntvct();
    let mut buf = [0; 64];
    while sys::ms_since(start) <= sys::patience(LONG_MS) {
        let n = sys::read(keys, &mut buf);
        if n != -EAGAIN {
            return n == want.len() as i64 && buf[..want.len()] == *want;
        }
        ppoll(&mut [PollFd::new(keys as i32, POLLIN)], Some(50));
    }
    false
}

/// Step 12: a program that reads from behind stops. In front it gets the line.
fn read_from_behind(me: i32) -> Result<(), u8> {
    let reader = job(|| read_gives(b"job 12\n", 12).is_ok());
    check(stops(reader, SIGTTIN) && foreground(reader), 12)?;
    ready(b"12");
    check(succeeds(reader) && tcsetpgrp(0, me) == 0, 12)?;
    ok(b"a read from behind stops the program");
    Ok(())
}

/// Step 13: a program that falls behind while it sleeps in `read` does not get
/// the next line. It stops.
fn behind_while_asleep(me: i32, keys: u32) -> Result<(), u8> {
    let mut fds = [-1; 2];
    check(sys::pipe2(&mut fds, 0) == 0, 13)?;
    let (from, to) = (fds[0] as u32, fds[1] as u32);
    let reader = job(|| {
        wait_for_the_front();
        sys::write(to, b"r") == 1 && read_gives(b"job 13\n", 13).is_ok()
    });
    sys::close(to);
    check(reader > 0 && tcsetpgrp(0, reader) == 0 && sys::read(from, &mut [0; 1]) == 1, 13)?;
    nanosleep(0, sys::patience(ASLEEP_MS) as i64 * 1_000_000, &mut [0; 2]);
    check(tcsetpgrp(0, me) == 0 && sys::close(from) == 0, 13)?;
    ready(b"13");
    check(line_in_time(keys, b"shell 13\n") && stops(reader, SIGTTIN) && foreground(reader), 13)?;
    ready(b"13b");
    check(succeeds(reader) && tcsetpgrp(0, me) == 0, 13)?;
    ok(b"no line for a program that fell behind in its sleep");
    Ok(())
}

/// Step 14: what else a program behind may do.
fn change_from_behind(me: i32, normal: &[u8; 36]) -> Result<(), u8> {
    // Nothing would stop these two, so they get an error.
    let blocks = job(|| {
        sys::sigprocmask(SIG_BLOCK, sys::sigbit(SIGTTIN)) == 0 && sys::read(0, &mut [0; 1]) == -EIO
    });
    check(succeeds(blocks), 14)?;
    let ignores =
        job(|| sys::sigaction(SIGTTIN, SIG_IGN, 0, 0) == 0 && sys::read(0, &mut [0; 1]) == -EIO);
    check(succeeds(ignores), 14)?;

    let changes = job(|| sys::tcsets(0, TCSETS, normal) == 0);
    check(stops(changes, SIGTTOU) && foreground(changes) && succeeds(changes), 14)?;
    check(tcsetpgrp(0, me) == 0, 14)?;
    let ignores = job(|| sys::sigaction(SIGTTOU, SIG_IGN, 0, 0) == 0 && sys::tcsets(0, TCSETS, normal) == 0);
    check(succeeds(ignores), 14)?;
    ok(b"changes from behind");
    Ok(())
}

/// Step 14 too: a write from behind is fine, but not with `TOSTOP`.
fn write_from_behind(me: i32, normal: &[u8; 36]) -> Result<(), u8> {
    let text = b"ttytest: a line from behind\n";
    let writes = || sys::write(1, text) == text.len() as i64;
    check(succeeds(job(writes)), 14)?;
    check(sys::tcsets(0, TCSETS, &with(normal, TOSTOP)) == 0, 14)?;
    let writer = job(writes);
    check(stops(writer, SIGTTOU), 14)?;
    // Before its line. The shell ignores the signal, so it may write anywhere.
    Line::new().push(b"ttytest: stopped by TOSTOP\n").print();
    check(foreground(writer) && succeeds(writer) && tcsetpgrp(0, me) == 0, 14)?;
    check(sys::tcsets(0, TCSETS, normal) == 0, 14)?;
    ok(b"writes from behind");
    Ok(())
}

/// Step 15: `/dev/tty` is the terminal of the session, if it has one.
fn dev_tty() -> Result<(), u8> {
    let open = || sys::openat(AT_FDCWD, b"/dev/tty\0", O_RDWR, 0);
    let stat = sys::fstatat(AT_FDCWD, b"/dev/tty\0", 0).map_err(|_| 15)?;
    check(stat.mode == 0o020_666 && stat.rdev == 0x500, 15)?;
    let fd = u32::try_from(open()).map_err(|_| 15)?;
    check(tcgetpgrp(fd) == Ok(sys::getpid()) && sys::fstat(fd) == Ok(stat) && sys::close(fd) == 0, 15)?;
    check(passes(|| sys::setsid() == sys::getpid() && open() == -ENXIO), 15)?;
    ok(b"/dev/tty");
    Ok(())
}

/// Step 16: Ctrl-Z.
fn ctrl_z(me: i32) -> Result<(), u8> {
    let sleeper = job(|| {
        wait_for_the_front();
        ready(b"16");
        sys::read(0, &mut [0; 1]);
        false
    });
    check(sleeper > 0 && tcsetpgrp(0, sleeper) == 0 && stops(sleeper, SIGTSTP), 16)?;
    check(tcsetpgrp(0, me) == 0 && sys::kill(sleeper, SIGKILL) == 0, 16)?;
    check(status_in_time(sleeper, 0) == SIGKILL, 16)?;
    ok(b"Ctrl-Z stops the program in front");
    Ok(())
}

/// Step 17: everything at once. Two readers in two groups; the shell puts one and
/// then the other in front without a pause, and moves a third reader from one
/// group to the other. Each line must arrive whole, and only once.
fn everything_at_once(me: i32) -> Result<(), u8> {
    let mut fds = [-1; 2];
    check(sys::pipe2(&mut fds, O_NONBLOCK) == 0, 17)?;
    let (from, to) = (fds[0] as u32, fds[1] as u32);
    let readers: [i32; 3] = core::array::from_fn(|_| job(|| read_lines(to)));
    check(readers.iter().all(|&pid| pid > 0) && sys::close(to) == 0, 17)?;
    let [a, b, third] = readers;

    let asks = [&b"17"[..], b"17b", b"17c", b"17d"];
    let mut asked = 0;
    let mut seen = 0u64;
    let mut good = true;
    let start = sys::read_cntvct();
    while good && seen.count_ones() < LINES && sys::ms_since(start) <= LINES_LIMIT_MS {
        if seen.count_ones() == asked * BATCH {
            ready(asks[asked as usize]);
            asked += 1;
        }
        // The third reader is in front in every second round.
        for (front, home) in [(a, a), (b, a), (b, b), (a, b)] {
            good = good && tcsetpgrp(0, front) == 0 && sys::setpgid(third, home) == 0;
        }
        good = good && take_reports(from, &mut seen);
    }
    let ended = readers.map(|pid| sys::kill(pid, SIGKILL) == 0 && status_in_time(pid, 0) == SIGKILL);
    // Nobody has told of one more line.
    good = good && take_reports(from, &mut seen) && seen.count_ones() == LINES;
    check(good && ended == [true; 3] && sys::close(from) == 0, 17)?;
    check(tcsetpgrp(0, me) == 0, 17)?;
    ok(b"40 lines for three readers, each one whole and once");
    Ok(())
}

/// A reader of step 17: it takes lines whenever its group is in front, and tells
/// the number of each one, or [`BAD_LINE`]. It never ends by itself.
fn read_lines(to: u32) -> bool {
    // So a read from behind gives an error, and does not stop it.
    if sys::sigaction(SIGTTIN, SIG_IGN, 0, 0) != 0 {
        return false;
    }
    let mut buf = [0; 64];
    loop {
        let n = sys::read(0, &mut buf);
        if n == -EIO {
            sys::sched_yield();
            continue;
        }
        let number = match &buf[..usize::try_from(n).unwrap_or(0)] {
            [b'l', b'i', b'n', b'e', b' ', tens @ b'0'..=b'9', ones @ b'0'..=b'9', b'\n'] => {
                (tens - b'0') * 10 + (ones - b'0')
            }
            _ => BAD_LINE,
        };
        sys::write(to, &[number]);
    }
}

/// Takes what the readers have told so far. Whether each line was a good one, and
/// new in `seen`.
fn take_reports(from: u32, seen: &mut u64) -> bool {
    let mut number = [0];
    while sys::read(from, &mut number) == 1 {
        let [number] = number;
        if u32::from(number) >= LINES || *seen >> number & 1 != 0 {
            return false;
        }
        *seen |= 1 << number;
    }
    true
}

/// The scenario `tty-race`, for a kernel with the feature `test-tty-race`. There a
/// `read` waits 50 ms between its two parts: the check whether the caller is in
/// front, and the taking of a line. A reader is in front and reads. This process
/// puts it behind, on another CPU, and then asks for a line. The line is for this
/// process: when the call has returned, the reader must not get any more. Step 1
/// moves the reader to another group, and step 2 changes the group in front.
fn races() -> Result<(), u8> {
    let me = sys::getpid() as i32;
    check(sys::setsid() == sys::getpid() && take_terminal(0) == 0, 0)?;
    check(sys::sigaction(SIGTTOU, SIG_IGN, 0, 0) == 0 && sys::sched_setaffinity(1 << 2) == 0, 0)?;
    let keys = open_keys().ok_or(0)?;
    let mut fds = [-1; 2];
    check(sys::pipe2(&mut fds, 0) == 0, 0)?;
    let (from, to) = (fds[0] as u32, fds[1] as u32);
    let reader = spawn(|| {
        let alone = sys::sigaction(SIGTTIN, SIG_IGN, 0, 0) == 0 && sys::sched_setaffinity(1 << 1) == 0;
        if !alone {
            return 1;
        }
        sys::write(to, b"r");
        loop {
            if sys::read(keys, &mut [0; 64]) > 0 {
                sys::write(to, b"!");
            }
            nanosleep(0, 1_000_000, &mut [0; 2]);
        }
    });
    check(reader > 0 && sys::close(to) == 0 && sys::read(from, &mut [0; 1]) == 1, 0)?;

    for round in 1..=2 * RACES {
        let by_group = round <= RACES;
        let step = if by_group { 1 } else { 2 };
        let front = if by_group { sys::setpgid(reader, me) } else { tcsetpgrp(0, reader) };
        nanosleep(0, IN_FRONT_NS, &mut [0; 2]);
        let behind = if by_group { sys::setpgid(reader, reader) } else { tcsetpgrp(0, me) };
        check(front == 0 && behind == 0, step)?;
        let mut line = Line::new();
        line.push(b"L").num(round);
        ready(line.bytes());
        check(line_in_time(keys, line.push(b"\n").bytes()), step)?;
        // The reader has said nothing, and it is still there.
        check(ppoll(&mut [PollFd::new(from as i32, POLLIN)], Some(0)) == 0, step)?;
    }
    check(sys::kill(reader, SIGKILL) == 0 && status_of(reader) == SIGKILL, 0)?;
    ok(b"20 races, no line for the wrong group");
    Ok(())
}
