// SPDX-License-Identifier: GPL-2.0-only
//! A user program that runs an undefined instruction. The kernel must kill
//! it with SIGILL and go on (M3 plan, Task 11). Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

fn main(_: &sys::Args) -> i32 {
    sys::write(1, b"undef: running an undefined instruction\n");
    sys::undefined_instruction()
}
