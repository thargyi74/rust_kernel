// SPDX-License-Identifier: GPL-2.0-only
//! Signals (M6 plan, Tasks 10-12 and 21): `kill`, the mask, the default
//! actions, handlers and the way back from them, interrupted and restarted
//! calls, `SIGCHLD`, `SIGPIPE` and `rt_sigsuspend`; then process groups and
//! sessions, and processes that are killed in their sleep; then stopping and
//! continuing (M7 leftovers plan, Task 5). Each step prints
//! `sigtest: <what> OK`, or `sigtest: FAIL step N` and returns N. With
//! `argv[1] == "quiet"` it prints only failures; with `load` it says on fd 2
//! what works, for `loadtest`, and has more patience; with
//! `argv[1] == "after-exec"` it checks what step 10 left to it. Linux
//! counterpart: none (`tools/testing/selftests/signal` and
//! `.../arm64/signal` have similar checks).
//!
//! The handlers only touch `static` atomics and their own signal frame, and
//! make system calls.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use sys::{
    CONTINUED, EACCES, EAGAIN, ECHILD, EINTR, EINVAL, EPERM, ESRCH, Handler, Line, MAP_ANONYMOUS, MAP_PRIVATE,
    NR_GETPID, NR_KILL, O_CLOEXEC, O_NONBLOCK, POLLIN, PROT_READ, PollFd, SA_NOCLDSTOP, SA_NOCLDWAIT, SA_NODEFER,
    SA_RESETHAND, SA_RESTART, SA_SIGINFO, SIG_BLOCK, SIG_DFL, SIG_IGN, SIG_UNBLOCK, SIGCHLD, SIGCONT, SIGHUP, SIGKILL,
    SIGPIPE, SIGSEGV, SIGSTOP, SIGTERM, SIGTRAP, SIGTSTP, SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, WAIT_FD, WCONTINUED,
    WNOHANG, WUNTRACED, handler, kill, sigaction, sigbit, stopped_by,
};

/// How long a child runs that a signal must end: so long that the test sees
/// it, and yet the program ends if the signal never comes.
const LONG_MS: u64 = 5_000;
/// How long step 21 sleeps. So long that a sleeper which is left behind cannot
/// go away by itself: the leak self-test must see it.
const HOUR_S: i64 = 3600;
/// How long the `vfork` child of step 6 runs at least, meanwhile its parent
/// dies.
const ORPHAN_MS: u64 = 60;
/// No process has this PID.
const NO_PID: i32 = 999_999;
/// How long [`pause`] is: many ticks of 4 ms. With several CPUs it is longer:
/// under load a process may wait for a CPU, and the host may stop one of ours
/// for a while.
const PAUSE_MS: u64 = 20;
const LONG_PAUSE_NS: i64 = 100_000_000;
/// Past the program and far below the stack: no area holds it.
const UNMAPPED: u64 = 0x50_0000;
const PAGE: u64 = 4096;
/// What a pipe holds.
const PIPE_SIZE: usize = 8192;
/// How many children step 14 waits for.
const ROUNDS: i32 = 50;
/// How long a stopped child must do nothing.
const STILL_MS: i64 = 50;
/// How often step 26 stops and continues its child: so many times without a
/// look at it, and so many looks.
const FLIPS: u32 = 100;
const FLIP_ROUNDS: u32 = 20;
/// What [`wait_for`] gives while there is nothing to report.
const NOTHING: i32 = -1;

// Offsets in the signal frame (`klib/src/arch/aarch64/signal.rs`).
const SI_CODE: u64 = 8;
/// `si_pid`, or `si_addr` for a fault.
const SI_FIELDS: u64 = 16;
/// `si_status`, for `SIGCHLD`.
const SI_STATUS: u64 = 24;
const UCONTEXT: u64 = 128;
const SIGMASK: u64 = 168;
const FAULT_ADDRESS: u64 = 304;
const PC: u64 = 568;
const PSTATE: u64 = 576;
const RECORDS: u64 = 592;
const FRAME_SIZE: u64 = 4688;
const FPSIMD_MAGIC: u32 = 0x4650_8001;
const FPSIMD_SIZE: u64 = 0x210;
const ESR_MAGIC: u32 = 0x4553_5201;
const ESR_SIZE: u64 = 0x10;

/// How many handlers have started.
static COUNT: AtomicU32 = AtomicU32::new(0);
/// `COUNT` when the first handler ended.
static DURING: AtomicU32 = AtomicU32::new(0);
/// The signal that `send_again` sends.
static AGAIN: AtomicI32 = AtomicI32::new(0);
/// Whether `look` saw what it should.
static SEEN: AtomicBool = AtomicBool::new(false);
/// Where `just_count` says that it has run; 0 is nowhere.
static TOLD: AtomicU32 = AtomicU32::new(0);
/// The PID that `look` expects.
static SENDER: AtomicI32 = AtomicI32::new(0);
/// How `forge` changes its frame.
static CASE: AtomicU32 = AtomicU32::new(0);
/// The address and the `si_code` that `see_fault` expects.
static FAULT: AtomicU64 = AtomicU64::new(0);
static FAULT_CODE: AtomicI32 = AtomicI32::new(0);
/// What `see_child` saw: the PID, the `si_code` and the status.
static CHILD: [AtomicI32; 3] = [const { AtomicI32::new(0) }; 3];

