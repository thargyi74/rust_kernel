// SPDX-License-Identifier: GPL-2.0-only
//! The first user program: it prints from EL0 and checks the system-call
//! errors that Linux gives (M3 plan, Task 9). Linux counterpart: none; it
//! plays the part of `/sbin/init` (`init/main.c:1472-1485`).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

/// Loop rounds at the end, so timer interrupts arrive while we run at EL0.
const SPIN: u64 = 5_000_000;

/// `ENOSYS`, `EFAULT` and `EBADF` (`errno.h:18`, `errno-base.h:18`, `:13`).
const ENOSYS: i64 = 38;
const EFAULT: i64 = 14;
const EBADF: i64 = 9;

/// The kernel's load address (`kernel.ld`): no user program may read it.
const KERNEL_IMAGE: u64 = 0x4008_0000;

/// Below `TASK_SIZE`, between the user window's text and stack, so nothing
/// maps it.
const UNMAPPED: u64 = 0x50_0000;

/// The last 8 bytes of the window's text part (`0x40_0000`, 64 KiB): a
/// 16-byte buffer here runs off the mapped page.
const TEXT_END_MINUS_8: u64 = 0x40_fff8;

/// Prints `hello: FAIL step <step>` and returns `step`, the exit code.
fn fail(step: u8) -> i32 {
    sys::write(1, b"hello: FAIL step ");
    sys::write(1, &[b'0' + step, b'\n']);
    step as i32
}

fn main() -> i32 {
    if sys::write(1, b"Hello from EL0!\n") != 16 {
        return fail(1);
    }
    if sys::syscall3(u64::MAX, 0, 0, 0) != -ENOSYS {
        return fail(2);
    }
    sys::write(1, b"hello: unknown system call gives -ENOSYS\n");
    if sys::write_raw(1, KERNEL_IMAGE, 16) != -EFAULT {
        return fail(3);
    }
    sys::write(1, b"hello: write from a kernel address gives -EFAULT\n");
    if sys::write(3, b"x") != -EBADF {
        return fail(4);
    }
    sys::write(1, b"hello: write to fd 3 gives -EBADF\n");
    if sys::write_raw(1, UNMAPPED, 16) != -EFAULT {
        return fail(5);
    }
    sys::write(1, b"hello: write from an unmapped address gives -EFAULT\n");
    if sys::write_raw(1, TEXT_END_MINUS_8, 16) != -EFAULT {
        return fail(6);
    }
    sys::write(1, b"hello: write running off a mapped page gives -EFAULT\n");
    for i in 0..SPIN {
        core::hint::black_box(i);
    }
    0
}
