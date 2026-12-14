// SPDX-License-Identifier: GPL-2.0-only
//! The first user program: it prints from EL0, checks the system-call
//! errors that Linux gives (M3 plan, Task 9) and its own `.data` and
//! `.bss` (M4). Linux counterpart: none.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How long to spin at the end, so timer interrupts arrive while we run
/// at EL0.
const SPIN_MS: u64 = 20;

/// `ENOSYS`, `EFAULT` and `EBADF` (`errno.h:18`, `errno-base.h:18`, `:13`).
const ENOSYS: i64 = 38;
const EFAULT: i64 = 14;
const EBADF: i64 = 9;

/// The kernel's load address (`kernel.ld`): no user program may read it.
const KERNEL_IMAGE: u64 = 0x4008_0000;

/// Below `TASK_SIZE`, past the program and far below the stack, so no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;

/// A writable static in `.data`, and one in `.bss` (step 7).
static DATA: AtomicU64 = AtomicU64::new(0x1234_5678);
static BSS: AtomicU64 = AtomicU64::new(0);

/// A line built in a stack buffer, so that it goes out in one `write`
/// (M4 plan, Global Constraints: one line, one `write`). Bytes past the
/// buffer are dropped.
struct Line {
    buf: [u8; 128],
    len: usize,
}

impl Line {
    fn new() -> Line {
        Line { buf: [0; 128], len: 0 }
    }

    fn push(&mut self, bytes: &[u8]) -> &mut Line {
        for &b in bytes {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        self
    }

    /// `n` in decimal.
    fn num(&mut self, mut n: usize) -> &mut Line {
        let mut digits = [0u8; 20];
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.push(&digits[i..])
    }

    fn print(&self) {
        sys::write(1, &self.buf[..self.len]);
    }
}

/// Prints `hello: FAIL step <step>` and returns `step`, the exit code.
fn fail(step: u8) -> i32 {
    Line::new().push(b"hello: FAIL step ").num(step as usize).push(b"\n").print();
    step as i32
}

fn main(args: &sys::Args) -> i32 {
    if sys::write(1, b"Hello from EL0!\n") != 16 {
        return fail(1);
    }
    let argv0 = args.arg(0).unwrap_or(b"(none)");
    Line::new().push(b"hello: argc ").num(args.argc()).push(b", argv[0] ").push(argv0).push(b"\n").print();
    if let Some(arg) = args.arg(1) {
        Line::new().push(b"hello: argv[1] ").push(arg).push(b"\n").print();
    }
    if let Some(env) = args.env(0) {
        Line::new().push(b"hello: envp[0] ").push(env).push(b"\n").print();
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
    // The last 8 bytes of `.bss`'s area, then 8 bytes past every area: the
    // kernel's copy demand-maps the first page, then takes the fix-up.
    if sys::write_raw(1, sys::user_end() - 8, 16) != -EFAULT {
        return fail(6);
    }
    sys::write(1, b"hello: write running off a mapped page gives -EFAULT\n");
    if DATA.load(Relaxed) != 0x1234_5678 || BSS.load(Relaxed) != 0 {
        return fail(7);
    }
    DATA.store(0xdead_beef, Relaxed);
    BSS.store(0xfeed_f00d, Relaxed);
    if DATA.load(Relaxed) != 0xdead_beef || BSS.load(Relaxed) != 0xfeed_f00d {
        return fail(7);
    }
    sys::write(1, b"hello: .data and .bss work\n");
    sys::spin_ms(SPIN_MS);
    0
}
