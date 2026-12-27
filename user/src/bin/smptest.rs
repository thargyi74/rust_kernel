// SPDX-License-Identifier: GPL-2.0-only
//! Programs on several CPUs at once (M7 plan, Task 12): two readers of one
//! pipe and of one open file, two writers that append to one file, busy
//! programs that spread over the CPUs, a program that moves between two busy
//! CPUs, a signal to a program that runs on another CPU, signals to a
//! process group while one of it forks, and `sendfile` from a file that two
//! programs share (M7 leftovers plan, Task 2). Each step prints
//! `smptest: <what> OK`, or `smptest: FAIL step N` and returns N. With
//! `argv[1] == "quiet"` it prints only failures, and moves less often; with
//! `load` it does so too, leaves out the steps that need `/tmp` or a free CPU
//! (3, 4 and 9), and says on fd 2 what works, for `loadtest`. With one CPU there is nothing to test: it says
//! so and returns 0. With `argv[1] == "measure"` it tests nothing, and prints
//! how long some things take (`cargo xtask measure`, M7 plan, Task 14); as
//! PID 1 it then powers the machine off.
//!
//! Children tell this program through a pipe that they are ready, and wait for
//! its word through another one. So no step needs a sleep to get the timing
//! right; the time limits only find a hang. Linux counterpart: none
//! (`tools/testing/selftests` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicI32, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use sys::{
    AT_FDCWD, Line, MAP_ANONYMOUS, MAP_PRIVATE, MESSAGE_LEN, O_APPEND, O_CREAT, O_EXCL, O_RDONLY, O_WRONLY, POLLIN,
    PROT_READ, PROT_WRITE, PollFd, SA_RESTART, SA_SIGINFO, SEEK_CUR, SEEK_SET, SIG_BLOCK, SIG_IGN, SIG_UNBLOCK, SIGKILL,
    SIGPIPE, SIGTERM, SIGUSR1, close, getcpu, lseek, message_byte, read, read_cntvct, sendfile, write,
};

/// The two CPUs that most steps use: the first two that this program may.
type Cpus = [u64; 2];

/// How many bytes a pipe holds.
const PIPE_SIZE: usize = 8192;
/// Step 2's numbers: 4-byte words, 64 KiB of them, eight full pipes. A map has
/// one bit for each, and goes through a pipe in one piece.
const PIPE_MAP: usize = 64 * 1024 / 4 / 8;
/// Step 3's: 32 KiB.
const FILE_MAP: usize = 32 * 1024 / 4 / 8;
/// How many bytes a reader of steps 2 and 3 asks for: few, so that the two
/// take turns often.
const READ: usize = 512;
/// How often steps 2 and 3 run.
const ROUNDS: usize = 10;

/// The file of steps 3 and 4.
const PATH: &[u8] = b"/tmp/smptest\0";
/// How many large records each writer of step 4 appends, and how often. Two
/// writers fill 64,000 bytes: the most that a file takes is 65,536.
const LARGE_RECORDS: u32 = 16;
const LARGE_ROUNDS: usize = 5;

/// Step 5: so many programs, busy for so long.
const BUSY: usize = 8;
const BUSY_MS: u64 = 50;

/// Step 8: how often it runs, and how many children the program makes that is
/// killed meanwhile.
const GROUP_ROUNDS: u64 = 8;
const GROUP_CHILDREN: usize = 8;
/// Step 9: how much memory its program has, so that a `fork` takes a while.
const COPIED: u64 = 4 * 1024 * 1024;
/// Where `si_pid` is in the `siginfo_t`.
const SI_PID: u64 = 16;

/// `measure`: how often each thing is timed, and how often if it may have to
/// wait for a tick or needs a new program.
const TIMES: usize = 2000;
const FEW_TIMES: usize = 200;
/// `measure`: how many pages a program reads after a switch.
const PAGES: u64 = 64;
const PAGE: u64 = 4096;

/// How long a program may be stuck in steps 6 to 8 and 11, and how long step 9
/// tries.
const LIMIT_MS: u64 = 20_000;

/// How many signals step 6's program has got.
static COUNT: AtomicU32 = AtomicU32::new(0);
/// The counter when step 7's signal came, and the CPU.
static ARRIVED: AtomicU64 = AtomicU64::new(0);
static ARRIVED_ON: AtomicI64 = AtomicI64::new(-1);
/// Who sent step 9's signal.
static SENDER: AtomicI32 = AtomicI32::new(-1);

