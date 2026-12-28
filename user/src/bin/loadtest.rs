// SPDX-License-Identifier: GPL-2.0-only
//! The test programs of M4 to M7 at the same time (M7 plan, Task 13). Eight
//! lanes run side by side. Each one runs its programs one after the other,
//! [`ROUNDS`] times, and stops at the first one that does not exit with 0.
//!
//! Each program runs in its `load` mode: what works goes to fd 2, which is a
//! pipe to this program, and what fails goes to the console. So this program
//! knows how far each lane is, and says so if one fails or gets stuck. It
//! prints `loadtest: lane N OK (10 rounds)` for each lane, and at the end
//! `loadtest: 8 lanes OK` with the work that was done. It runs as PID 1
//! (`rdinit=/loadtest`), so it also reaps the orphans of all programs; then it
//! powers the machine off. Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{
    ECHILD, F_SETFL, LOAD_FD, Line, MESSAGE_LEN, O_CLOEXEC, O_NONBLOCK, POLLIN, PollFd, WNOHANG, close, message_byte,
    read,
};

/// How often each lane runs its programs.
const ROUNDS: u64 = 10;
/// The lanes, by the names of their programs, which are in `/`.
///
/// - `/tmp` belongs to lane 1 alone: `fstest` uses fixed names there, and
///   fills it to its limits.
/// - `cat` is `cat /etc/message`, and the lane checks every byte of it.
/// - `memtest` leaves out the steps that use nearly all memory.
const LANES: [&[&[u8]]; 8] = [
    &[b"/fstest\0", CAT],
    &[b"/forktest\0", b"/vforktest\0", b"/vforksmp\0"],
    &[b"/forktest\0", b"/vforktest\0", b"/vforksmp\0"],
    &[b"/pipetest\0", b"/fptest\0", b"/smptest\0"],
    &[b"/pipetest\0", b"/fptest\0", b"/smptest\0"],
    &[b"/sigtest\0"],
    &[b"/sigtest\0"],
    &[b"/memtest\0", b"/pie\0", b"/timetest\0", b"/proctest\0"],
];
const CAT: &[u8] = b"/cat\0";

/// A lane is stuck if nothing comes from it for so long.
const STUCK_MS: u64 = 60_000;
/// How long the last orphans may need to end, after all lanes.
const ORPHANS_MS: u64 = 20_000;
/// How often this program looks for children that have ended.
const LOOK_MS: u64 = 50;
/// The exit code of a child whose `execve` fails.
const EXEC_FAILED: i32 = 127;

/// How a lane's own lines begin. They name the program that it starts next.
const PLACE: &[u8] = b"round ";

fn main(_: &sys::Args) -> i32 {
    let good = run();
    if sys::getpid() == 1 {
        let e = sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
        Line::new().push(b"loadtest: FAIL: reboot gave ").int(e).push(b"\n").print();
    }
    i32::from(!good)
}

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID, or a negative errno.
fn spawn(child: impl FnOnce() -> i32) -> i64 {
    match sys::fork() {
        0 => sys::exit(child()),
        pid => pid,
    }
}

/// Reaps child `pid`; its wait status, or -1.
fn status_of(pid: i64) -> i32 {
    let mut status = -1;
    if pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid { status } else { -1 }
}

/// A pipe, as its read end and its write end. No program gets them.
fn pipe() -> Option<(u32, u32)> {
    let mut fds = [0; 2];
    (sys::pipe2(&mut fds, O_CLOEXEC) == 0).then_some((fds[0] as u32, fds[1] as u32))
}

/// `/name` with its NUL, without both.
fn name_of(path: &[u8]) -> &[u8] {
    let name = path.strip_prefix(b"/").unwrap_or(path);
    name.strip_suffix(b"\0").unwrap_or(name)
}

// What a lane does, in a process of its own.

/// Runs the programs of a lane. Its fd 2 is the pipe to `loadtest` already. The
/// exit code: 0 if all of them were good.
fn lane(programs: &[&[u8]]) -> i32 {
    // `forktest` checks that this is its parent.
    let mut me = Line::new();
    me.num(sys::getpid() as u64).push(b"\0");
    for round in 1..=ROUNDS {
        for &path in programs {
            Line::new().push(PLACE).num(round).push(b", ").push(name_of(path)).push(b"\n").print_to(LOAD_FD);
            let good = if path == CAT { cat_the_message() } else { status_of(start(path, &me)) == 0 };
            if !good {
                return 1;
            }
        }
    }
    0
}

/// Starts the program `path` in its `load` mode; its PID, or a negative errno.
fn start(path: &[u8], me: &Line) -> i64 {
    spawn(|| {
        let argv = [path.as_ptr() as u64, c"load".as_ptr() as u64, me.bytes().as_ptr() as u64, 0];
        sys::execve(path.as_ptr() as u64, argv.as_ptr() as u64, [0u64].as_ptr() as u64);
        EXEC_FAILED
    })
}