fn ok(what: &[u8]) {
    sys::report_ok(b"sigtest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    match args.arg(1) {
        Some(b"after-exec") => {
            let reset = sys::sigaction_get(SIGUSR1)[0] == SIG_DFL;
            return i32::from(!(reset && sys::sigaction_get(SIGUSR2)[0] == SIG_IGN));
        }
        mode => sys::set_mode(mode),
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

/// Writes a byte to one fd, goes on for a while and until a byte comes from the
/// other one, and writes another byte. `fds` has both, the second one in its
/// upper half.
extern "C" fn outlive_the_parent(fds: u64) -> ! {
    let (out, word) = (fds as u32, (fds >> 32) as u32);
    sys::write(out, b"1");
    sys::spin_ms(ORPHAN_MS);
    poll_byte(word);
    sys::write(out, b"2");
    sys::exit(0)
}

/// Gives another process the time to get where the step wants it: asleep in a
/// call. With several CPUs this process sleeps too, and leaves its CPU to
/// others.
fn pause() {
    if sys::under_load() || sys::sched_getaffinity().count_ones() > 1 {
        sys::nanosleep(0, LONG_PAUSE_NS, &mut [0; 2]);
    } else {
        sys::spin_ms(PAUSE_MS);
    }
}

/// Waits until process `pid` sleeps in a call (`S` in `/proc/PID/stat`), but not
/// for ever. For a step that fails if the other one is late: the host may stop
/// one of our CPUs for longer than any [`pause`].
fn wait_until_asleep(pid: i32) {
    let mut path = Line::new();
    path.push(b"/proc/").num(pid as u64).push(b"/stat\0");
    let start = sys::read_cntvct();
    loop {
        let mut stat = [0u8; 64];
        let fd = sys::openat(sys::AT_FDCWD, path.bytes(), sys::O_RDONLY, 0);
        if fd >= 0 {
            sys::read(fd as u32, &mut stat);
            sys::close(fd as u32);
        }
        // The state comes after the name, which is `sigtest`.
        if stat.windows(3).any(|w| w == b") S") || sys::ms_since(start) > sys::patience(LONG_MS) {
            return;
        }
        sys::nanosleep(0, 1_000_000, &mut [0; 2]);
    }
}

/// Counts this handler, and returns the new count.
fn count() -> u32 {
    let n = COUNT.load(Relaxed) + 1;
    COUNT.store(n, Relaxed);
    n
}

extern "C" fn just_count(_: i32, _: u64, _: u64) {
    count();
    let told = TOLD.load(Relaxed);
    if told != 0 {
        sys::write(told, b"h");
    }
}

/// Writes the number of its signal to `TOLD`.
extern "C" fn tell_which(sig: i32, _: u64, _: u64) {
    sys::write(TOLD.load(Relaxed), &[sig as u8]);
    count();
}

/// For `SIGCHLD` with `SA_SIGINFO`.
extern "C" fn see_child(_: i32, info: u64, _: u64) {
    for (seen, at) in CHILD.iter().zip([SI_FIELDS, SI_CODE, SI_STATUS]) {
        seen.store(sys::peek_i32(info + at), Relaxed);
    }
    count();
}

/// For `SIGUSR1` with `SA_SIGINFO`: looks at the details, and makes every
/// FP/SIMD register dirty.
extern "C" fn look(sig: i32, info: u64, context: u64) {
    let details = sig == SIGUSR1 && sys::peek_i32(info) == SIGUSR1 && sys::peek_i32(info + SI_CODE) == 0;
    let sender = sys::peek_i32(info + SI_FIELDS) == SENDER.load(Relaxed);
    SEEN.store(details && sender && context == info + UCONTEXT, Relaxed);
    sys::fp_fill(8);
    count();
}

/// Changes its own frame as `CASE` says. 0-7 make it a bad one.
extern "C" fn forge(_: i32, frame: u64, _: u64) {
    // The records start with the FP one; the rest is zeros.
    let second = frame + RECORDS + FPSIMD_SIZE;
    match CASE.load(Relaxed) {
        // EL1h, 32-bit EL0, and interrupts masked.
        0 => sys::poke_u64(frame + PSTATE, 0x5),
        1 => sys::poke_u64(frame + PSTATE, 0x10),
        2 => sys::poke_u64(frame + PSTATE, 0x80),
        3 => sys::poke_u32(frame + RECORDS + 4, 0x200),
        4 => {
            sys::poke_u32(second, FPSIMD_MAGIC);
            sys::poke_u32(second + 4, FPSIMD_SIZE as u32);
        }
        // Good records up to the last byte, and none that ends the list.
        5 => {
            let mut at = second;
            while at < frame + FRAME_SIZE {
                sys::poke_u32(at, ESR_MAGIC);
                sys::poke_u32(at + 4, ESR_SIZE as u32);
                at += ESR_SIZE;
            }
        }
        6 => sys::sigreturn_to(frame + 8),
        7 => sys::sigreturn_to(UNMAPPED),
        8 => sys::poke_u64(frame + PC, exit_42 as *const () as u64),
        _ => sys::poke_u64(frame + SIGMASK, u64::MAX),
    }
}

/// Where the good forged frame goes on.
extern "C" fn exit_42() -> ! {
    sys::exit(42)
}

/// The first one sends `AGAIN` to itself, and notes how many handlers have
/// started when it ends.
extern "C" fn send_again(_: i32, _: u64, _: u64) {
    if count() == 1 {
        kill(me(), AGAIN.load(Relaxed));
        DURING.store(COUNT.load(Relaxed), Relaxed);
    }
}

/// Ends the program: with 0 if the fault is the expected one.
extern "C" fn see_fault(sig: i32, info: u64, _: u64) {
    let addr = FAULT.load(Relaxed);
    let code = sys::peek_i32(info + SI_CODE) == FAULT_CODE.load(Relaxed);
    let good = sys::read_u64(info + SI_FIELDS) == addr && sys::read_u64(info + FAULT_ADDRESS) == addr;
    sys::exit(i32::from(!(sig == SIGSEGV && code && good)))
}

fn run() -> Result<(), u8> {
    sending()?;
    handling()?;
    interrupting()?;
    children()?;
    groups()?;
    killed_asleep()?;
    stopping()?;
    stopped_in_a_call()?;
    change_signals()?;
    signals_to_the_stopped()?;
    stop_race()?;
    orphans()
}

/// Waits for a signal that ends the process. It ends by itself after a while.
fn wait_for_the_end() -> i32 {
    sys::spin_ms(sys::patience(LONG_MS));
    1
}

/// A child that only waits for a signal.
fn victim() -> i32 {
    spawn(wait_for_the_end)
}

/// As [`spawn`], but the child is alone in a process group of its own. Its
/// parent is in another group of the same session, so it can stop it: the group
/// is not orphaned.
fn job(child: impl FnOnce() -> i32) -> i32 {
    let pid = spawn(|| {
        sys::setpgid(0, 0);
        child()
    });
    // Here too, as a shell does it: the child may start late.
    sys::setpgid(pid, 0);
    pid
}

/// What `wait4` says about `pid`: the status, [`NOTHING`], or a negative errno.
fn wait_for(pid: i32, options: i32) -> i32 {
    let mut status = NOTHING;
    match sys::wait4(pid, &mut status, options) {
        0 => NOTHING,
        error if error < 0 => error as i32,
        _ => status,
    }
}

/// Sends `sig` to the child `pid`, if there is one.
fn send(pid: i32, sig: i32) -> bool {
    pid > 0 && kill(pid, sig) == 0
}

/// Sends `sig` to `pid`, and waits until that has stopped it.
fn stops(pid: i32, sig: i32) -> bool {
    send(pid, sig) && wait_for(pid, WUNTRACED) == stopped_by(sig)
}

/// Continues `pid`, which is stopped. The report is there when `kill` returns.
fn continues(pid: i32) -> bool {
    send(pid, SIGCONT) && wait_for(pid, WCONTINUED | WNOHANG) == CONTINUED
}

/// Ends `pid`, also if it is stopped.
fn ends(pid: i32) -> bool {
    send(pid, SIGKILL) && status_of(pid) == SIGKILL
}

fn sleep_ms(ms: i64) {
    sys::nanosleep(ms / 1000, ms % 1000 * 1_000_000, &mut [0; 2]);
}

/// Whether a byte comes from `fd` in time.
fn answers(fd: u32) -> bool {
    let mut fds = [PollFd::new(fd as i32, POLLIN)];
    sys::ppoll(&mut fds, Some(sys::patience(LONG_MS))) == 1 && read_byte(fd).is_some()
}

/// Reads all that is in the nonblocking pipe `fd`. It ends also if a program
/// goes on writing.
fn drain(fd: u32) {
    const PIECE: usize = 64;
    for _ in 0..=PIPE_SIZE / PIECE {
        if sys::read(fd, &mut [0; PIECE]) <= 0 {
            return;
        }
    }
}

/// Writes a byte to the nonblocking pipe `to` again and again: a program of
/// which one can see that it runs. `SIGPIPE` ends it when nobody can read any
/// more; `from` is this process's own read end.
fn tick(from: u32, to: u32) -> i32 {
    sys::close(from);
    loop {
        sys::write(to, b".");
        sys::sched_yield();
    }
}

/// Step 22: each stop signal stops a child, once, and `SIGCONT` continues it.
fn stopping() -> Result<(), u8> {
    for sig in [SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU] {
        let (from, to) = pipe(O_NONBLOCK).ok_or(22)?;
        let child = job(|| tick(from, to));
        sys::close(to);
        let good = answers(from) && stops(child, sig) && {
            // The stop is reported only once, and the child has not ended.
            let once = wait_for(child, WUNTRACED | WNOHANG) == NOTHING && wait_for(child, WNOHANG) == NOTHING;
            drain(from);
            sleep_ms(STILL_MS);
            once && sys::read(from, &mut [0; 1]) == -EAGAIN
        };
        let good = good && send(child, SIGCONT) && {
            // Only a wait that asks for it hears that it goes on.
            let not_asked = wait_for(child, WUNTRACED | WNOHANG) == NOTHING && wait_for(child, WNOHANG) == NOTHING;
            not_asked && wait_for(child, WCONTINUED) == CONTINUED
        };
        let good = good && wait_for(child, WCONTINUED | WUNTRACED | WNOHANG) == NOTHING && answers(from);
        // In any case, so that nothing is left behind.
        check(ends(child) && good, 22)?;
        sys::close(from);
    }
    ok(b"four signals stop a child, and SIGCONT continues it");
    Ok(())
}

/// Step 23: a program that is stopped while it waits for a pipe goes on
/// waiting. It loses nothing, and sees no `-EINTR`.
fn stopped_in_a_call() -> Result<(), u8> {
    const WORD: &[u8] = b"stopped";
    for while_stopped in [false, true] {
        let (from, to) = pipe(0).ok_or(23)?;
        let child = job(|| {
            sys::close(to);
            let mut buf = [0; 16];
            let n = sys::read(from, &mut buf);
            // Until the parent closes its end. `wait4` says of a child that has
            // ended only that, and no longer that it was continued.
            let end = sys::read(from, &mut [0; 1]);
            i32::from(!(n == WORD.len() as i64 && buf.starts_with(WORD) && end == 0))
        });
        pause();
        let stopped = stops(child, SIGSTOP);
        let early = while_stopped && sys::write(to, WORD) == WORD.len() as i64;
        let continued = send(child, SIGCONT) && {
            if while_stopped {
                // The child reads the word meanwhile, and the report stays.
                pause();
            }
            wait_for(child, WCONTINUED | WNOHANG) == CONTINUED
        };
        let late = !while_stopped && {
            pause();
            sys::write(to, WORD) == WORD.len() as i64
        };
        if !(stopped && continued) {
            send(child, SIGKILL);
        }
        sys::close(to);
        check(status_of(child) == 0 && (early || late), 23)?;
        sys::close(from);
    }
    ok(b"a read goes on after a stop");
    Ok(())
}

/// Step 24: `SIGCHLD` for a child that stops or goes on.
fn change_signals() -> Result<(), u8> {
    const CLD_STOPPED: i32 = 5;
    const CLD_CONTINUED: i32 = 6;
    let told = passes(|| {
        let child = job(wait_for_the_end);
        let saw = |n: u32, code: i32, status: i32| {
            let seen = [0, 1, 2].map(|i| CHILD[i].load(Relaxed));
            COUNT.load(Relaxed) == n && seen == [child, code, status]
        };
        // The signal may come in the middle of `wait4`, which then goes on.
        on(SIGCHLD as i32, see_child, SA_SIGINFO | SA_RESTART, 0);
        let good = stops(child, SIGTSTP) && saw(1, CLD_STOPPED, SIGTSTP);
        let good = good && continues(child) && saw(2, CLD_CONTINUED, SIGCONT);
        // With this flag only the end is worth a signal.
        on(SIGCHLD as i32, see_child, SA_SIGINFO | SA_RESTART | SA_NOCLDSTOP, 0);
        let good = good && stops(child, SIGSTOP) && continues(child) && COUNT.load(Relaxed) == 2;
        ends(child) && good && COUNT.load(Relaxed) == 3
    });
    check(told, 24)?;
    ok(b"SIGCHLD tells of a stop and a continue");
    Ok(())
}

/// Step 25: what other signals do to a stopped child.
fn signals_to_the_stopped() -> Result<(), u8> {
    let child = job(wait_for_the_end);
    let waits = stops(child, SIGSTOP) && send(child, SIGTERM) && {
        sleep_ms(STILL_MS);
        wait_for(child, WNOHANG) == NOTHING
    };
    send(child, SIGCONT);
    check(status_of(child) == SIGTERM && waits, 25)?;

    let child = job(wait_for_the_end);
    let stopped = stops(child, SIGTTIN);
    check(ends(child) && stopped, 25)?;
    ok(b"SIGTERM waits for SIGCONT, and SIGKILL does not");
    Ok(())
}

/// Step 26: a stop and a continue right after it, again and again, to a child
/// that runs on another CPU, if there is one. However the two meet, the child
/// runs in the end.
fn stop_race() -> Result<(), u8> {
    let (word, tell) = pipe(O_NONBLOCK).ok_or(26)?;
    let (from, to) = pipe(O_NONBLOCK).ok_or(26)?;
    let elsewhere = sys::sched_getaffinity() & !(1 << sys::getcpu().max(0));
    let child = job(|| {
        sys::close(tell);
        if elsewhere != 0 {
            sys::sched_setaffinity(elsewhere);
        }
        // Ends when the parent has closed its end.
        while poll_byte(word) == 1 {
            sys::write(to, b"a");
        }
        0
    });
    sys::close(word);
    let mut runs = true;
    for _ in 0..FLIP_ROUNDS {
        for _ in 0..FLIPS {
            runs &= send(child, SIGTSTP) && send(child, SIGCONT);
        }
        runs = runs && sys::write(tell, b"w") == 1 && answers(from);
        if !runs {
            break;
        }
    }
    sys::close(tell);
    if !runs {
        send(child, SIGKILL);
    }
    check(status_of(child) == 0 && runs, 26)?;
    sys::close(from);
    sys::close(to);
    ok(b"2,000 times stop and continue, and the child runs");
    Ok(())
}

/// Step 27: groups that nobody can continue, and PID 1.
fn orphans() -> Result<(), u8> {
    // The child stops its own child and ends. That one says its PID, and which
    // signals its handlers get.
    let (from, to) = pipe(0).ok_or(27)?;
    let parent = spawn(|| {
        sys::close(from);
        let Some((ready, tell)) = pipe(0) else { return 1 };
        let left = job(|| {
            TOLD.store(to, Relaxed);
            on(SIGHUP, tell_which, 0, 0);
            on(SIGCONT, tell_which, 0, 0);
            sys::write(to, &me().to_le_bytes());
            sys::write(tell, b"r");
            let start = sys::read_cntvct();
            while COUNT.load(Relaxed) < 2 && sys::ms_since(start) < sys::patience(LONG_MS) {
                sys::sched_yield();
            }
            0
        });
        sys::close(tell);
        i32::from(!(read_byte(ready).is_some() && stops(left, SIGSTOP)))
    });
    sys::close(to);
    let stopped = status_of(parent) == 0;
    let mut pid = [0; 4];
    let named = sys::read(from, &mut pid) == 4;
    let mut fds = [PollFd::new(from as i32, POLLIN)];
    let told = sys::ppoll(&mut fds, Some(sys::patience(LONG_MS))) == 1;
    if named && !told {
        // `init` cannot continue it, so it would stay for good.
        send(i32::from_le_bytes(pid), SIGKILL);
    }
    let mut got = [read_byte(from), read_byte(from)];
    got.sort_unstable();
    // The end of the pipe: that process has ended too.
    let gone = read_byte(from).is_none();
    check(stopped && named && got == [Some(SIGHUP as u8), Some(SIGCONT as u8)] && gone, 27)?;
    sys::close(from);

    // Alone in a session: nobody in it could continue the child.
    let (from, to) = pipe(O_NONBLOCK).ok_or(27)?;
    let child = spawn(|| {
        sys::setsid();
        tick(from, to)
    });
    sys::close(to);
    let runs = answers(from) && [SIGTSTP, SIGTTIN, SIGTTOU].iter().all(|&sig| {
        let sent = send(child, sig);
        sleep_ms(STILL_MS);
        drain(from);
        sent && wait_for(child, WUNTRACED | WNOHANG) == NOTHING && answers(from)
    });
    let stopped = stops(child, SIGSTOP);
    check(ends(child) && runs && stopped, 27)?;
    sys::close(from);

    check(kill(1, SIGSTOP) == 0 && kill(1, SIGTSTP) == 0 && kill(1, 0) == 0, 27)?;
    ok(b"orphaned groups, and PID 1");
    Ok(())
}

/// Steps 19 and 20: process groups and sessions.
fn groups() -> Result<(), u8> {
    let (a, b) = (victim(), victim());
    check(a > 0 && b > 0 && sys::getpgid(a) == sys::getpgid(0), 19)?;
    check(sys::setpgid(a, 0) == 0 && sys::setpgid(b, a) == 0 && sys::getpgid(b) == i64::from(a), 19)?;
    // This process is in another group, or it would end here too.
    check(kill(-a, SIGTERM) == 0, 19)?;
    let mut ended = [0i64; 2];
    for pid in &mut ended {
        let mut status = -1;
        *pid = sys::wait4(-a, &mut status, 0);
        check(status == SIGTERM, 19)?;
    }
    check(ended == [i64::from(a), i64::from(b)] || ended == [i64::from(b), i64::from(a)], 19)?;
    check(sys::wait4(-a, &mut 0, 0) == -ECHILD, 19)?;
    check(kill(-a, 0) == -ESRCH && kill(-NO_PID, SIGTERM) == -ESRCH, 19)?;
    // 0 is the caller's own group, with the caller.
    let own = passes(|| {
        let alone = sys::setpgid(0, 0) == 0;
        let child = victim();
        on(SIGUSR1, just_count, 0, 0);
        let sent = kill(0, SIGUSR1) == 0 && COUNT.load(Relaxed) == 1;
        let mut status = -1;
        alone && sent && sys::wait4(0, &mut status, 0) == i64::from(child) && status == SIGUSR1
    });
    check(own, 19)?;
    ok(b"groups");

    check(passes(leader_rules) && passes(child_rules), 20)?;
    ok(b"setsid and setpgid errors");
    Ok(())
}

/// Step 21: `SIGKILL` ends a process that sleeps inside a call. The leak
/// self-test checks that nothing of it is left in a queue.
fn killed_asleep() -> Result<(), u8> {
    let (from, to) = pipe(0).ok_or(21)?;
    for call in 0..4 {
        let child = spawn(|| {
            match call {
                0 => sys::read(from, &mut [0; 1]),
                // The terminal.
                1 => sys::read(0, &mut [0; 1]),
                2 => sys::nanosleep(HOUR_S, 0, &mut [0; 2]),
                _ => {
                    // The signal must end its child too.
                    sys::setpgid(0, 0);
                    i64::from(status_of(victim()))
                }
            };
            1
        });
        // Here too, as a shell does it: the child may start late.
        if call == 3 {
            sys::setpgid(child, 0);
        }
        pause();
        let target = if call == 3 { -child } else { child };
        check(child > 0 && kill(target, SIGKILL) == 0 && status_of(child) == SIGKILL, 21)?;
    }
    check(sys::close(from) == 0 && sys::close(to) == 0, 21)?;
    ok(b"SIGKILL ends a process that sleeps");
    Ok(())
}

/// What a session leader, a group leader and a stranger may not do.
fn leader_rules() -> bool {
    let parent = sys::getppid() as i32;
    let sid = i64::from(me());
    let new = sys::setsid() == sid && sys::getsid(0) == sid && sys::getpgid(0) == sid;
    let leader = sys::setsid() == -EPERM && sys::setpgid(0, 0) == -EPERM;
    let group_leader = passes(|| {
        let inherited = sys::getsid(0) == sid && sys::getpgid(0) == sid;
        inherited && sys::setpgid(0, 0) == 0 && sys::setsid() == -EPERM && sys::getsid(0) == sid
    });
    let nobody = sys::setpgid(NO_PID, 0) == -ESRCH && sys::getpgid(NO_PID) == -ESRCH && sys::getsid(-1) == -ESRCH;
    new && leader && group_leader && nobody && sys::setpgid(parent, 0) == -ESRCH && sys::setpgid(0, -1) == -EINVAL
}

/// What a process may not do with its child.
fn child_rules() -> bool {
    // A group that does not exist, and the number of a process that made none.
    let child = victim();
    let no_group = sys::setpgid(child, NO_PID) == -EPERM && sys::setpgid(0, child) == -EPERM;
    kill(child, SIGKILL);
    let ended = status_of(child) == SIGKILL;

    let Some((from, to)) = pipe(O_CLOEXEC) else { return false };
    let away = spawn(|| {
        sys::setsid();
        sys::write(to, b"s");
        sys::spin_ms(sys::patience(LONG_MS));
        1
    });
    let other_session = read_byte(from) == Some(b's') && sys::setpgid(away, 0) == -EPERM;
    // A group of another session.
    let other_group = sys::setpgid(0, away) == -EPERM;
    kill(away, SIGKILL);
    let gone = status_of(away) == SIGKILL;

    // The pipe closes when the new program starts. The program runs until it
    // gets a byte from another one.
    let Some((word, tell)) = pipe(O_CLOEXEC) else { return false };
    let program = spawn(|| {
        sys::dup3(word, WAIT_FD, 0);
        let argv = [c"vforktest".as_ptr() as u64, c"wait".as_ptr() as u64, 0];
        sys::execve(c"/vforktest".as_ptr() as u64, argv.as_ptr() as u64, [0u64].as_ptr() as u64);
        1
    });
    sys::close(to);
    let execed = read_byte(from).is_none() && sys::setpgid(program, 0) == -EACCES;
    sys::write(tell, b"g");
    no_group && ended && other_session && other_group && gone && execed && status_of(program) == 5 << 8
}

/// Forks a helper that sends `SIGUSR1` to this process, once it sleeps in the
/// call that comes next. When the handler has run, and with it the call has its
/// result or has started again, the helper runs `then` and exits with what that
/// returns. The handler must be `just_count`.
fn interrupt_me(then: impl FnOnce() -> i32) -> i32 {
    let target = me();
    let (Some((ready, tell)), Some((handled, told))) = (pipe(0), pipe(0)) else { return -1 };
    let helper = spawn(|| {
        // So `handled` ends if the target does.
        sys::close(told);
        read_byte(ready);
        wait_until_asleep(target);
        kill(target, SIGUSR1);
        read_byte(handled);
        wait_until_asleep(target);
        then()
    });
    TOLD.store(told, Relaxed);
    for fd in [ready, handled] {
        sys::close(fd);
    }
    // The last thing before the call.
    sys::write(tell, b"r");
    helper
}

/// Steps 11-13: a signal comes while a call sleeps. Each runs in a child of its
/// own, so its handlers and its count are new.
fn interrupting() -> Result<(), u8> {
    let read = passes(|| {
        on(SIGUSR1, just_count, 0, 0);
        let Some((from, _to)) = pipe(0) else { return false };
        let helper = interrupt_me(|| 0);
        let r = sys::read(from, &mut [0u8; 1]);
        r == -EINTR && COUNT.load(Relaxed) == 1 && status_of(helper) == 0
    });
    check(read, 11)?;
    ok(b"read without SA_RESTART gives -EINTR");

    let read = passes(|| {
        on(SIGUSR1, just_count, SA_RESTART, 0);
        let Some((from, to)) = pipe(0) else { return false };
        let helper = interrupt_me(|| i32::from(sys::write(to, b"z") != 1));
        read_byte(from) == Some(b'z') && COUNT.load(Relaxed) == 1 && status_of(helper) == 0
    });
    check(read, 12)?;
    ok(b"read with SA_RESTART goes on");

    let interrupted = passes(|| {
        on(SIGUSR1, just_count, 0, 0);
        let helper = interrupt_me(|| 5);
        let mut status = -1;
        let r = sys::wait4(helper, &mut status, WUNTRACED);
        r == -EINTR && status == -1 && COUNT.load(Relaxed) == 1 && status_of(helper) == 5 << 8
    });
    let restarted = passes(|| {
        on(SIGUSR1, just_count, SA_RESTART, 0);
        status_of(interrupt_me(|| 5)) == 5 << 8 && COUNT.load(Relaxed) == 1
    });
    check(interrupted && restarted, 13)?;
    ok(b"wait4, both ways");
    Ok(())
}

/// Steps 14-18: `SIGCHLD`, a write cut short, `SIGPIPE` and `rt_sigsuspend`.
fn children() -> Result<(), u8> {
    let rounds = passes(|| {
        on(SIGCHLD as i32, just_count, 0, 0);
        (0..ROUNDS).all(|i| {
            let child = spawn(|| i);
            // Every second child ends before this process calls `wait4`.
            if i % 2 == 1 {
                sys::spin_ms(1);
                sys::sched_yield();
            }
            status_of(child) == i << 8 && COUNT.load(Relaxed) == i as u32 + 1
        })
    });
    check(rounds, 14)?;
    ok(b"a SIGCHLD handler does not change wait4's result");

    // `SA_RESTART` must not run a call again that has a result.
    let write = passes(|| {
        on(SIGUSR1, just_count, SA_RESTART, 0);
        let Some((_from, to)) = pipe(0) else { return false };
        let helper = interrupt_me(|| 0);
        let r = sys::write(to, &[b'b'; 12_000]);
        r == PIPE_SIZE as i64 && COUNT.load(Relaxed) == 1 && status_of(helper) == 0
    });
    check(write, 15)?;
    ok(b"a write that moved bytes returns their count");

    let writer = spawn(|| {
        if let Some((from, to)) = pipe(0) {
            sys::close(from);
            sys::write(to, b"x");
        }
        1
    });
    check(status_of(writer) == SIGPIPE, 16)?;
    ok(b"SIGPIPE kills by default");

    let suspend = passes(|| {
        on(SIGUSR1, just_count, 0, 0);
        sys::sigprocmask(SIG_BLOCK, sigbit(SIGUSR1));
        // One that waits already, and one that comes later.
        kill(me(), SIGUSR1);
        let first = COUNT.load(Relaxed) == 0 && sys::sigsuspend(0) == -EINTR && COUNT.load(Relaxed) == 1;
        let helper = interrupt_me(|| 0);
        let second = sys::sigsuspend(sigbit(SIGUSR2)) == -EINTR && COUNT.load(Relaxed) == 2;
        first && second && sys::blocked() == sigbit(SIGUSR1) && status_of(helper) == 0
    });
    check(suspend, 17)?;
    ok(b"rt_sigsuspend");

    // The child is gone, not a zombie: `kill` does not find it either.
    let leaves_nothing = || {
        let child = spawn(|| {
            sys::spin_ms(PAUSE_MS);
            3
        });
        let mut status = -1;
        child > 0 && sys::wait4(child, &mut status, 0) == -ECHILD && status == -1 && kill(child, 0) == -ESRCH
    };
    let ignored = passes(|| {
        sigaction(SIGCHLD as i32, SIG_IGN, 0, 0);
        leaves_nothing()
    });
    // With this flag the handler still runs.
    let no_wait = passes(|| {
        on(SIGCHLD as i32, just_count, SA_NOCLDWAIT, 0);
        leaves_nothing() && COUNT.load(Relaxed) == 1
    });
    check(ignored && no_wait, 18)?;
    ok(b"ignored SIGCHLD leaves no zombie");
    Ok(())
}

/// Installs `f` for `sig`. In a test this cannot fail; if it does, the
/// signal's default action ends the child with the wrong status.
fn on(sig: i32, f: Handler, flags: u64, mask: u64) {
    sigaction(sig, handler(f), flags, mask);
}

/// The status of a child whose handler forges its frame as `case` says.
fn forged(case: u32) -> i32 {
    status_of(spawn(|| {
        CASE.store(case, Relaxed);
        on(SIGUSR1, forge, SA_SIGINFO, 0);
        kill(me(), SIGUSR1);
        // Only case 9 comes back here. All signals are blocked now, but
        // nobody can block this one.
        if case == 9 && sys::blocked() & sigbit(SIGTERM) != 0 {
            kill(me(), SIGKILL);
        }
        1
    }))
}

/// In a child: `SIGUSR1` runs `send_again` with `flags` and `mask`, and that
/// sends `again`, which counts too. Whether `during` handlers had started
/// when the first one ended, and 2 in the end.
fn nests(again: i32, flags: u64, mask: u64, during: u32) -> bool {
    passes(|| {
        AGAIN.store(again, Relaxed);
        on(SIGUSR2, just_count, 0, 0);
        on(SIGUSR1, send_again, flags, mask);
        kill(me(), SIGUSR1);
        DURING.load(Relaxed) == during && COUNT.load(Relaxed) == 2 && sys::blocked() == 0
    })
}

/// Whether a child that writes to `addr` gets `SIGSEGV` with `code`.
fn faults(addr: u64, code: i32) -> bool {
    status_of(spawn(|| {
        FAULT.store(addr, Relaxed);
        FAULT_CODE.store(code, Relaxed);
        on(SIGSEGV, see_fault, SA_SIGINFO, 0);
        sys::fill(addr, 1, 1, 1);
        2
    })) == 0
}

/// Steps 8-10: handlers, and `rt_sigreturn`.
fn handling() -> Result<(), u8> {
    let checked = passes(|| {
        SENDER.store(me(), Relaxed);
        on(SIGUSR1, look, SA_SIGINFO, 0);
        let limit = sys::patience(LONG_MS);
        let same = sys::check_all_registers_across(NR_KILL, me() as u64, SIGUSR1 as u64, &COUNT, limit);
        same && SEEN.load(Relaxed) && COUNT.load(Relaxed) == 1
    });
    check(checked, 8)?;
    // The same from an interrupt: the signal comes while the child waits.
    SENDER.store(me(), Relaxed);
    let (from, to) = pipe(0).ok_or(8)?;
    let child = spawn(|| {
        on(SIGUSR1, look, SA_SIGINFO, 0);
        sys::write(to, b"r");
        let same = sys::check_all_registers_across(NR_GETPID, 0, 0, &COUNT, sys::patience(LONG_MS));
        i32::from(!(same && SEEN.load(Relaxed) && COUNT.load(Relaxed) == 1))
    });
    sys::close(to);
    check(read_byte(from) == Some(b'r'), 8)?;
    sys::close(from);
    pause();
    check(kill(child, SIGUSR1) == 0 && status_of(child) == 0, 8)?;
    ok(b"a handler runs, and every register comes back");

    for case in 0..8 {
        check(forged(case) == SIGSEGV, 9)?;
    }
    check(forged(8) == 42 << 8, 9)?;
    ok(b"a forged frame gives SIGSEGV");

    // While a handler runs, its own signal waits, and so does `sa_mask`.
    check(nests(SIGUSR1, 0, 0, 1) && nests(SIGUSR2, 0, sigbit(SIGUSR2), 1), 10)?;
    check(nests(SIGUSR1, SA_NODEFER, 0, 2) && nests(SIGUSR2, 0, 0, 2), 10)?;
    let once = spawn(|| {
        on(SIGUSR1, just_count, SA_RESETHAND, 0);
        kill(me(), SIGUSR1);
        if COUNT.load(Relaxed) == 1 {
            kill(me(), SIGUSR1);
        }
        1
    });
    check(status_of(once) == SIGUSR1, 10)?;
    check(sys::sigaction_raw(SIGUSR1, &[handler(just_count), 0, 0, 0]) == -EINVAL, 10)?;
    check(forged(9) == SIGKILL, 10)?;

    const MAPERR: i32 = 1;
    const ACCERR: i32 = 2;
    let page = sys::mmap(0, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, 0);
    check(page > 0 && faults(UNMAPPED, MAPERR) && faults(page as u64, ACCERR), 10)?;
    sys::munmap(page as u64, PAGE);
    // No room for the frame: not even a `SIGSEGV` handler can help.
    let lost = spawn(|| {
        on(SIGUSR1, just_count, 0, 0);
        on(SIGSEGV, just_count, 0, 0);
        sys::kill_with_stack(UNMAPPED, me(), SIGUSR1)
    });
    check(status_of(lost) == SIGSEGV, 10)?;
    let after_exec = spawn(|| {
        on(SIGUSR1, just_count, 0, 0);
        sigaction(SIGUSR2, SIG_IGN, 0, 0);
        let argv = [c"sigtest".as_ptr() as u64, c"after-exec".as_ptr() as u64, 0];
        sys::execve(c"/sigtest".as_ptr() as u64, argv.as_ptr() as u64, (&raw const argv[2]) as u64);
        1
    });
    check(status_of(after_exec) == 0, 10)?;
    ok(b"flags and masks");
    Ok(())
}

/// Steps 1-7: sending, the mask and the default actions.
fn sending() -> Result<(), u8> {
    let child = victim();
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
        // In a session of its own its group is orphaned, whoever has started
        // this program. So `SIGTSTP` does nothing.
        sys::setsid();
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
    let (word, tell) = pipe(O_NONBLOCK).ok_or(6)?;
    let parent = spawn(|| {
        // So `word` ends if the test does.
        sys::close(tell);
        sys::vfork_run(outlive_the_parent, u64::from(to) | (u64::from(word) << 32), &mut stack);
        1
    });
    sys::close(to);
    sys::close(word);
    check(poll_byte(from) == 1 && kill(parent, SIGKILL) == 0 && status_of(parent) == SIGKILL, 6)?;
    // Still nothing new to read: the grandchild has not finished.
    check(sys::read(from, &mut [0u8; 1]) == -EAGAIN && sys::write(tell, b"g") == 1, 6)?;
    check(poll_byte(from) == 1 && poll_byte(from) == 0, 6)?;
    sys::close(from);
    sys::close(tell);
    ok(b"vfork and SIGKILL");

    let child = spawn(|| {
        sys::breakpoint();
        1
    });
    check(status_of(child) == SIGTRAP, 7)?;
    ok(b"brk gives SIGTRAP");
    Ok(())
}