fn ok(what: &[u8]) {
    sys::report_ok(b"smptest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    if args.arg(1) == Some(b"measure") {
        let good = measure().is_some();
        let what: &[u8] = if good { b"smptest: measured OK\n" } else { b"smptest: FAIL: measure\n" };
        write(1, what);
        if sys::getpid() == 1 {
            sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
        }
        return i32::from(!good);
    }
    sys::set_mode(args.arg(1));
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"smptest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run() -> Result<(), u8> {
    // Every CPU that there is.
    check(sys::sched_setaffinity(u64::MAX) == 0, 1)?;
    let usable = sys::sched_getaffinity();
    check(usable != 0, 1)?;
    if usable.count_ones() < 2 {
        sys::report(b"smptest: skipped, there is only one CPU\n");
        return Ok(());
    }
    let cpus = [usable, usable & (usable - 1)].map(|mask| u64::from(mask.trailing_zeros()));
    // If the readers of a pipe fail, its writer should see an error, and say
    // which step it was.
    check(sys::sigaction(SIGPIPE, SIG_IGN, 0, 0) == 0, 1)?;

    check(one_full_pipe(cpus), 1)?;
    ok(b"a read gives no more than a full pipe");
    check(shared_pipe(cpus), 2)?;
    ok(b"two readers of one pipe get every word once");
    // Under load, `/tmp` belongs to `fstest`.
    if !sys::under_load() {
        check(shared_file(cpus), 3)?;
        ok(b"two readers of one open file get every word once");
        let large = || append::<2000>(cpus, LARGE_RECORDS);
        check(append::<16>(cpus, 500) && (0..LARGE_ROUNDS).all(|_| large()), 4)?;
        ok(b"two programs that append never mix their records");
    }
    check(spread(usable), 5)?;
    ok(b"8 busy programs use more than one CPU");
    check(moves(cpus), 6)?;
    ok(b"a program moves between two busy CPUs");
    remote_signal(cpus, usable)?;
    check((0..GROUP_ROUNDS).all(|round| group_signal(cpus, round)), 8)?;
    ok(b"a signal to a group misses no new child");
    if !sys::under_load() {
        check(blocked_signal(cpus), 9)?;
        ok(b"a blocked signal to a group reaches a new child");
    }
    check(shared_sendfile(cpus), 10)?;
    ok(b"two sendfiles from one open file send every byte once");
    check(sendfile_waits(cpus, MESSAGE_LEN) && sendfile_waits(cpus, 100), 11)?;
    ok(b"a sendfile that waits for room keeps nobody from the file");
    // The leak self-test counts right after this program: then it must have
    // ended on another CPU than the first one, where PID 1 waits for it.
    check(pin(cpus[1]), 11)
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

/// A pipe, as its read end and its write end.
fn pipe() -> Option<(u32, u32)> {
    let mut fds = [0; 2];
    (sys::pipe2(&mut fds, 0) == 0).then_some((fds[0] as u32, fds[1] as u32))
}

/// Fills `buf` from `fd`. False if the file ends before that.
fn read_whole(fd: u32, buf: &mut [u8]) -> bool {
    let mut done = 0;
    while done < buf.len() {
        match read(fd, &mut buf[done..]) {
            n if n > 0 => done += n as usize,
            _ => return false,
        }
    }
    true
}

/// Moves this program to `cpu`, and holds it there.
fn pin(cpu: u64) -> bool {
    sys::sched_setaffinity(1 << cpu) == 0 && getcpu() == cpu as i64
}

/// Runs `child(0)` and `child(1)` in two children, one on each of `cpus`, which
/// start together. This program runs `parent` meanwhile. True if all three
/// return true.
///
/// If one of them fails, nobody waits forever: this program returns, ends, and
/// closes its pipes with that.
fn together(cpus: Cpus, child: impl Fn(usize) -> bool, parent: impl FnOnce() -> bool) -> bool {
    let (Some((ready, tell)), Some((go, start))) = (pipe(), pipe()) else { return false };
    let mut pids = [0; 2];
    for (i, pid) in pids.iter_mut().enumerate() {
        *pid = spawn(|| {
            // Now only the parent has this end, so `go` ends if it does.
            close(start);
            let pinned = pin(cpus[i]);
            let told = write(tell, if pinned { b"r" } else { b"f" }) == 1;
            let started = read(go, &mut [0]) == 1;
            i32::from(!(pinned && told && started && child(i)))
        });
    }
    let mut answers = [0; 2];
    let forked = pids.iter().all(|&pid| pid > 0) && close(tell) == 0 && close(go) == 0;
    let good = forked && read_whole(ready, &mut answers) && answers == *b"rr" && write(start, b"gg") == 2 && parent();
    good && pids.into_iter().all(|pid| status_of(pid) == 0) && close(ready) == 0 && close(start) == 0
}

/// Step 1: a writer on another CPU fills the pipe again while a read copies.
/// The read must still end after what a full pipe holds.
fn one_full_pipe(cpus: Cpus) -> bool {
    const BYTES: usize = 64 * 1024;
    let Some((from, to)) = pipe() else { return false };
    let reader = || {
        let mut buf = [0u8; 2 * PIPE_SIZE];
        let mut total = 0;
        close(to);
        loop {
            match read(from, &mut buf) {
                0 => return total == BYTES,
                n if n > 0 && n as usize <= PIPE_SIZE => total += n as usize,
                _ => return false,
            }
        }
    };
    let writer = || {
        close(from);
        write(to, &[b'w'; BYTES]) == BYTES as i64
    };
    let child = |i: usize| if i == 0 { reader() } else { writer() };
    together(cpus, child, || close(from) == 0 && close(to) == 0)
}

/// `N` bytes: the 4-byte numbers from 0 up.
fn numbers<const N: usize>() -> [u8; N] {
    core::array::from_fn(|at| ((at / 4) as u32).to_le_bytes()[at % 4])
}

/// Reads numbers from `fd` to the end of the file, and marks each one in `map`.
/// False for a number that is too large, or that has come before.
fn collect(fd: u32, map: &mut [u8]) -> bool {
    let mut buf = [0u8; READ];
    loop {
        let n = match read(fd, &mut buf) {
            0 => return true,
            n if n > 0 && n % 4 == 0 => n as usize,
            _ => return false,
        };
        for word in buf[..n].as_chunks::<4>().0 {
            let i = u32::from_le_bytes(*word) as usize;
            let bit = 1 << (i % 8);
            match map.get_mut(i / 8) {
                Some(byte) if *byte & bit == 0 => *byte |= bit,
                _ => return false,
            }
        }
    }
}

/// Two readers of the open file `fd`, on two CPUs, must get the numbers below
/// `MAP * 8` between them, each one once. `other_end` is the end of the pipe
/// that a reader must close. Once both are ready, `feed` runs. `None` if
/// anything is wrong; otherwise whether both readers got something.
fn share<const MAP: usize>(
    cpus: Cpus,
    fd: u32,
    other_end: Option<u32>,
    feed: impl FnOnce() -> bool,
) -> Option<bool> {
    let (results, tell) = pipe()?;
    let reader = |_: usize| {
        if let Some(end) = other_end {
            close(end);
        }
        let mut map = [0u8; MAP];
        collect(fd, &mut map) && write(tell, &map) == MAP as i64
    };
    let mut maps = [[0u8; MAP]; 2];
    let good = together(cpus, reader, || {
        close(tell) == 0 && feed() && maps.iter_mut().all(|map| read_whole(results, map))
    });
    let [a, b] = maps;
    let once = a.iter().zip(&b).all(|(a, b)| a & b == 0 && a | b == 0xff);
    let some = |map: [u8; MAP]| map.iter().any(|&byte| byte != 0);
    (good && once && close(results) == 0).then(|| some(a) && some(b))
}

/// Runs `round` [`ROUNDS`] times. Each one must be right, and at least one must
/// have been a real test, with something for both readers.
fn rounds(mut round: impl FnMut() -> Option<bool>) -> bool {
    let mut both = 0;
    for _ in 0..ROUNDS {
        match round() {
            Some(shared) => both += usize::from(shared),
            None => return false,
        }
    }
    both > 0
}

/// Step 2: two readers of one pipe.
fn shared_pipe(cpus: Cpus) -> bool {
    let data = numbers::<{ PIPE_MAP * 32 }>();
    rounds(|| {
        let (from, to) = pipe()?;
        // Without `from`, so that the write ends if both readers do.
        let feed = || close(from) == 0 && write(to, &data) == data.len() as i64 && close(to) == 0;
        share::<PIPE_MAP>(cpus, from, Some(to), feed)
    })
}

/// Step 3: two readers of one open file, so with one position.
fn shared_file(cpus: Cpus) -> bool {
    let data = numbers::<{ FILE_MAP * 32 }>();
    let fd = sys::openat(AT_FDCWD, PATH, O_CREAT | O_EXCL | O_WRONLY, 0o600);
    if fd < 0 || write(fd as u32, &data) != data.len() as i64 || close(fd as u32) != 0 {
        return false;
    }
    let good = rounds(|| {
        let fd = u32::try_from(sys::openat(AT_FDCWD, PATH, O_RDONLY, 0)).ok()?;
        share::<FILE_MAP>(cpus, fd, None, || true).filter(|_| close(fd) == 0)
    });
    good && sys::unlinkat(AT_FDCWD, PATH, 0) == 0
}

/// Record `i` of `writer`. Each of its words says so.
fn record<const SIZE: usize>(writer: usize, i: u32) -> [u8; SIZE] {
    let word = (((writer as u32) << 16) | i).to_le_bytes();
    core::array::from_fn(|at| word[at % 4])
}

/// Step 4: two programs open one file, each for itself, and append `each`
/// records of `SIZE` bytes. Then the file must have every record, whole, and
/// those of one writer in order.
fn append<const SIZE: usize>(cpus: Cpus, each: u32) -> bool {
    let fd = sys::openat(AT_FDCWD, PATH, O_CREAT | O_EXCL | O_RDONLY, 0o600);
    let Ok(fd) = u32::try_from(fd) else { return false };
    let writer = |writer: usize| {
        let Ok(fd) = u32::try_from(sys::openat(AT_FDCWD, PATH, O_WRONLY | O_APPEND, 0)) else { return false };
        (0..each).all(|i| write(fd, &record::<SIZE>(writer, i)) == SIZE as i64)
    };
    let written = together(cpus, writer, || true);

    let mut buf = [0u8; SIZE];
    let mut next = [0u32; 2];
    let whole = (0..2 * each).all(|_| {
        let got = read_whole(fd, &mut buf);
        let from = (0..2).find(|&writer| buf == record::<SIZE>(writer, next[writer]));
        match from {
            Some(writer) if got => {
                next[writer] += 1;
                true
            }
            _ => false,
        }
    });
    let ended = next == [each; 2] && read(fd, &mut buf) == 0;
    written && whole && ended && close(fd) == 0 && sys::unlinkat(AT_FDCWD, PATH, 0) == 0
}

/// Step 5: [`BUSY`] programs that may run anywhere do not all stay on one CPU,
/// and none runs outside `usable`. Each one's exit code is the set of CPUs that
/// it has seen.
fn spread(usable: u64) -> bool {
    let busy = || {
        let start = read_cntvct();
        let mut seen = 0i32;
        while sys::ms_since(start) < BUSY_MS {
            seen |= 1i32 << getcpu();
        }
        seen
    };
    let pids: [i32; BUSY] = core::array::from_fn(|_| spawn(busy));
    let mut seen = 0u64;
    let ended = pids.map(status_of).into_iter().all(|status| {
        seen |= (status >> 8) as u64;
        status > 0 && status & 0xff == 0
    });
    ended && seen & !usable == 0 && seen.count_ones() >= 2
}

extern "C" fn count(_: i32, _: u64, _: u64) {
    COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);
}