/// `cat /etc/message` writes into a pipe, and this process reads it at the same
/// time: the message is longer than the pipe.
fn cat_the_message() -> bool {
    let Some((from, to)) = pipe() else { return false };
    let cat = spawn(|| {
        if sys::dup3(to, 1, 0) != 1 {
            return 1;
        }
        let argv = [c"cat".as_ptr() as u64, c"/etc/message".as_ptr() as u64, 0];
        sys::execve(CAT.as_ptr() as u64, argv.as_ptr() as u64, [0u64].as_ptr() as u64);
        EXEC_FAILED
    });
    close(to);
    let mut buf = [0u8; 100];
    let mut total = 0;
    let whole = loop {
        match read(from, &mut buf) {
            0 => break total == MESSAGE_LEN,
            n if n > 0 && buf[..n as usize].iter().enumerate().all(|(i, &b)| b == message_byte(total + i)) => {
                total += n as usize;
            }
            _ => break false,
        }
    };
    // Before the wait: after an error `cat` may still want to write.
    close(from);
    let good = whole && status_of(cat) == 0;
    if good {
        sys::write(LOAD_FD, b"cat: every byte of /etc/message came OK\n");
    }
    good
}

// What `loadtest` itself does.

/// The text of a line that a lane has sent, without its end.
#[derive(Clone, Copy)]
struct Text {
    buf: [u8; 128],
    len: usize,
}

