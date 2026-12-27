// SPDX-License-Identifier: GPL-2.0-only
//! What the kernel tells about itself and about the programs (M7 leftovers
//! plan, Tasks 8 and 10): `sysinfo`.
//! Each step prints `proctest: <what> OK`, or `proctest: FAIL step N` and
//! returns N. With `argv[1] == "quiet"` it prints only failures; with `load` it
//! says on fd 2 what works, for `loadtest`. Linux counterpart: none
//! (`tools/testing/selftests/proc` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{EFAULT, Line};

const MIB: u64 = 1 << 20;
/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// `CLOCK_MONOTONIC` (`time.h:50`).
const MONOTONIC: i32 = 1;

fn ok(what: &[u8]) {
    sys::report_ok(b"proctest", what);
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"proctest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run() -> Result<(), u8> {
    check(sysinfo().is_some() && sys::sysinfo_raw(UNMAPPED) == -EFAULT, 1)?;
    ok(b"sysinfo");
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
