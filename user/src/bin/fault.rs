// SPDX-License-Identifier: GPL-2.0-only
//! A user program that reads kernel memory. The kernel must kill it with
//! SIGSEGV and go on (M3 plan, Task 11). Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

/// The kernel's load address (`kernel.ld`), mapped for EL1 only.
const KERNEL_IMAGE: u64 = 0x4008_0000;

fn main(_: &sys::Args) -> i32 {
    sys::write(1, b"fault: reading kernel memory at 0x40080000\n");
    core::hint::black_box(sys::read_u64(KERNEL_IMAGE));
    3
}