/// Step 6: a program moves between two CPUs, on which two others each are
/// always busy, and gets a signal for each move. This program is the watchdog.
fn moves(cpus: Cpus) -> bool {
    let want = if sys::loud() { 200 } else { 40 };
    // Before the pipe, so that only the mover has its write end.
    let load: [i32; 4] = core::array::from_fn(|i| {
        spawn(|| {
            while pin(cpus[i % 2]) {
                sys::spin_ms(BUSY_MS);
            }
            1
        })
    });
    let good = load.iter().all(|&pid| pid > 0) && watch_moves(cpus, want);
    let stopped = load.map(|pid| pid > 0 && sys::kill(pid, SIGKILL) == 0 && status_of(pid) == SIGKILL);
    good && stopped == [true; 4]
}

/// Starts the program that moves, and sends it a signal each time that it says
/// where it goes next.
fn watch_moves(cpus: Cpus, want: usize) -> bool {
    let Some((from, to)) = pipe() else { return false };
    let mover = spawn(|| {
        let handled = sys::sigaction(SIGUSR1, sys::handler(count), SA_RESTART, 0) == 0;
        let moved = (0..want).all(|i| {
            let cpu = cpus[i % 2];
            write(to, &[getcpu() as u8, cpu as u8]) == 2 && pin(cpu)
        });
        // One will come: the watchdog sends one for each message.
        while handled && moved && COUNT.load(Relaxed) == 0 {
            sys::sched_yield();
        }
        i32::from(!(handled && moved))
    });
    if mover < 0 || close(to) != 0 {
        return false;
    }
    let mut last = [0u8; 2];
    let mut n = 0;
    let good = loop {
        if sys::ppoll(&mut [PollFd::new(from as i32, POLLIN)], Some(LIMIT_MS)) != 1 {
            let mut line = Line::new();
            line.push(b"smptest: stuck: PID ").int(i64::from(mover)).push(b", last on CPU ").num(u64::from(last[0]));
            line.push(b", asked for CPU ").num(u64::from(last[1])).push(b" in move ").num(n as u64).push(b"\n").print();
            sys::kill(mover, SIGKILL);
            break false;
        }
        match read(from, &mut last) {
            2 => {
                n += 1;
                sys::kill(mover, SIGUSR1);
            }
            end => break end == 0 && n == want,
        }
    };
    status_of(mover) == 0 && good && close(from) == 0
}

