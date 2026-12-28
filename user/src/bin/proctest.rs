// SPDX-License-Identifier: GPL-2.0-only
//! What the kernel tells about itself and about the programs (M7 leftovers
//! plan, Tasks 8 and 10): `sysinfo`, and the files in `/proc`.
//! Each step prints `proctest: <what> OK`, or `proctest: FAIL step N` and
//! returns N. With `argv[1] == "quiet"` it prints only failures; with `load` it
//! says on fd 2 what works, for `loadtest`.
//!
//! With `hidden` it runs as PID 1 in the scenario `proc-hidden`, whose kernel
//! hides PID 1 from every program with the `umask` 707. It prints one line and
//! powers the machine off. With `args` it is the child of step 6. Linux
//! counterpart: none (`tools/testing/selftests/proc` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{
    AT_FDCWD, AT_REMOVEDIR, EACCES, EAGAIN, EEXIST, EFAULT, EINVAL, EISDIR, ENOENT, ESRCH, Line, O_CREAT, O_EXCL,
    O_NONBLOCK, O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY, SEEK_CUR, SEEK_END, SEEK_SET, SIGCONT, SIGKILL, SIGSTOP, WUNTRACED,
    close, getpid, kill, patience, stopped_by,
};

const MIB: u64 = 1 << 20;
/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// `CLOCK_MONOTONIC` and `CLOCK_PROCESS_CPUTIME_ID` (`time.h:50-51`).
const MONOTONIC: i32 = 1;
const PROCESS_CPU: i32 = 2;

const NS_PER_SEC: u64 = 1_000_000_000;
const NS_PER_MS: u64 = 1_000_000;
/// The times in `/proc` are in 1/100 s.
const UNIT_NS: u64 = 10 * NS_PER_MS;

/// The types of an entry in a list (`DT_DIR` and `DT_REG`).
const DIR: u8 = 4;
const REG: u8 = 8;

/// Room for the longest text: 4,096 bytes in `cmdline`, and some more to see that
/// it ends there.
const ROOM: usize = 4200;
/// `cmdline` keeps so many bytes, and step 6 gives more.
const CMDLINE_MAX: usize = 4096;
const LONG: usize = 5000;