impl Text {
    const EMPTY: Text = Text { buf: [0; 128], len: 0 };

    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Appends `byte`. What is too long is cut off.
    fn push(&mut self, byte: u8) {
        if let Some(place) = self.buf.get_mut(self.len) {
            *place = byte;
            self.len += 1;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Runs,
    Good,
    Failed,
}

/// A lane, as `loadtest` sees it.
#[derive(Clone, Copy)]
struct Lane {
    /// From 1 up.
    number: u64,
    /// The process that starts the lane's programs.
    leader: i64,
    state: State,
    /// Where its lines come from; `None` after their end.
    from: Option<u32>,
    /// When the last ones came.
    heard: u64,
    /// The line that is not complete yet.
    line: Text,
    /// The last line that says which program starts, and the last other one.
    place: Text,
    said: Text,
    /// How many programs it has started, how many checks they have passed, and
    /// how many programs had nothing to do.
    programs: u64,
    checks: u64,
    skipped: u64,
}

impl Lane {
    /// Starts lane `number`, which runs `programs`. `None` if there is no pipe
    /// or no process for it.
    fn start(number: u64, programs: &[&[u8]], others: &[Option<Lane>]) -> Option<Lane> {
        let (from, to) = pipe()?;
        let leader = spawn(|| {
            // A lane's programs want only fds 0 to 2.
            for fd in others.iter().flatten().filter_map(|lane| lane.from) {
                close(fd);
            }
            let ready = sys::dup3(to, LOAD_FD, 0) == i64::from(LOAD_FD) && close(from) == 0 && close(to) == 0;
            if ready { lane(programs) } else { 1 }
        });
        // Only this end: the programs' own writes must wait if the pipe is full.
        let ready = leader > 0 && close(to) == 0 && sys::fcntl(from, F_SETFL, O_NONBLOCK) == 0;
        ready.then_some(Lane {
            number,
            leader,
            state: State::Runs,
            from: Some(from),
            heard: sys::read_cntvct(),
            line: Text::EMPTY,
            place: Text::EMPTY,
            said: Text::EMPTY,
            programs: 0,
            checks: 0,
            skipped: 0,
        })
    }

    /// Takes all that has come from the lane.
    fn listen(&mut self) {
        let mut buf = [0u8; 512];
        while let Some(from) = self.from {
            let n = read(from, &mut buf);
            if n < 0 {
                // `-EAGAIN`: that was all for now.
                return;
            }
            if n == 0 {
                close(from);
                self.from = None;
                return;
            }
            self.heard = sys::read_cntvct();
            for &byte in &buf[..n as usize] {
                if byte == b'\n' {
                    self.take_line();
                } else {
                    self.line.push(byte);
                }
            }
        }
    }

    fn take_line(&mut self) {
        let line = core::mem::replace(&mut self.line, Text::EMPTY);
        if line.bytes().starts_with(PLACE) {
            self.programs += 1;
            self.place = line;
            self.said = Text::EMPTY;
            return;
        }
        self.checks += u64::from(line.bytes().ends_with(b" OK"));
        self.skipped += u64::from(line.bytes().ends_with(b"skipped, there is only one CPU"));
        self.said = line;
    }

    /// The lane's leader has ended with `status`.
    fn ended(&mut self, status: i32) {
        // What it has said last.
        self.listen();
        if self.state != State::Runs {
            return;
        }
        let programs = LANES[self.number as usize - 1].len() as u64;
        if status != 0 || self.programs != ROUNDS * programs {
            self.failed(b"ended with status ", i64::from(status));
            return;
        }
        self.state = State::Good;
        let mut line = Line::new();
        line.push(b"loadtest: lane ").num(self.number).push(b" OK (").num(ROUNDS).push(b" rounds");
        if self.skipped > 0 {
            line.push(b", ").num(self.skipped).push(b" programs skipped");
        }
        line.push(b")\n").print();
    }

    /// Says how far the lane came: in two lines, so that nothing is cut off.
    fn failed(&mut self, what: &[u8], number: i64) {
        self.state = State::Failed;
        let mut line = Line::new();
        line.push(b"loadtest: FAIL: lane ").num(self.number).push(b" ").push(what).int(number).push(b"\n").print();
        for (what, text) in [(b"started: ", &self.place), (b"heard:   ", &self.said)] {
            Line::new().push(b"loadtest: last ").push(what).push(text.bytes()).push(b"\n").print();
        }
    }
}

/// Starts all lanes, waits for them, and reports. True if all is good.
fn run() -> bool {
    let start = sys::read_cntvct();
    let mut lanes: [Option<Lane>; LANES.len()] = [None; LANES.len()];
    for (i, programs) in LANES.iter().enumerate() {
        lanes[i] = Lane::start(i as u64 + 1, programs, &lanes);
        if lanes[i].is_none() {
            Line::new().push(b"loadtest: FAIL: cannot start lane ").num(i as u64 + 1).push(b"\n").print();
            return false;
        }
    }
    let mut orphans = 0;
    while lanes.iter().flatten().any(|lane| lane.state == State::Runs) {
        // A lane whose pipe has ended has no fd here, and `ppoll` ignores it.
        let from = |lane: &Option<Lane>| lane.as_ref().and_then(|lane| lane.from).map_or(-1, |fd| fd as i32);
        sys::ppoll(&mut lanes.each_ref().map(|lane| PollFd::new(from(lane), POLLIN)), Some(LOOK_MS));
        for lane in lanes.iter_mut().flatten() {
            lane.listen();
        }
        orphans += reap(&mut lanes);
        for lane in lanes.iter_mut().flatten() {
            if lane.state == State::Runs && sys::ms_since(lane.heard) > STUCK_MS {
                lane.failed(b"is stuck; seconds without a word: ", STUCK_MS as i64 / 1000);
            }
        }
    }
    let good = lanes.iter().flatten().filter(|lane| lane.state == State::Good).count();
    if good != LANES.len() {
        Line::new().push(b"loadtest: FAIL: good lanes: ").num(good as u64).push(b"\n").print();
        return false;
    }
    let Some(last) = last_orphans(&mut lanes) else {
        Line::new().push(b"loadtest: FAIL: a program is left behind\n").print();
        return false;
    };
    let sum = |count: fn(&Lane) -> u64| lanes.iter().flatten().map(count).sum::<u64>();
    let mut line = Line::new();
    line.push(b"loadtest: ").num(good as u64).push(b" lanes OK (").num(sum(|lane| lane.programs)).push(b" programs, ");
    line.num(sum(|lane| lane.skipped)).push(b" skipped, ").num(sum(|lane| lane.checks)).push(b" checks, ");
    line.num(orphans + last).push(b" orphans, ").num(sys::ms_since(start)).push(b" ms, ");
    line.num(u64::from(sys::sched_getaffinity().count_ones())).push(b" CPUs)\n").print();
    true
}

/// Reaps every child that has ended. A lane's leader ends its lane; any other
/// one is an orphan that this program has adopted as PID 1. Returns how many
/// orphans there were.
fn reap(lanes: &mut [Option<Lane>]) -> u64 {
    let mut orphans = 0;
    loop {
        let mut status = -1;
        let pid = sys::wait4(-1, &mut status, WNOHANG);
        if pid <= 0 {
            return orphans;
        }
        match lanes.iter_mut().flatten().find(|lane| lane.leader == pid) {
            Some(lane) => lane.ended(status),
            None => orphans += 1,
        }
    }
}

/// Waits until this program has no child any more, and returns how many it
/// reaped. `None` if one does not end.
fn last_orphans(lanes: &mut [Option<Lane>]) -> Option<u64> {
    let start = sys::read_cntvct();
    let mut orphans = 0;
    loop {
        orphans += reap(lanes);
        // A child that ends right now waits for the next look.
        match sys::wait4(-1, &mut 0, WNOHANG) {
            e if e == -ECHILD => return Some(orphans),
            pid if pid > 0 => orphans += 1,
            _ if sys::ms_since(start) > ORPHANS_MS => return None,
            _ => {
                sys::nanosleep(0, LOOK_MS as i64 * 1_000_000, &mut [0; 2]);
            }
        }
    }
}