/// Step 8: a program forks, and forks again, while this one kills its whole
/// group from another CPU, a bit later in each round. A child that is just
/// being made must die too, or never start. Each child sleeps for good, and
/// holds the write end of the pipe `alive`; so that pipe ends once all are
/// dead.
fn group_signal(cpus: Cpus, round: u64) -> bool {
    let (Some((alive, hold)), Some((never, end))) = (pipe(), pipe()) else { return false };
    let leader = spawn(|| {
        close(end);
        let ready = sys::setpgid(0, 0) == 0 && pin(cpus[1]) && write(hold, b"r") == 1;
        for _ in 0..GROUP_CHILDREN {
            if !ready || sys::fork() == 0 {
                break;
            }
        }
        read(never, &mut [0]);
        1
    });
    let started = leader > 0 && close(hold) == 0 && close(never) == 0 && read_whole(alive, &mut [0]);
    sys::spin_ms(round);
    let killed = started && sys::kill(-leader, SIGKILL) == 0 && status_of(leader) == SIGKILL;
    // Only the end of the pipe can come now.
    let dead = sys::ppoll(&mut [PollFd::new(alive as i32, POLLIN)], Some(LIMIT_MS)) == 1;
    // A child that has survived wakes up here, and ends.
    killed && dead && close(end) == 0 && close(alive) == 0
}

