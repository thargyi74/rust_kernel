// SPDX-License-Identifier: GPL-2.0-only
//! A user program that faults on purpose, as `argv[1]` says. The kernel
//! must kill it with SIGSEGV and go on (M3 plan, Task 11; M4 plan, Task
//! 14). Linux counterpart: none.
//! - `kernel`: read kernel memory;
//! - `stack`: recurse until the stack runs past its 64 KiB area.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

/// The kernel's load address (`kernel.ld`), mapped for EL1 only.
const KERNEL_IMAGE: u64 = 0x4008_0000;

/// Recurses with a 1 KiB frame until the stack leaves its area. The
/// `u64::MAX` exit is never taken, but the compiler cannot prove that, so
/// the recursion stays real.
fn recurse(depth: u64) -> u64 {
    let mut frame = [depth; 128];
    core::hint::black_box(&mut frame);
    if frame[0] == u64::MAX {
        return 0;
    }
    recurse(depth.wrapping_add(1)).wrapping_add(frame[1])
}

fn main(args: &sys::Args) -> i32 {
    match args.arg(1) {
        Some(b"kernel") => {
            sys::write(1, b"fault: reading kernel memory at 0x40080000\n");
            core::hint::black_box(sys::read_u64(KERNEL_IMAGE));
        }
        Some(b"stack") => {
            sys::write(1, b"fault: overflowing the user stack\n");
            core::hint::black_box(recurse(0));
        }
        _ => {
            sys::write(1, b"fault: usage: fault kernel|stack\n");
            return 2;
        }
    }
    3
}
