// SPDX-License-Identifier: GPL-2.0-only
//! The system-call stubs and the start-up code of every user program: the
//! only file in `user/` that may use `unsafe` (`cargo xtask test` checks
//! this). Linux counterpart: nolibc, `tools/include/nolibc/arch-arm64.h`
//! (the `svc` macros at `:25-36`, `_start` at `:146-152`) and `_sys_exit`
//! in `tools/include/nolibc/sys.h:342-346`.
//!
//! The ABI (`arch-arm64.h:13-22`): the number in `x8`, the arguments in
//! `x0`–`x5`, then `svc #0`; the result comes back in `x0`, a negative
//! errno on failure. The kernel saves and restores every other register.

use core::arch::asm;
use core::panic::PanicInfo;

/// System-call numbers (`scripts/syscall.tbl:83`, `:120`).
const NR_WRITE: u64 = 64;
const NR_EXIT: u64 = 93;

/// The first instruction of the program: the kernel enters EL0 here, with
/// `sp` at the top of the user stack. The linker script puts it at the
/// start of the window.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text._start")]
extern "C" fn _start() -> ! {
    exit(crate::main())
}

/// A system call with up to three arguments (`__nolibc_syscall3`).
pub fn syscall3(nr: u64, a0: u64, a1: u64, a2: u64) -> i64 {
    let ret: u64;
    // SAFETY: `svc #0` enters the kernel, which reads only x8 and x0–x2 for
    // the calls we make, writes only x0, and restores every other register
    // before it returns (or never returns, for `exit`). It may read the
    // memory that the arguments point at, so the asm is not `nomem`. It
    // leaves `sp` alone.
    unsafe {
        asm!("svc #0", in("x8") nr, inout("x0") a0 => ret, in("x1") a1, in("x2") a2, options(nostack));
    }
    ret as i64
}

/// `write(fd, buf, len)`: the bytes written, or a negative errno.
pub fn write(fd: u32, buf: &[u8]) -> i64 {
    write_raw(fd, buf.as_ptr() as u64, buf.len() as u64)
}

/// `write` with any address, so a program can hand the kernel a bad one.
pub fn write_raw(fd: u32, addr: u64, len: u64) -> i64 {
    syscall3(NR_WRITE, fd as u64, addr, len)
}

/// `exit(code)`: ends the program. Only the low 8 bits of `code` reach the
/// kernel's report, as in Linux.
pub fn exit(code: i32) -> ! {
    syscall3(NR_EXIT, code as u64, 0, 0);
    // `exit` does not return; nolibc loops too (`while(1);`).
    loop {
        core::hint::spin_loop();
    }
}

/// Reads 8 bytes at `addr`, for the user-fault test.
pub fn read_u64(addr: u64) -> u64 {
    // SAFETY: the program calls this only with an address it may not read
    // (the kernel image): the load faults, the kernel kills the program, and
    // this function never returns, so no value is ever produced from memory
    // that Rust does not own.
    unsafe { core::ptr::read_volatile(addr as *const u64) }
}

/// Runs an undefined instruction, for the user-fault test.
pub fn undefined_instruction() -> ! {
    // SAFETY: `udf #0` always raises an undefined-instruction exception; the
    // kernel kills the program, so control never comes back here, as
    // `noreturn` says. It touches no memory and no stack.
    unsafe { asm!("udf #0", options(noreturn, nomem, nostack)) }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    write(2, b"user panic\n");
    exit(101)
}