extern "C" fn note_sender(_: i32, info: u64, _: u64) {
    SENDER.store(sys::peek_i32(info + SI_PID), Relaxed);
}

/// Step 9: as step 8, but the program that forks blocks the signal, as musl's
/// `fork` does. The child must get it once it lets signals in. A signal that
/// came while the child was being made does not say who sent it, as in Linux; so
/// the child can tell it from one that came later. This program tries until it
/// has seen such a child.
fn blocked_signal(cpus: Cpus) -> bool {
    let start = read_cntvct();
    while pin(cpus[0]) && sys::ms_since(start) < LIMIT_MS {
        match signal_during_fork(cpus) {
            Some(true) => return true,
            // It came too early or too late.
            Some(false) => {}
            None => return false,
        }
    }
    false
}

/// One try: whether the signal came during the `fork`. `None` if anything else
/// is wrong.
fn signal_during_fork(cpus: Cpus) -> Option<bool> {
    const TERM: u64 = 1 << (SIGTERM - 1);
    let ((answers, tell), (never, end)) = (pipe()?, pipe()?);
    let leader = spawn(|| {
        close(end);
        let at = sys::mmap(0, COPIED, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, 0);
        let handled = sys::sigaction(SIGTERM, sys::handler(note_sender), SA_SIGINFO, 0) == 0;
        let ready = at > 0 && handled && sys::setpgid(0, 0) == 0 && pin(cpus[1]);
        if !ready || sys::sigprocmask(SIG_BLOCK, TERM) != 0 {
            return 1;
        }
        sys::fill(at as u64, COPIED, PAGE, 1);
        write(tell, b"r");
        let child = spawn(|| {
            // If the signal waits already, the handler runs before this returns.
            let open = sys::sigprocmask(SIG_UNBLOCK, TERM) == 0;
            let during = SENDER.load(Relaxed) == 0;
            i32::from(!(open && write(tell, if during { b"d" } else { b"o" }) == 1))
        });
        // The group is there until the signal is out.
        read(never, &mut [0]);
        i32::from(status_of(child) != 0)
    });
    let started = leader > 0 && close(tell) == 0 && close(never) == 0 && read_whole(answers, &mut [0]);
    let sent = started && sys::kill(-leader, SIGTERM) == 0;
    let mut answer = [0];
    let answered = sent && read_whole(answers, &mut answer);
    let ended = close(end) == 0 && status_of(leader) == 0 && close(answers) == 0;
    (answered && ended).then_some(answer == *b"d")
}

