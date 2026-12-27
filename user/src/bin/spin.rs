// SPDX-License-Identifier: GPL-2.0-only
//! The two-process register test (M4 plan, Task 19; the study note's Q8,
//! answer A). `/init` starts `spin 1` and `spin 2` together. Each runs
//! `ROUNDS` rounds; a round fills `x19`-`x28` and `TPIDR_EL0` with values
//! that name the process, spins long enough for the tick to switch it out
//! and back several times, and checks that every value is still there. Both
//! stay on CPU 0: on two CPUs nothing would switch them out.
//! Linux counterpart: none (the kernel's `tools/testing/selftests` has
//! similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::Line;

/// How many rounds each process runs.
const ROUNDS: u64 = 8;
/// The countdown of one round. It must take at least 3 ticks (12 ms) of
/// CPU time (M4 plan, Task 19): measured on QEMU TCG at about 19 ms (about
/// 39 ms of counter time per round while both processes run).
const ITERATIONS: u64 = 16_000_000;

fn main(args: &sys::Args) -> i32 {
    let id = match args.arg(1) {
        Some(b"1") => 1,
        Some(b"2") => 2,
        _ => {
            sys::write(1, b"spin: FAIL: argv[1] must be 1 or 2\n");
            return 1;
        }
    };
    if sys::sched_setaffinity(1) != 0 {
        Line::new().push(b"spin ").num(id).push(b": FAIL: no CPU 0\n").print();
        return 1;
    }
    for round in 1..=ROUNDS {
        if sys::check_registers(id, ITERATIONS) != 0 {
            Line::new().push(b"spin ").num(id).push(b": FAIL round ").num(round).push(b"\n").print();
            return 1;
        }
        Line::new().push(b"spin ").num(id).push(b": round ").num(round).push(b" OK\n").print();
    }
    Line::new().push(b"spin ").num(id).push(b": done\n").print();
    0
}
