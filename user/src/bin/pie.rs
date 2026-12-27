// SPDX-License-Identifier: GPL-2.0-only
//! A static position-independent program (M6 plan, Task 8): the kernel
//! loads it at `ELF_ET_DYN_BASE`, and its start code relocates it. Each step
//! prints `pie: <what> OK`, or `pie: FAIL step N` and returns N. Then it
//! prints its arguments. With `argv[1] == "load"` all that goes to fd 2, for
//! `loadtest`. As PID 1 (the `rdinit` scenario) it then powers the
//! machine off. Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{AT_ENTRY, AT_PHDR, AT_PHNUM, Line, read_u64};

/// `ELF_ET_DYN_BASE` (`klib`): where address 0 of the file is, with the ELF
/// header.
const BASE: u64 = 0x1000_0000;
/// Where `e_entry` and `e_phoff` are in the ELF header.
const E_ENTRY: u64 = 24;
const E_PHOFF: u64 = 32;
/// The first 8 bytes of the first program header: `PT_LOAD`, and the flags
/// read and execute (`pie.ld`).
const TEXT_SEGMENT: u64 = (5 << 32) | 1;

/// Three pointers, which the linker can only fill in as if the program were
/// at address 0.
static WORDS: [&str; 3] = ["alpha", "beta", "gamma"];

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn ok(what: &[u8]) {
    sys::report_ok(b"pie", what);
}

fn main(args: &sys::Args) -> i32 {
    sys::set_mode(args.arg(1));
    let code = match run(args) {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"pie: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    };
    if sys::getpid() == 1 {
        sys::reboot(sys::LINUX_REBOOT_MAGIC1, sys::LINUX_REBOOT_MAGIC2, sys::LINUX_REBOOT_CMD_POWER_OFF, 0);
    }
    code
}

fn run(args: &sys::Args) -> Result<(), u8> {
    // 1. `e_entry` in the file is the link address of `_start`. The range
    // comes first: outside it, the header is not at `BASE`.
    let start = sys::start_address();
    check((BASE..BASE + 4096).contains(&start), 1)?;
    check(start == BASE + read_u64(BASE + E_ENTRY), 1)?;
    ok(b"loaded at the ET_DYN base");

    let phdr = args.aux(AT_PHDR).ok_or(2)?;
    check(phdr == BASE + read_u64(BASE + E_PHOFF) && read_u64(phdr) == TEXT_SEGMENT, 2)?;
    check(args.aux(AT_PHNUM) == Some(2) && args.aux(AT_ENTRY) == Some(start), 2)?;
    ok(b"AT_PHDR and AT_ENTRY hold real addresses");

    // `black_box` makes the program really read the table.
    let words = core::hint::black_box(&WORDS);
    check(words.iter().all(|w| (BASE..sys::user_end()).contains(&(w.as_ptr() as u64))), 3)?;
    check(words[0] == "alpha" && words[1] == "beta" && words[2] == "gamma", 3)?;
    ok(b"a static pointer was relocated");

    let mut line = Line::new();
    line.push(b"pie: args:");
    for i in 1..args.argc() {
        line.push(b" [").push(args.arg(i).unwrap_or_default()).push(b"]");
    }
    line.push(b"\n");
    sys::report(line.bytes());
    Ok(())
}