extern "C" fn arrive(_: i32, _: u64, _: u64) {
    ARRIVED.store(read_cntvct(), Relaxed);
    ARRIVED_ON.store(getcpu(), Relaxed);
}

/// Step 7: a signal from the first CPU ends the loop of a program that spins on
/// the second one, and makes no system call. Prints how long it took.
fn remote_signal(cpus: Cpus, usable: u64) -> Result<(), u8> {
    let ticks = signal_ticks(cpus).ok_or(7)?;
    check(sys::sched_setaffinity(usable) == 0, 7)?;
    let mut line = Line::new();
    line.push(b"smptest: a signal from CPU ").num(cpus[0]).push(b" to a busy CPU ").num(cpus[1]);
    line.push(b" OK, after ").num(ticks).push(b" ticks at ").num(sys::read_cntfrq()).push(b" Hz\n");
    sys::report(line.bytes());
    Ok(())
}

/// How many ticks of the counter it takes from `kill` until the handler runs in
/// a program that is busy on another CPU. This program stays on the first one.
fn signal_ticks(cpus: Cpus) -> Option<u64> {
    let (from, to) = pipe()?;
    let receiver = spawn(|| {
        let ready = sys::sigaction(SIGUSR1, sys::handler(arrive), 0, 0) == 0 && pin(cpus[1]);
        let told = write(to, if ready { b"r" } else { b"f" }) == 1;
        let start = read_cntvct();
        while ready && ARRIVED.load(Relaxed) == 0 && sys::ms_since(start) < LIMIT_MS {
            core::hint::spin_loop();
        }
        let on = ARRIVED_ON.load(Relaxed) == cpus[1] as i64;
        i32::from(!(told && on && write(to, &ARRIVED.load(Relaxed).to_le_bytes()) == 8))
    });
    let (mut ready, mut arrived) = ([0; 1], [0; 8]);
    let runs = receiver > 0 && close(to) == 0 && pin(cpus[0]) && read_whole(from, &mut ready) && ready == *b"r";
    let sent = read_cntvct();
    let came = runs && sys::kill(receiver, SIGUSR1) == 0 && read_whole(from, &mut arrived);
    let good = came && status_of(receiver) == 0 && close(from) == 0;
    u64::from_le_bytes(arrived).checked_sub(sent).filter(|_| good)
}

/// How often each letter comes in some text, and all other bytes together.
type Letters = [u32; 27];

fn add_letters(letters: &mut Letters, text: &[u8]) {
    for &b in text {
        letters[usize::from(b.wrapping_sub(b'a')).min(26)] += 1;
    }
}

/// `/etc/message`, open for reading.
fn open_message() -> Option<u32> {
    u32::try_from(sys::openat(AT_FDCWD, b"/etc/message\0", O_RDONLY, 0)).ok()
}

