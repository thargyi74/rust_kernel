// SPDX-License-Identifier: GPL-2.0-only
//! The clocks from user space (M7 leftovers plan, Task 1): the time of day,
//! the clock numbers and their errors, the CPU time, and that no time ever goes
//! back, on the way from CPU to CPU and in a message from one CPU to another.
//! Each step prints `timetest: <what> OK`, or `timetest: FAIL step N` and
//! returns N. With `argv[1] == "quiet"` it prints only failures; with `load` it
//! says on fd 2 what works, for `loadtest`. With one CPU the last two steps
//! stay there. No step expects a share of the CPU, so they also hold beside busy
//! programs. Linux counterpart: none (`tools/testing/selftests/timers` has
//! similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{EFAULT, EINVAL, Line, close, getcpu, patience, read, read_cntvct, write};

/// The clocks (`time.h:49-56`).
const REALTIME: i32 = 0;
const MONOTONIC: i32 = 1;
const PROCESS_CPU: i32 = 2;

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
