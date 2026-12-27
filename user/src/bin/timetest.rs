// SPDX-License-Identifier: GPL-2.0-only
//! The clocks from user space (M7 leftovers plan, Tasks 1 and 6): the time of
//! day, the clock numbers and their errors, the CPU time, and that no time ever
//! goes back, on the way from CPU to CPU and in a message from one CPU to
//! another; then sleeps until a point in time, and sleeps with a stop in the
//! middle.
//! Each step prints `timetest: <what> OK`, or `timetest: FAIL step N` and
//! returns N. With `argv[1] == "quiet"` it prints only failures; with `load` it
//! says on fd 2 what works, for `loadtest`. With one CPU steps 3 and 4 stay
//! there. No step expects a share of the CPU, so they also hold beside busy
//! programs. Linux counterpart: none (`tools/testing/selftests/timers` has
//! similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{
    EFAULT, EINTR, EINVAL, EOPNOTSUPP, Line, SIGCONT, SIGKILL, SIGSTOP, WNOHANG, WUNTRACED, clock_nanosleep, close,
    getcpu, kill, patience, read, read_cntvct, stopped_by, write,
};

/// The clocks (`time.h:49-56`).
const REALTIME: i32 = 0;
const MONOTONIC: i32 = 1;
const PROCESS_CPU: i32 = 2;
/// For `clock_nanosleep`: until a point in time (`time.h:84`).
const TIMER_ABSTIME: i32 = 1;

/// 2026-01-02T03:04:05, the date at which the scenarios start (`RTC_BASE` in
/// `xtask/src/main.rs`). With `cargo xtask run` it is later.
const START: u64 = 1_767_323_045;
/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;

const NS_PER_SEC: u64 = 1_000_000_000;
const NS_PER_MS: u64 = 1_000_000;

/// Step 3: how often it reads the clock, and after how many times it moves.
const READS: u64 = 40_000;
const READS_PER_CPU: u64 = 100;
/// Step 4: how often the time goes there and back.
const ROUNDS: u64 = 2_000;
/// Steps 6 and 7: how long a child sleeps, and when its parent stops it, in
/// milliseconds. Under load all of it takes three times as long, because the
/// parent may be late.
const SLEEP_MS: u64 = 1_000;
const BEFORE_STOP_MS: u64 = 200;