/// Step 10: two programs send the same open file, 100 bytes at a time, each one
/// into a pipe of its own. What they send must be the file, each byte once.
fn shared_sendfile(cpus: Cpus) -> bool {
    let Some(file) = open_message() else { return false };
    let mut all = [0; 27];
    for i in 0..MESSAGE_LEN {
        add_letters(&mut all, &[message_byte(i)]);
    }
    let good = rounds(|| {
        let (results, tell) = pipe()?;
        let sender = |_: usize| {
            let Some((from, to)) = pipe() else { return false };
            let mut letters = [0; 27];
            let mut buf = [0u8; 100];
            loop {
                let n = sendfile(to, file, None, buf.len());
                if n == 0 {
                    break;
                }
                let Some(sent) = usize::try_from(n).ok().and_then(|n| buf.get_mut(..n)) else { return false };
                if !read_whole(from, sent) {
                    return false;
                }
                add_letters(&mut letters, sent);
            }
            let bytes = letters.map(u32::to_le_bytes);
            write(tell, bytes.as_flattened()) == 4 * 27
        };
        let mut sent = [[0u8; 4 * 27]; 2];
        let good = lseek(file, 0, SEEK_SET) == 0
            && together(cpus, sender, || {
                close(tell) == 0 && sent.iter_mut().all(|letters| read_whole(results, letters))
            });
        let [a, b] = sent.map(|bytes| -> Letters {
            core::array::from_fn(|i| u32::from_le_bytes(bytes.as_chunks::<4>().0[i]))
        });
        let whole = (0..27).all(|i| a[i] + b[i] == all[i]);
        let both = a != [0; 27] && b != [0; 27];
        (good && whole && close(results) == 0).then_some(both)
    });
    good && close(file) == 0
}

/// Whether something comes from `fd` within `ms` milliseconds.
fn comes(fd: u32, ms: u64) -> bool {
    sys::ppoll(&mut [PollFd::new(fd as i32, POLLIN)], Some(ms)) == 1
}

/// Step 11: a program sends the first `len` bytes of a file into a full pipe, and
/// waits. Meanwhile this program can use the open file that they share: its
/// position says what has gone in. As soon as the next chunk has room, the
/// other one goes on, and in the end it has sent all.
fn sendfile_waits(cpus: Cpus, len: usize) -> bool {
    let (Some(file), Some((from, to)), Some((done, tell))) = (open_message(), pipe(), pipe()) else { return false };
    // Of a long text, two chunks fill the pipe. For a short one it is full
    // before.
    let filled = if len < 4096 { PIPE_SIZE } else { 0 };
    let sent = PIPE_SIZE - filled;
    if filled > 0 && write(to, &[b'-'; PIPE_SIZE]) != PIPE_SIZE as i64 {
        return false;
    }
    let sender = spawn(|| {
        close(from);
        let whole = pin(cpus[1]) && sendfile(to, file, None, len) == len as i64;
        i32::from(!(whole && write(tell, b"d") == 1))
    });
    let start = read_cntvct();
    let mut good = sender > 0 && close(to) == 0 && close(tell) == 0 && pin(cpus[0]);
    while good && lseek(file, 0, SEEK_CUR) != sent as i64 {
        good = sys::ms_since(start) < sys::patience(LIMIT_MS);
    }
    // By now it waits, most likely. The answer is still the same.
    good = good && !comes(done, 20) && lseek(file, 0, SEEK_CUR) == sent as i64;

    let mut buf = [0u8; PIPE_SIZE];
    if filled > 0 {
        // One byte less than it needs, and then that one.
        good = good && read_whole(from, &mut buf[..len - 1]) && !comes(done, 20) && read_whole(from, &mut buf[..1]);
        good = good && comes(done, sys::patience(LIMIT_MS)) && read_whole(from, &mut buf[..filled - len]);
    }
    let mut text = [0u8; MESSAGE_LEN];
    good = good && read_whole(from, &mut text[..len]) && read(from, &mut buf) == 0;
    good = good && text[..len].iter().enumerate().all(|(i, &b)| b == message_byte(i));
    good = good && comes(done, sys::patience(LIMIT_MS)) && lseek(file, 0, SEEK_CUR) == len as i64;
    // Closed first: so a sender that still waits ends.
    let closed = [from, done, file].into_iter().all(|fd| close(fd) == 0);
    closed && status_of(sender) == 0 && good
}

// `measure`.

/// Prints how long some things take. `None` if one of them fails. The kernel
/// with the feature `measure` adds its own numbers at the power-off.
fn measure() -> Option<()> {
    let all = |ok: bool| ok.then_some(());
    all(sys::sched_setaffinity(u64::MAX) == 0)?;
    let usable = sys::sched_getaffinity();
    let first = u64::from(usable.trailing_zeros());
    let one = [first, first];
    round_trips::<TIMES>(b"a round trip on one CPU", one)?;
    beside_busy_programs(one, || round_trips::<FEW_TIMES>(b"the same, and the CPU is busy", one))?;
    first_reads(first)?;
    if usable.count_ones() < 2 {
        write(1, b"smptest: there is only one CPU, so the rest is skipped\n");
        return Some(());
    }
    let two = [first, u64::from((usable & (usable - 1)).trailing_zeros())];
    round_trips::<TIMES>(b"a round trip between two CPUs", two)?;
    beside_busy_programs(two, || round_trips::<FEW_TIMES>(b"the same, and both CPUs are busy", two))?;
    let mut ticks = [0; FEW_TIMES];
    for t in &mut ticks {
        *t = signal_ticks(two)?;
    }
    print_times(b"a signal to a busy CPU", &mut ticks);
    Some(())
}

