// SPDX-License-Identifier: GPL-2.0-only
//! `cat FILE...`: copies each file to fd 1. First it checks that it
//! started with no fd open from 3 up, and exits with 2 if one was: `fstest`
//! and `pipetest` use this to see which fds `execve` closed (M5 plan,
//! Decision 18). Linux counterpart: none; it is a small `cat(1)`.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{AT_FDCWD, Line, O_RDONLY};

/// How many fds a process can have.
const FD_SLOTS: u32 = 64;

/// Prints `cat: FAIL <what>` on fd 2 and returns the exit code.
fn fail(what: &[u8]) -> i32 {
    Line::new().push(b"cat: FAIL ").push(what).push(b"\n").print_to(2);
    1
}

fn main(args: &sys::Args) -> i32 {
    let mut open = false;
    for fd in 3..FD_SLOTS {
        // Only an fd that was open can be closed.
        open |= sys::close(fd) == 0;
    }
    if open {
        return 2;
    }
    for i in 1..args.argc() {
        let Some(path) = args.arg(i) else { return fail(b"argv") };
        // The kernel's copy of the string ends in a NUL.
        let fd = sys::openat_raw(AT_FDCWD, path.as_ptr() as u64, O_RDONLY, 0);
        if fd < 0 {
            return fail(b"open");
        }
        if let Err(what) = copy(fd as u32) {
            return fail(what);
        }
        sys::close(fd as u32);
    }
    0
}

/// Copies `fd` to fd 1 until its end.
fn copy(fd: u32) -> Result<(), &'static [u8]> {
    let mut buf = [0u8; 512];
    loop {
        let n = sys::read(fd, &mut buf);
        if n < 0 {
            return Err(b"read");
        }
        if n == 0 {
            return Ok(());
        }
        let mut rest = &buf[..n as usize];
        while !rest.is_empty() {
            let n = sys::write(1, rest);
            if n <= 0 {
                return Err(b"write");
            }
            rest = &rest[n as usize..];
        }
    }
}