fn ok(what: &[u8]) {
    sys::report_ok(b"timetest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"timetest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run() -> Result<(), u8> {
    check(time_of_day().is_some(), 1)?;
    ok(b"the time of day");
    check(clock_table() && bad_addresses(), 2)?;
    check(cpu_time().is_some(), 2)?;
    ok(b"clock numbers, errors and the CPU time");
    // Every CPU that there is.
    check(sys::sched_setaffinity(u64::MAX) == 0, 3)?;
    let usable = sys::sched_getaffinity();
    check(usable != 0 && moving(usable).is_some(), 3)?;
    ok(b"time does not go back on another CPU");
    check(two_processes(usable), 4)?;
    ok(b"time does not go back in a message");
    check(sleep_errors() && sleeps_until(REALTIME).is_some() && sleeps_until(MONOTONIC).is_some(), 5)?;
    check([(REALTIME, TIMER_ABSTIME), (MONOTONIC, TIMER_ABSTIME), (MONOTONIC, 0)].into_iter().all(never_ends), 5)?;
    check(sys::restart_syscall() == -EINTR, 5)?;
    ok(b"clock_nanosleep");
    check(sleeps_across(&[300]) && sleeps_across(&[150, 150]), 6)?;
    ok(b"a sleep ends on time after a stop");
    // Longer than the sleep: it ends right after the `SIGCONT`.
    let after = stop_a_child(&[1_500], |ready| sleep_a_while(ready).is_some_and(|(_, result, _)| result == 0));
    check(after.is_some_and(|ms| ms < patience(200)), 7)?;
    check(stop_a_child(&[300], |ready| ends_with_the_rest(ready, 300)).is_some(), 7)?;
    ok(b"a long stop, and a handler for SIGCONT");
    Ok(())
}

/// What `clock` shows, in nanoseconds. `None` if the call fails, or gives
/// something that is no time.
fn now(clock: i32) -> Option<u64> {
    let [sec, nsec] = sys::clock_gettime(clock).ok()?;
    let (sec, nsec) = (u64::try_from(sec).ok()?, u64::try_from(nsec).ok()?);
    (nsec < NS_PER_SEC).then_some(sec * NS_PER_SEC + nsec)
}

/// The time of day at the boot, as the least and the most that it can be: the
/// two clocks are not read at the same moment.
fn boot_time() -> Option<(u64, u64)> {
    let before = now(MONOTONIC)?;
    let real = now(REALTIME)?;
    let after = now(MONOTONIC)?;
    Some((real.checked_sub(after)?, real.checked_sub(before)?))
}

/// Step 1: a real date; `gettimeofday` agrees; and the time of day and the time
/// since the boot go equally fast.
fn time_of_day() -> Option<()> {
    let real = now(REALTIME)?;
    let ([sec, usec], zone) = sys::gettimeofday().ok()?;
    let (sec, usec) = (u64::try_from(sec).ok()?, u64::try_from(usec).ok()?);
    let same = usec < 1_000_000 && (sec * NS_PER_SEC + usec * 1000).abs_diff(real) < NS_PER_SEC;
    if real < START * NS_PER_SEC || !same || zone != [0; 2] {
        return None;
    }
    let (least, most) = boot_time()?;
    sys::spin_ms(20);
    let (least_again, most_again) = boot_time()?;
    let slack = 10 * NS_PER_MS;
    (least <= most_again + slack && least_again <= most + slack).then_some(())
}

/// Step 2: what each number gives (M7 leftovers plan, Decision 2).
fn clock_table() -> bool {
    (-1..=12).all(|clock| {
        let time = sys::clock_gettime(clock).map(|_| ());
        let resolution = sys::clock_getres(clock);
        // A NULL pointer asks only whether there is such a clock.
        let known = sys::clock_getres_raw(clock, 0);
        match clock {
            // One tick for the coarse clocks.
            5 | 6 => time == Ok(()) && resolution == Ok([0, 4_000_000]) && known == 0,
            0..=4 | 7 => time == Ok(()) && resolution == Ok([0, 1]) && known == 0,
            _ => time == Err(-EINVAL) && resolution == Err(-EINVAL) && known == -EINVAL,
        }
    })
}

fn bad_addresses() -> bool {
    let time = [UNMAPPED, 0].iter().all(|&addr| sys::clock_gettime_raw(MONOTONIC, addr) == -EFAULT);
    // The number is looked at first.
    let order = sys::clock_gettime_raw(12, UNMAPPED) == -EINVAL;
    let resolution = sys::clock_getres_raw(MONOTONIC, UNMAPPED) == -EFAULT;
    let of_day = sys::gettimeofday_raw(UNMAPPED, 0) == -EFAULT && sys::gettimeofday_raw(0, UNMAPPED) == -EFAULT;
    time && order && resolution && of_day && sys::gettimeofday_raw(0, 0) == 0
}

/// Step 2 as well: the CPU time goes on while the program runs, never faster
/// than the time, and stands still while it sleeps.
fn cpu_time() -> Option<()> {
    let start = read_cntvct();
    let (time, used) = (now(MONOTONIC)?, now(PROCESS_CPU)?);
    let used_later = loop {
        let used_later = now(PROCESS_CPU)?;
        if used_later.checked_sub(used)? >= 50 * NS_PER_MS {
            break used_later;
        }
        if sys::ms_since(start) > patience(5_000) {
            return None;
        }
    };
    let passed = now(MONOTONIC)?.checked_sub(time)?;
    if passed + NS_PER_MS < used_later - used {
        return None;
    }
    let before = now(PROCESS_CPU)?;
    if sys::nanosleep(0, 200 * NS_PER_MS as i64, &mut [0; 2]) != 0 {
        return None;
    }
    (now(PROCESS_CPU)?.checked_sub(before)? < 100 * NS_PER_MS).then_some(())
}

/// The CPU of `usable` after `cpu`; after the last one comes the first.
fn next_cpu(usable: u64, cpu: u64) -> u64 {
    let higher = usable & !((2u64 << cpu) - 1);
    u64::from(if higher != 0 { higher } else { usable }.trailing_zeros())
}

/// Moves this program to `cpu`, and holds it there.
fn pin(cpu: u64) -> bool {
    sys::sched_setaffinity(1 << cpu) == 0 && getcpu() == cpu as i64
}

/// Step 3: each time is at least as large as the one before, also right after a
/// move to the next CPU.
fn moving(usable: u64) -> Option<()> {
    let mut cpu = u64::from(usable.trailing_zeros());
    let mut last = 0;
    for i in 0..READS {
        if i % READS_PER_CPU == 0 {
            cpu = next_cpu(usable, cpu);
            if !pin(cpu) {
                return None;
            }
        }
        let time = now(MONOTONIC)?;
        if time < last {
            return None;
        }
        last = time;
    }
    (sys::sched_setaffinity(usable) == 0).then_some(())
}

/// A pipe, as its read end and its write end.
fn pipe() -> Option<(u32, u32)> {
    let mut fds = [0; 2];
    (sys::pipe2(&mut fds, 0) == 0).then_some((fds[0] as u32, fds[1] as u32))
}

/// Reads the clock and sends the time.
fn send_time(to: u32) -> bool {
    now(MONOTONIC).is_some_and(|time| write(to, &time.to_le_bytes()) == 8)
}

/// Whether a time comes, and this program's clock is not behind it.
fn time_comes(from: u32) -> bool {
    let mut sent = [0; 8];
    read(from, &mut sent) == 8 && now(MONOTONIC).is_some_and(|time| time >= u64::from_le_bytes(sent))
}

/// Step 4: two processes on two CPUs send each other the time. If one of them
/// fails, it ends, and the other one's read or write sees that.
fn two_processes(usable: u64) -> bool {
    let first = u64::from(usable.trailing_zeros());
    let second = next_cpu(usable, first);
    let (Some((there, send)), Some((back, answer))) = (pipe(), pipe()) else { return false };
    let partner = sys::fork();
    if partner == 0 {
        close(send);
        close(back);
        let good = pin(second) && (0..ROUNDS).all(|_| time_comes(there) && send_time(answer));
        sys::exit(i32::from(!good));
    }
    let ready = partner > 0 && close(there) == 0 && close(answer) == 0 && pin(first);
    let good = ready && (0..ROUNDS).all(|_| send_time(send) && time_comes(back));
    let ended = close(send) == 0 && close(back) == 0;
    let mut status = -1;
    let reaped = partner > 0 && sys::wait4(partner as i32, &mut status, 0) == partner && status == 0;
    good && ended && reaped && sys::sched_setaffinity(usable) == 0
}

/// Step 5: which clocks one can sleep on, and in which order the errors come.
fn sleep_errors() -> bool {
    let table = (-1..=12).all(|clock| {
        let nothing = clock_nanosleep(clock, 0, [0, 0], None);
        let bad_address = sys::clock_nanosleep_raw(clock, 0, UNMAPPED, 0);
        match clock {
            0 | 1 | 7 => nothing == 0 && bad_address == -EFAULT,
            2..=6 => nothing == -EOPNOTSUPP && bad_address == -EOPNOTSUPP,
            _ => nothing == -EINVAL && bad_address == -EINVAL,
        }
    });
    let bad_times = [[0, NS_PER_SEC as i64], [0, -1], [-1, 0]];
    let refused = |flags| bad_times.iter().all(|&time| clock_nanosleep(MONOTONIC, flags, time, None) == -EINVAL);
    table && refused(0) && refused(TIMER_ABSTIME)
}

/// `ns` as seconds and nanoseconds.
fn timespec(ns: u64) -> [i64; 2] {
    [(ns / NS_PER_SEC) as i64, (ns % NS_PER_SEC) as i64]
}

/// Step 5: a sleep until 30 ms from now ends then, never early and not much too
/// late. One until a time that is over ends at once.
fn sleeps_until(clock: i32) -> Option<()> {
    let start = now(clock)?;
    let end = start + 30 * NS_PER_MS;
    let slept = clock_nanosleep(clock, TIMER_ABSTIME, timespec(end), None);
    let late = now(clock)?.checked_sub(end)?;
    let over = clock_nanosleep(clock, TIMER_ABSTIME, timespec(start), None);
    let long_ago = clock_nanosleep(clock, TIMER_ABSTIME, [0, 0], None);
    let after = now(clock)?.checked_sub(end + late)?;
    let limit = patience(100) * NS_PER_MS;
    (slept == 0 && late < limit && over == 0 && long_ago == 0 && after < limit).then_some(())
}

/// Step 5: a sleep of the largest number of seconds, or until then, does not
/// end, and `SIGKILL` ends the sleeper.
fn never_ends((clock, flags): (i32, i32)) -> bool {
    let child = sys::fork();
    if child == 0 {
        clock_nanosleep(clock, flags, [i64::MAX, NS_PER_SEC as i64 - 1], None);
        sys::exit(1);
    }
    if child < 0 {
        return false;
    }
    sleep_ms(50);
    let mut status = -1;
    let sleeps = sys::wait4(child as i32, &mut status, WNOHANG) == 0;
    kill(child as i32, SIGKILL);
    sleeps && sys::wait4(child as i32, &mut status, 0) == child && status == SIGKILL
}

fn sleep_ms(ms: u64) {
    let [sec, nsec] = timespec(ms * NS_PER_MS);
    sys::nanosleep(sec, nsec, &mut [0; 2]);
}

/// `ms` milliseconds of steps 6 and 7, or three times that under load.
fn scaled(ms: u64) -> u64 {
    if sys::under_load() { 3 * ms } else { ms }
}

/// Runs `child` in a child process, with the pipe end to which it writes a byte
/// when it starts. Then stops and continues it, once for each entry of `stops`:
/// so many milliseconds is it stopped. How many milliseconds after the last
/// `SIGCONT` it ended; `None` if anything went wrong, or if `child` gave
/// `false`.
fn stop_a_child(stops: &[u64], child: impl FnOnce(u32) -> bool) -> Option<u64> {
    let (from, to) = pipe()?;
    let pid = sys::fork();
    if pid == 0 {
        sys::exit(i32::from(!child(to)));
    }
    close(to);
    let mut good = pid > 0 && read(from, &mut [0; 1]) == 1;
    close(from);
    if pid < 0 {
        return None;
    }
    let mut status = -1;
    let mut continued = read_cntvct();
    for &ms in stops {
        sleep_ms(scaled(BEFORE_STOP_MS));
        good = good && kill(pid as i32, SIGSTOP) == 0;
        good = good && sys::wait4(pid as i32, &mut status, WUNTRACED) == pid && status == stopped_by(SIGSTOP);
        if !good {
            break;
        }
        sleep_ms(scaled(ms));
        continued = read_cntvct();
        kill(pid as i32, SIGCONT);
    }
    if !good {
        // It may be stopped, or reaped already.
        kill(pid as i32, SIGKILL);
    }
    let ended = sys::wait4(pid as i32, &mut status, 0) == pid && status == 0;
    (good && ended).then(|| sys::ms_since(continued))
}

/// In a child: tells the parent, and sleeps for `SLEEP_MS`. How long that took,
/// what the call gave, and the rest that it wrote; both times in nanoseconds.
fn sleep_a_while(ready: u32) -> Option<(u64, i64, u64)> {
    let [sec, nsec] = timespec(scaled(SLEEP_MS) * NS_PER_MS);
    let mut rest = [0; 2];
    let start = now(MONOTONIC)?;
    write(ready, b"r");
    let result = sys::nanosleep(sec, nsec, &mut rest);
    let took = now(MONOTONIC)?.checked_sub(start)?;
    Some((took, result, rest[0] as u64 * NS_PER_SEC + rest[1] as u64))
}

/// Step 6: a sleep takes as long as without the `stops`.
fn sleeps_across(stops: &[u64]) -> bool {
    let whole = scaled(SLEEP_MS) * NS_PER_MS;
    let on_time = whole..whole + patience(200) * NS_PER_MS;
    let sleeps = |ready| sleep_a_while(ready).is_some_and(|(took, result, _)| result == 0 && on_time.contains(&took));
    stop_a_child(stops, sleeps).is_some()
}

extern "C" fn nothing(_: i32, _: u64, _: u64) {}

/// Step 7, in a child with a handler for `SIGCONT`: the sleep ends with
/// `-EINTR`. The rest is what was left when the stop came, as in Linux, so the
/// time of the stop, `stopped` milliseconds, comes on top.
fn ends_with_the_rest(ready: u32, stopped: u64) -> bool {
    sys::sigaction(SIGCONT, sys::handler(nothing), 0, 0);
    let whole = scaled(SLEEP_MS) * NS_PER_MS;
    let least = whole + scaled(stopped) * NS_PER_MS;
    let sum = least..least + patience(200) * NS_PER_MS;
    sleep_a_while(ready)
        .is_some_and(|(took, result, rest)| result == -EINTR && rest <= whole && sum.contains(&(took + rest)))
}