/// Prints the median, the 95th percentile and the maximum of `ticks`.
fn print_times(what: &[u8], ticks: &mut [u64]) {
    ticks.sort_unstable();
    let n = ticks.len();
    let ns = |i: usize| ticks[i] * 1_000_000_000 / sys::read_cntfrq();
    let mut line = Line::new();
    line.push(b"smptest: ").push(what).push(b": ").num(n as u64).push(b" times, median ").num(ns(n / 2));
    line.push(b" ns, 95% ").num(ns(n * 95 / 100)).push(b" ns, max ").num(ns(n - 1)).push(b" ns\n").print();
}

/// A byte goes to a program on `cpus[1]` and comes back, `N` times: two
/// wake-ups each. This program is on `cpus[0]`.
fn round_trips<const N: usize>(what: &[u8], cpus: Cpus) -> Option<()> {
    let ((there, send), (back, answer)) = (pipe()?, pipe()?);
    let partner = spawn(|| {
        // So `there` ends if the other program does.
        close(send);
        let pinned = pin(cpus[1]);
        while pinned && read(there, &mut [0]) == 1 && write(answer, b"b") == 1 {}
        i32::from(!pinned)
    });
    let mut good = partner > 0 && close(there) == 0 && close(answer) == 0 && pin(cpus[0]);
    let mut ticks = [0; N];
    let mut trip = || {
        let start = read_cntvct();
        good = good && write(send, b"a") == 1 && read(back, &mut [0]) == 1;
        read_cntvct() - start
    };
    // The first one waits until the partner is ready.
    trip();
    ticks.fill_with(trip);
    print_times(what, &mut ticks);
    let ended = close(send) == 0 && close(back) == 0 && status_of(partner) == 0;
    (good && ended).then_some(())
}

/// Runs `f` while another program is always busy on each of `cpus`.
fn beside_busy_programs(cpus: Cpus, f: impl FnOnce() -> Option<()>) -> Option<()> {
    let busy = |cpu: u64| {
        spawn(|| {
            while pin(cpu) {
                sys::spin_ms(BUSY_MS);
            }
            1
        })
    };
    let others = if cpus[0] == cpus[1] { [busy(cpus[0]), 0] } else { cpus.map(busy) };
    let done = f();
    let mut stopped = true;
    for pid in others.into_iter().filter(|&pid| pid != 0) {
        stopped &= pid > 0 && sys::kill(pid, SIGKILL) == 0 && status_of(pid) == SIGKILL;
    }
    done.filter(|()| stopped)
}

/// How long it takes to read one byte in each of [`PAGES`] pages: right after
/// another program had the CPU, so that the TLB is empty, and once more. The
/// difference is what ASIDs could save, beside the flush itself.
fn first_reads(cpu: u64) -> Option<()> {
    let at = sys::mmap(0, PAGES * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, 0);
    if at <= 0 || !pin(cpu) {
        return None;
    }
    let other = spawn(|| {
        loop {
            sys::sched_yield();
        }
    });
    let mut good = other > 0;
    let mut read_all = || {
        let start = read_cntvct();
        good &= sys::filled(at as u64, PAGES * PAGE, PAGE, 0);
        read_cntvct() - start
    };
    // The first time maps the pages.
    read_all();
    let (mut after, mut again) = ([0; TIMES], [0; TIMES]);
    for (after, again) in after.iter_mut().zip(&mut again) {
        sys::sched_yield();
        *after = read_all();
        *again = read_all();
    }
    print_times(b"64 pages after a switch", &mut after);
    print_times(b"64 pages once more", &mut again);
    good &= sys::kill(other, SIGKILL) == 0 && status_of(other) == SIGKILL;
    (good && sys::munmap(at as u64, PAGES * PAGE) == 0).then_some(())
}