fn ok(what: &[u8]) {
    sys::report_ok(b"proctest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    match args.arg(1) {
        Some(b"args") => return i32::from(!long_arguments(args)),
        Some(b"hidden") => return hidden(),
        mode => sys::set_mode(mode),
    }
    match run(args) {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"proctest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run(args: &sys::Args) -> Result<(), u8> {
    check(sysinfo().is_some() && sys::sysinfo_raw(UNMAPPED) == -EFAULT, 1)?;
    ok(b"sysinfo");
    check(lists().is_some() && modes() && read_only(), 2)?;
    ok(b"the list of /proc, and nobody can change it");
    check(own_stat().is_some() && with_sleeper(states), 3)?;
    ok(b"the times of a program, and the states R, S, T and Z");
    check(others_come_and_go().is_some(), 4)?;
    ok(b"every file, while processes come and go");
    check(open_files_of_the_dead().is_some(), 5)?;
    ok(b"an open file belongs to its process");
    check(own_arguments(args) && runs_with_long_arguments(), 6)?;
    ok(b"the arguments");
    check(every_file(no_address), 7)?;
    ok(b"no kernel address");
    check(with_sleeper(in_pieces) && keeps_its_text().is_some() && working_directory(), 8)?;
    ok(b"small pieces, and the working directory");
    Ok(())
}

/// The seconds since the boot.
fn uptime() -> Option<u64> {
    sys::clock_gettime(MONOTONIC).ok().and_then(|[sec, _]| u64::try_from(sec).ok())
}

/// Step 1: `struct sysinfo` holds sensible numbers, and 0 wherever we have
/// nothing to tell. The buffer is full of other bytes before the call.
fn sysinfo() -> Option<()> {
    let mut b = [0xaa; 112];
    let before = uptime()?;
    if sys::sysinfo(&mut b) != 0 {
        return None;
    }
    let after = uptime()?;
    let word = |at: usize| u64::from_le_bytes(b.as_chunks::<8>().0[at / 8]);
    let (total, free) = (word(32), word(40));
    // Rounded up.
    let time = (before..=after + 1).contains(&word(0));
    // Nobody has more than 100 programs here.
    let loads = [8, 16, 24].iter().all(|&at| word(at) < 100 << 16);
    let memory = (400 * MIB..=512 * MIB).contains(&total) && free > 0 && free < total;
    let procs = u16::from_le_bytes([b[80], b[81]]);
    let unit = b[104..108] == [1, 0, 0, 0];
    // Shared memory, buffers and swap; padding and high memory; the end.
    let zeros = [48..80, 82..104, 108..112].into_iter().all(|range| b[range].iter().all(|&byte| byte == 0));
    (time && loads && memory && procs >= 1 && unit && zeros).then_some(())
}

// Reading `/proc`.

/// Opens `path`, which ends in a NUL, to read it: the fd, or a negative errno.
fn open(path: &[u8]) -> Result<u32, i64> {
    let fd = sys::openat(AT_FDCWD, path, O_RDONLY, 0);
    u32::try_from(fd).map_err(|_| fd)
}

/// `/proc/PID` with `name` after it, and a NUL.
fn path_of(pid: i64, name: &[u8]) -> Line {
    let mut path = Line::new();
    path.push(b"/proc/").num(pid as u64).push(name).push(b"\0");
    path
}

/// The text of a file, as far as there is room.
struct Text {
    buf: [u8; ROOM],
    len: usize,
}

impl Text {
    /// All that `fd` gives from its position on, in reads of at most `piece`
    /// bytes.
    fn from_fd(fd: u32, piece: usize) -> Result<Text, i64> {
        let mut text = Text { buf: [0; ROOM], len: 0 };
        loop {
            let end = ROOM.min(text.len + piece);
            match sys::read(fd, &mut text.buf[text.len..end]) {
                0 => return Ok(text),
                n if n > 0 => text.len += n as usize,
                e => return Err(e),
            }
        }
    }

    /// All of the file `path`.
    fn of(path: &[u8]) -> Result<Text, i64> {
        let fd = open(path)?;
        let text = Text::from_fd(fd, ROOM);
        close(fd);
        text
    }

    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// `/proc/PID/stat` and `/proc/PID/cmdline`.
fn stat_of(pid: i64) -> Result<Text, i64> {
    Text::of(path_of(pid, b"/stat").bytes())
}

fn cmdline_of(pid: i64) -> Result<Text, i64> {
    Text::of(path_of(pid, b"/cmdline").bytes())
}

/// The fields of a `/proc/PID/stat` from number 3 on: all that comes after the
/// last `)`, because the name may hold anything.
fn fields(stat: &[u8]) -> Option<&[u8]> {
    let end = stat.iter().rposition(|&b| b == b')')?;
    stat.get(end + 2..)?.strip_suffix(b"\n")
}

/// Field `n`, from 3 on.
fn field(stat: &[u8], n: usize) -> Option<&[u8]> {
    fields(stat)?.split(|&b| b == b' ').nth(n - 3)
}

/// Whether it has all 52 fields.
fn is_whole(stat: &[u8]) -> bool {
    fields(stat).is_some_and(|fields| fields.split(|&b| b == b' ').count() == 50)
}

/// Calls `f` for each entry of the open directory `fd`, from its position on.
/// False if a call fails, if a record is not well-formed, or once `f` gives
/// false.
fn each_entry(fd: u32, mut f: impl FnMut(&sys::Entry<'_>) -> bool) -> bool {
    let mut buf = [0u8; 200];
    loop {
        let n = sys::getdents64(fd, &mut buf);
        if n <= 0 {
            return n == 0;
        }
        let mut rest = &buf[..n as usize];
        while !rest.is_empty() {
            let Some((entry, after)) = sys::split_entry(rest) else { return false };
            rest = after;
            if !f(&entry) {
                return false;
            }
        }
    }
}

/// Reads the list of the open `/proc` from its start: the files, and then the
/// processes with rising numbers. Whether each of `pids` is in it; `None` if the
/// list is wrong.
fn listed(proc: u32, pids: [i64; 2]) -> Option<[bool; 2]> {
    const FRONT: [&[u8]; 5] = [b".", b"..", b"stat", b"meminfo", b"loadavg"];
    if sys::lseek(proc, 0, SEEK_SET) != 0 {
        return None;
    }
    let (mut place, mut last, mut found) = (0, 0, [false; 2]);
    let good = each_entry(proc, |entry| {
        let named = match FRONT.get(place) {
            Some(&name) => entry.name == name && entry.kind == if place < 2 { DIR } else { REG },
            None => sys::number(entry.name).is_some_and(|pid| {
                let rising = pid > last;
                last = pid;
                for (found, &wanted) in found.iter_mut().zip(&pids) {
                    *found |= pid == wanted as u64;
                }
                rising && entry.kind == DIR
            }),
        };
        place += 1;
        named
    });
    (good && place > FRONT.len()).then_some(found)
}

/// Reads all files that `/proc` has now, and gives each text to `good`, with the
/// file's name: the whole path, or for a process only the end. False if a text is
/// not good, or for an error that the end of a process does not explain.
fn every_file(good: impl Fn(&[u8], &[u8]) -> bool) -> bool {
    for path in [&b"/proc/stat\0"[..], b"/proc/meminfo\0", b"/proc/loadavg\0"] {
        if !Text::of(path).is_ok_and(|text| good(path, text.bytes())) {
            return false;
        }
    }
    let Ok(proc) = open(b"/proc\0") else { return false };
    let all_good = each_entry(proc, |entry| {
        let Some(pid) = sys::number(entry.name) else { return true };
        [&b"/stat"[..], b"/cmdline"].into_iter().all(|name| match Text::of(path_of(pid as i64, name).bytes()) {
            Ok(text) => good(name, text.bytes()),
            Err(e) => e == -ENOENT || e == -ESRCH,
        })
    });
    close(proc);
    all_good
}

// Children.

/// Forks a child that runs `child` and exits with what it returns. The
/// parent gets its PID, or a negative errno.
fn spawn(child: impl FnOnce() -> i32) -> i64 {
    match sys::fork() {
        0 => sys::exit(child()),
        pid => pid,
    }
}

/// Waits for the end of child `pid`; its wait status, or -1.
fn status_of(pid: i64) -> i32 {
    let mut status = -1;
    if pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid { status } else { -1 }
}

/// A child that sleeps until somebody kills it, but not for ever.
fn sleeper() -> i64 {
    spawn(|| {
        sys::nanosleep(100, 0, &mut [0; 2]);
        1
    })
}

/// Runs `f` with a child that sleeps, and ends the child, unless `f` has.
fn with_sleeper(f: impl FnOnce(i64) -> Option<()>) -> bool {
    let child = sleeper();
    if child <= 0 {
        return false;
    }
    let good = f(child).is_some();
    if kill(child as i32, SIGKILL) == 0 {
        status_of(child);
    }
    good
}

/// Whether process `pid` is in `state` now.
fn is_in(pid: i64, state: &[u8]) -> bool {
    stat_of(pid).is_ok_and(|stat| field(stat.bytes(), 3) == Some(state))
}

/// Whether process `pid` gets into `state` soon.
fn gets_into(pid: i64, state: &[u8]) -> bool {
    let start = sys::read_cntvct();
    while !is_in(pid, state) {
        if sys::ms_since(start) > patience(5_000) {
            return false;
        }
        sys::nanosleep(0, 2 * NS_PER_MS as i64, &mut [0; 2]);
    }
    true
}

/// A pipe, as its read end and its write end. Nobody waits for it.
fn pipe() -> Option<(u32, u32)> {
    let mut fds = [0; 2];
    (sys::pipe2(&mut fds, O_NONBLOCK) == 0).then_some((fds[0] as u32, fds[1] as u32))
}

// The steps.

/// Step 2: the list of `/proc`, twice, and that of a process.
fn lists() -> Option<()> {
    let me = getpid();
    let proc = open(b"/proc\0").ok()?;
    let good = (0..2).all(|_| listed(proc, [1, me]) == Some([true; 2]));
    // A position far behind the last PID, and one that is too large for any PID.
    let end = [i64::from(u32::MAX), i64::MAX].into_iter().all(|at| {
        sys::lseek(proc, at, SEEK_SET) == at && sys::getdents64(proc, &mut [0; 100]) == 0
    });
    close(proc);

    const NAMES: [&[u8]; 4] = [b".", b"..", b"stat", b"cmdline"];
    let own = open(path_of(me, b"").bytes()).ok()?;
    let mut names = NAMES.iter();
    let own_good = each_entry(own, |entry| names.next().is_some_and(|&name| entry.name == name));
    close(own);
    (good && end && own_good && names.next().is_none()).then_some(())
}

/// Step 2: types, rights and sizes. Each lookup finds the same file.
fn modes() -> bool {
    let files: [(&[u8], u32, u32); 6] = [
        (b"/proc\0", 0o040_555, 1),
        (b"/proc/stat\0", 0o100_444, 1),
        (b"/proc/loadavg\0", 0o100_444, 1),
        (b"/proc/1\0", 0o040_555, 2),
        (b"/proc/1/stat\0", 0o100_444, 1),
        (b"/proc/1/cmdline\0", 0o100_444, 1),
    ];
    let mut last = 0;
    files.into_iter().all(|(path, mode, nlink)| {
        let Ok(stat) = sys::fstatat(AT_FDCWD, path, 0) else { return false };
        // The numbers rise in this order, so no two files have the same one.
        let new = stat.ino > last;
        last = stat.ino;
        let same = sys::fstatat(AT_FDCWD, path, 0) == Ok(stat);
        new && same && (stat.mode, stat.nlink, stat.size) == (mode, nlink, 0)
    })
}

/// Step 2: nobody writes, makes or removes anything, and other names lead
/// nowhere.
fn read_only() -> bool {
    let opened = |path: &[u8], flags| sys::openat(AT_FDCWD, path, flags, 0o666);
    let written = opened(b"/proc/stat\0", O_WRONLY) == -EACCES
        && opened(b"/proc/1/stat\0", O_RDWR) == -EACCES
        && opened(b"/proc/loadavg\0", O_RDONLY | O_TRUNC) == -EACCES
        && opened(b"/proc/1\0", O_WRONLY) == -EISDIR;
    let made = opened(b"/proc/new\0", O_RDWR | O_CREAT) == -EACCES
        && opened(b"/proc/1/new\0", O_RDWR | O_CREAT) == -EACCES
        && opened(b"/proc/stat\0", O_RDONLY | O_CREAT | O_EXCL) == -EEXIST
        && sys::mkdirat(AT_FDCWD, b"/proc/new\0", 0o777) == -EACCES
        && sys::mkdirat(AT_FDCWD, b"/proc/1\0", 0o777) == -EEXIST;
    let removed = sys::unlinkat(AT_FDCWD, b"/proc/1/stat\0", 0) == -EACCES
        && sys::unlinkat(AT_FDCWD, b"/proc/1\0", AT_REMOVEDIR) == -EACCES
        && sys::unlinkat(AT_FDCWD, b"/proc\0", AT_REMOVEDIR) == -EACCES
        && sys::unlinkat(AT_FDCWD, b"/proc/nope\0", 0) == -ENOENT;
    let nowhere: [&[u8]; 5] = [b"/proc/0\0", b"/proc/01\0", b"/proc/999999\0", b"/proc/1/nope\0", b"/proc/nope\0"];
    written && made && removed && nowhere.into_iter().all(|path| open(path) == Err(-ENOENT))
}

/// What `clock` shows, in nanoseconds.
fn now(clock: i32) -> Option<u64> {
    let [sec, nsec] = sys::clock_gettime(clock).ok()?;
    Some(u64::try_from(sec).ok()? * NS_PER_SEC + u64::try_from(nsec).ok()?)
}

/// The CPU time in a `/proc/PID/stat`, in nanoseconds. Each of its two parts has
/// lost less than [`UNIT_NS`].
fn time_in(stat: &[u8]) -> Option<u64> {
    let part = |n| field(stat, n).and_then(sys::number);
    Some((part(14)? + part(15)?) * UNIT_NS)
}

/// Step 3: what `/proc` tells about this program itself. The time is the one that
/// clock 2 shows, however busy the machine is.
fn own_stat() -> Option<()> {
    let start = sys::read_cntvct();
    let before = loop {
        let used = now(PROCESS_CPU)?;
        if used >= 300 * NS_PER_MS {
            break used;
        }
        if sys::ms_since(start) > patience(10_000) {
            return None;
        }
    };
    let me = getpid();
    let text = stat_of(me).ok()?;
    let after = now(PROCESS_CPU)?;
    let stat = text.bytes();
    let used = time_in(stat)?;
    let time = used <= after && used + 2 * UNIT_NS >= before;

    let number = |n| field(stat, n).and_then(sys::number);
    let mut head = Line::new();
    head.num(me as u64).push(b" (proctest) R ");
    let ids = [sys::getppid(), sys::getpgid(0), sys::getsid(0)].map(|id| u64::try_from(id).ok());
    let family = [number(4), number(5), number(6)] == ids;
    // Its memory in bytes and in pages, and its CPU.
    let (size, pages, cpu) = (number(23)?, number(24)?, number(39)?);
    let memory = pages > 0 && pages * 4096 <= size;
    (is_whole(stat) && stat.starts_with(head.bytes()) && time && family && memory && cpu < 8).then_some(())
}

/// Step 3: the states of a child, which starts now. A zombie has no memory and no
/// arguments any more.
fn states(child: i64) -> Option<()> {
    let sleeps = gets_into(child, b"S");
    let text = stat_of(child).ok()?;
    let stat = text.bytes();
    let started = field(stat, 22).and_then(sys::number)?;
    let recent = now(MONOTONIC)? / UNIT_NS;
    let time = started <= recent && recent - started <= patience(6_000) * NS_PER_MS / UNIT_NS;
    let parent = field(stat, 4).and_then(sys::number) == u64::try_from(getpid()).ok();
    // A child has the arguments of its parent.
    let same = cmdline_of(child).ok()?.bytes() == cmdline_of(getpid()).ok()?.bytes();
    if !(sleeps && time && parent && same) {
        return None;
    }
    let mut status = -1;
    let stopped = kill(child as i32, SIGSTOP) == 0
        && sys::wait4(child as i32, &mut status, WUNTRACED) == child
        && status == stopped_by(SIGSTOP)
        && is_in(child, b"T");
    let continued = kill(child as i32, SIGCONT) == 0 && gets_into(child, b"S");
    let ended = kill(child as i32, SIGKILL) == 0 && gets_into(child, b"Z");
    let text = stat_of(child).ok()?;
    let nothing = [23, 24].iter().all(|&n| field(text.bytes(), n).and_then(sys::number) == Some(0));
    let empty = cmdline_of(child).is_ok_and(|args| args.len == 0);
    let gone = status_of(child) == SIGKILL && stat_of(child).err() == Some(-ENOENT);
    (stopped && continued && ended && nothing && empty && gone).then_some(())
}

/// Step 4: lists and texts are right while two children start and end processes
/// all the time.
fn others_come_and_go() -> Option<()> {
    // With several CPUs, processes come and go in the middle of a round, so many
    // rounds are worth it. With one CPU they do so only at a tick, and a round
    // takes 0.1 s. The leak self-test runs this six times, and `loadtest` ten
    // times, with many more processes.
    let several = sys::sched_getaffinity().count_ones() > 1;
    let rounds = match (sys::loud(), sys::under_load()) {
        (true, _) if several => 200,
        (true, _) => 50,
        (_, true) => 10,
        _ => 5,
    };
    let (from, to) = pipe()?;
    let children = [(); 2].map(|()| {
        spawn(|| {
            close(to);
            // Until the parent has closed its end.
            while sys::read(from, &mut [0; 1]) == -EAGAIN {
                // Without memory for a new process it only tries again.
                status_of(spawn(|| 0));
            }
            0
        })
    });
    let form = |name: &[u8], text: &[u8]| match name {
        b"/stat" => is_whole(text),
        b"/cmdline" => true,
        _ => !text.is_empty(),
    };
    let me = getpid();
    let proc = open(b"/proc\0").ok()?;
    let good = (0..rounds).all(|_| listed(proc, [1, me]) == Some([true; 2]) && every_file(form));
    close(proc);
    close(from);
    close(to);
    // Each of them, also after an error.
    let ended = children.map(status_of) == [0; 2];
    (good && ended).then_some(())
}

/// Step 5: what is open when a process ends tells nothing about it afterwards,
/// though the text had been made already.
fn open_files_of_the_dead() -> Option<()> {
    let child = sleeper();
    let files = [b"/stat".as_slice(), b"/cmdline"].map(|name| open(path_of(child, name).bytes()));
    let dir = open(path_of(child, b"").bytes()).ok()?;
    let null = u32::try_from(sys::openat(AT_FDCWD, b"/dev/null\0", O_WRONLY, 0)).ok()?;
    let mut good = child > 0 && sys::chdir(path_of(child, b"").bytes()) == 0;
    for file in files {
        good &= sys::read(file.ok()?, &mut [0; 1]) == 1;
    }
    kill(child as i32, SIGKILL);
    good &= status_of(child) == SIGKILL;
    for fd in files.into_iter().flatten() {
        let mut byte = [0xaa; 1];
        good &= sys::read(fd, &mut byte) == -ESRCH;
        good &= sys::lseek(fd, 0, SEEK_CUR) == 1 && sys::lseek(fd, 0, SEEK_SET) == 0;
        good &= sys::read(fd, &mut byte) == -ESRCH && byte == [0xaa];
        good &= sys::sendfile(null, fd, None, 10) == -ESRCH && sys::sendfile(null, fd, Some(&mut 0), 10) == -ESRCH;
        close(fd);
    }
    good &= sys::getdents64(dir, &mut [0; 100]) == -ENOENT;
    good &= sys::openat(dir as i32, b"stat\0", O_RDONLY, 0) == -ENOENT;
    close(dir);
    close(null);
    // It is still in the directory.
    good &= sys::getcwd(&mut [0; 100]) == -ENOENT && open(b"stat\0") == Err(-ENOENT);
    good &= sys::chdir(b"..\0") == 0 && is_working_directory(b"/proc\0");
    (sys::chdir(b"/\0") == 0 && good).then_some(())
}

/// Step 6: `cmdline` holds the arguments of this program, each with its NUL.
fn own_arguments(args: &sys::Args) -> bool {
    let Ok(text) = cmdline_of(getpid()) else { return false };
    let mut rest = text.bytes();
    for arg in (0..args.argc()).filter_map(|i| args.arg(i)) {
        let Some(after) = rest.strip_prefix(arg).and_then(|rest| rest.strip_prefix(b"\0")) else { return false };
        rest = after;
    }
    rest.is_empty()
}

/// Byte `i` of the long argument.
fn letter(i: usize) -> u8 {
    b'a' + (i % 26) as u8
}

/// Step 6: starts this program again, with an argument that is too long for
/// `cmdline`.
fn runs_with_long_arguments() -> bool {
    let mut long = [0; LONG + 1];
    for (i, byte) in long[..LONG].iter_mut().enumerate() {
        *byte = letter(i);
    }
    let argv = [c"proctest".as_ptr() as u64, c"args".as_ptr() as u64, long.as_ptr() as u64, 0];
    let child = spawn(|| {
        sys::execve(c"/proctest".as_ptr() as u64, argv.as_ptr() as u64, [0u64].as_ptr() as u64);
        1
    });
    status_of(child) == 0
}

/// The child of step 6: its text is cut, and stays the same when it writes over
/// its own argument.
fn long_arguments(args: &sys::Args) -> bool {
    let is_right = || {
        cmdline_of(getpid()).is_ok_and(|text| {
            let long = text.bytes().strip_prefix(b"proctest\0args\0");
            text.len == CMDLINE_MAX && long.is_some_and(|long| long.iter().enumerate().all(|(i, &b)| b == letter(i)))
        })
    };
    if !is_right() {
        return false;
    }
    args.overwrite(2, b'#');
    is_right()
}

/// Step 7: no number in the file `name` could be an address of the kernel. Only
/// field 25 of a `/proc/PID/stat` is that large: it is a limit, and we have none.
fn no_address(name: &[u8], text: &[u8]) -> bool {
    const LOWEST: u64 = 0xffff_0000_0000_0000;
    let small = |digits: &[u8]| sys::number(digits).is_none_or(|n| n < LOWEST);
    if name == b"/stat" {
        let Some(fields) = fields(text) else { return false };
        return fields.split(|&b| b == b' ').enumerate().all(|(i, field)| i + 3 == 25 || small(field));
    }
    text.split(|b| !b.is_ascii_digit()).all(small)
}

/// Step 8: reads of 7 bytes give the same text as one read. The child sleeps, so
/// its files stay the same.
fn in_pieces(child: i64) -> Option<()> {
    if !gets_into(child, b"S") {
        return None;
    }
    // It has the state a moment before it leaves its CPU.
    sys::nanosleep(0, 20 * NS_PER_MS as i64, &mut [0; 2]);
    for name in [&b"/stat"[..], b"/cmdline"] {
        let path = path_of(child, name);
        let whole = Text::of(path.bytes()).ok()?;
        let fd = open(path.bytes()).ok()?;
        let pieces = Text::from_fd(fd, 7);
        let no_end = sys::lseek(fd, 0, SEEK_END) == -EINVAL;
        close(fd);
        if whole.bytes() != pieces.ok()?.bytes() || whole.len == 0 || !no_end {
            return None;
        }
    }
    Some(())
}

/// Step 8: all pieces are from the text that the first read has made, though this
/// program has used more time by then.
fn keeps_its_text() -> Option<()> {
    let fd = open(path_of(getpid(), b"/stat").bytes()).ok()?;
    // One digit of the PID. The rest still has all fields from number 3 on.
    let first = sys::read(fd, &mut [0; 1]) == 1;
    let used = now(PROCESS_CPU)?;
    while now(PROCESS_CPU)? < used + 5 * UNIT_NS {}
    let rest = Text::from_fd(fd, ROOM);
    close(fd);
    let rest = rest.ok()?;
    (first && is_whole(rest.bytes()) && time_in(rest.bytes())? <= used).then_some(())
}

/// Whether this program is in the directory `path`, which ends in a NUL.
fn is_working_directory(path: &[u8]) -> bool {
    let mut buf = [0; 100];
    let n = sys::getcwd(&mut buf);
    n == path.len() as i64 && buf.starts_with(path)
}

/// Step 8: a program can go into the directory of a process.
fn working_directory() -> bool {
    let inside = sys::chdir(b"/proc/1\0") == 0
        && is_working_directory(b"/proc/1\0")
        && open(b"stat\0").is_ok_and(|fd| close(fd) == 0);
    let above = sys::chdir(b"..\0") == 0 && is_working_directory(b"/proc\0");
    let top = sys::chdir(b"..\0") == 0 && is_working_directory(b"/\0");
    inside && above && top
}

// The scenario `proc-hidden`.

/// The `umask` of who may not see PID 1 in this kernel, and the usual one.
const BLIND: u32 = 0o707;
const SEEING: u32 = 0o022;

/// As PID 1: starts the child that looks for it, prints the result, and powers
/// the machine off.
fn hidden() -> i32 {
    let status = status_of(spawn(|| match looks_for_init() {
        Ok(()) => 0,
        Err(step) => i32::from(step),
    }));
    let mut line = Line::new();
    match status {
        0 => line.push(b"proctest: PID 1 is hidden, open files too OK\n"),
        _ => line.push(b"proctest: FAIL hidden step ").int(i64::from(status >> 8)).push(b"\n"),
    };
    line.print();
    let e = sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
    Line::new().push(b"proctest: FAIL: reboot gave ").int(e).push(b"\n").print();
    1
}

/// In a child of PID 1: what it can see before and after it becomes blind.
fn looks_for_init() -> Result<(), u8> {
    let me = getpid();
    let paths: [&[u8]; 3] = [b"/proc/1/stat\0", b"/proc/1/stat\0", b"/proc/1/cmdline\0"];

    // 1. It sees PID 1, opens all there is, and reads, so the texts are made.
    let proc = open(b"/proc\0").map_err(|_| 1)?;
    let dir = open(b"/proc/1\0").map_err(|_| 1)?;
    let mut files = [0; 3];
    for (fd, path) in files.iter_mut().zip(paths) {
        *fd = open(path).map_err(|_| 1)?;
        check(sys::read(*fd, &mut [0; 5]) == 5, 1)?;
    }
    check(listed(proc, [1, me]) == Some([true; 2]) && sys::chdir(b"/proc/1\0") == 0, 1)?;

    // 2. From now on it does not, wherever it looks. It still sees itself.
    check(sys::umask(BLIND) == i64::from(SEEING), 2)?;
    check(listed(proc, [1, me]) == Some([false, true]), 2)?;
    for path in [&b"/proc/1\0"[..], b"/proc/1/stat\0", b"/proc/1/cmdline\0"] {
        check(open(path) == Err(-ENOENT) && sys::fstatat(AT_FDCWD, path, 0) == Err(-ENOENT), 2)?;
    }
    check(stat_of(me).is_ok_and(|stat| is_whole(stat.bytes())), 2)?;

    // 3. What it has open gives nothing, neither where it was nor at the start.
    let pipe = pipe().ok_or(3)?;
    for fd in files {
        check(sys::lseek(fd, 0, SEEK_CUR) == 5 && gives_nothing(fd, pipe), 3)?;
        check(sys::lseek(fd, 0, SEEK_SET) == 0 && gives_nothing(fd, pipe), 3)?;
    }
    check(sys::getdents64(dir, &mut [0; 100]) == -ENOENT, 3)?;
    check(sys::openat(dir as i32, b"stat\0", O_RDONLY, 0) == -ENOENT, 3)?;
    check(sys::getcwd(&mut [0; 100]) == -ENOENT && open(b"cmdline\0") == Err(-ENOENT), 3)?;

    // 4. It depends on who reads, and not on who has opened the file.
    let sees = || {
        let read = files.iter().all(|&fd| sys::lseek(fd, 0, SEEK_SET) == 0 && sys::read(fd, &mut [0; 5]) == 5);
        read && listed(proc, [1, me]) == Some([true; 2]) && is_working_directory(b"/proc/1\0")
    };
    let other = spawn(|| i32::from(!(sys::umask(SEEING) == i64::from(BLIND) && sees())));
    check(status_of(other) == 0 && !sees(), 4)?;
    check(sys::umask(SEEING) == i64::from(BLIND) && sees(), 4)
}

/// Whether every way to read `fd` gives `-ESRCH`, and not one byte comes.
fn gives_nothing(fd: u32, (from, to): (u32, u32)) -> bool {
    let mut buf = [0xaa; 16];
    let read = sys::read(fd, &mut buf) == -ESRCH;
    let readv = sys::readv(fd, &[sys::piece_mut(&mut buf)]) == -ESRCH;
    let sent = sys::sendfile(to, fd, None, 100) == -ESRCH && sys::sendfile(to, fd, Some(&mut 0), 100) == -ESRCH;
    read && readv && sent && buf == [0xaa; 16] && sys::read(from, &mut [0; 1]) == -EAGAIN
}
