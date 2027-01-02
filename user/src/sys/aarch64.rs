// SPDX-License-Identifier: GPL-2.0-only
//! What a user program needs to know about ARM64: how it starts and makes a
//! system call, the numbers of the calls, and its registers. `sys.rs` has all
//! that is the same everywhere. Linux counterpart: nolibc,
//! `tools/include/nolibc/arch-arm64.h` (the `svc` macros at `:25-36`, `_start`
//! at `:146-152`).
//!
//! The ABI (`arch-arm64.h:13-22`): the number in `x8`, the arguments in
//! `x0`–`x5`, then `svc #0`; the result comes back in `x0`, a negative
//! errno on failure. The kernel saves and restores every other register.

use super::{VFORK, start};
use core::arch::{asm, global_asm};
use core::ffi::CStr;
use core::sync::atomic::AtomicU32;

/// The machine's name in `uname`.
pub const MACHINE: &[u8] = b"aarch64";
/// An address in the kernel's image (`kernel.ld`), mapped for EL1 only.
pub const KERNEL_ADDRESS: usize = 0x4008_0000;
/// No address of the kernel's own half is lower.
pub const LOWEST_KERNEL: u64 = 0xffff_0000_0000_0000;

/// Flags of `openat` that each architecture numbers for itself
/// (`arch/arm64/include/uapi/asm/fcntl.h:23-26`).
pub const O_DIRECTORY: u32 = 0x4000;
pub const O_LARGEFILE: u32 = 0x2_0000;

/// Offsets in the signal frame (`klib/src/arch/aarch64/signal.rs`), from its
/// start, which is the `siginfo_t`.
pub mod frame {
    pub const UCONTEXT: u64 = 128;
    pub const SIGMASK: u64 = 168;
    pub const FAULT_ADDRESS: u64 = 304;
    pub const PC: u64 = 568;
    pub const PSTATE: u64 = 576;
    /// The records: first the one with the FP registers.
    pub const RECORDS: u64 = 592;
    pub const SIZE: u64 = 4688;
    pub const FPSIMD_MAGIC: u32 = 0x4650_8001;
    pub const FPSIMD_SIZE: u64 = 0x210;
    pub const ESR_MAGIC: u32 = 0x4553_5201;
    pub const ESR_SIZE: u64 = 0x10;
}

/// System-call numbers (`scripts/syscall.tbl:83`, `:120`, `:159`, `:179`,
/// `:213-214`, `:264-265`, `:309`; `dup3`, `unlinkat`, `openat`, `close`,
/// `pipe2` and `read` at `:36`, `:48`, `:74-75`, `:77`, `:82`; `brk`,
/// `munmap` and `mmap` at `:258-259`, `:267`; the signal calls at
/// `:165-176`; `getcwd`, `chdir`, `getdents64`, `newfstatat` and `fstat` at
/// `:29`, `:67`, `:79`, `:102`, `:104`; `fcntl`, `sendfile`, `writev`,
/// `sync`, `set_tid_address`, `uname` and `getuid` at `:38`, `:91`, `:85`,
/// `:105`, `:123`, `:197`, `:215`; `ioctl`,
/// `ppoll` and `nanosleep` at `:42`, `:95`, `:130`; `setpgid`, `getpgid`,
/// `getsid` and `setsid` at `:191-194`; `sched_setaffinity`,
/// `sched_getaffinity` and `getcpu` at `:157-158`, `:206`; `clock_gettime`,
/// `clock_getres`, `gettimeofday`, `clock_nanosleep` and `restart_syscall` at
/// `:146`, `:148`, `:208`, `:150`, `:164`; `lseek` and
/// `readv` at `:81`, `:84`; `mkdirat` and `umask` at `:47`, `:204`;
/// `sysinfo` at `:220`; `membarrier`, which the kernel does not know, at `:333`).
pub const NR_GETCWD: u64 = 17;
pub const NR_DUP3: u64 = 24;
pub const NR_FCNTL: u64 = 25;
pub const NR_IOCTL: u64 = 29;
pub const NR_MKDIRAT: u64 = 34;
pub const NR_UNLINKAT: u64 = 35;
pub const NR_CHDIR: u64 = 49;
pub const NR_OPENAT: u64 = 56;
pub const NR_CLOSE: u64 = 57;
pub const NR_PIPE2: u64 = 59;
pub const NR_GETDENTS64: u64 = 61;
pub const NR_LSEEK: u64 = 62;
pub const NR_READ: u64 = 63;
pub const NR_WRITE: u64 = 64;
pub const NR_READV: u64 = 65;
pub const NR_WRITEV: u64 = 66;
pub const NR_SENDFILE: u64 = 71;
pub const NR_PPOLL: u64 = 73;
pub const NR_NEWFSTATAT: u64 = 79;
pub const NR_FSTAT: u64 = 80;
pub const NR_SYNC: u64 = 81;
pub const NR_EXIT: u64 = 93;
pub const NR_EXIT_GROUP: u64 = 94;
pub const NR_SET_TID_ADDRESS: u64 = 96;
pub const NR_NANOSLEEP: u64 = 101;
pub const NR_CLOCK_GETTIME: u64 = 113;
pub const NR_CLOCK_GETRES: u64 = 114;
pub const NR_CLOCK_NANOSLEEP: u64 = 115;
pub const NR_SCHED_SETAFFINITY: u64 = 122;
pub const NR_SCHED_GETAFFINITY: u64 = 123;
pub const NR_SCHED_YIELD: u64 = 124;
pub const NR_RESTART_SYSCALL: u64 = 128;
pub const NR_KILL: u64 = 129;
pub const NR_TKILL: u64 = 130;
pub const NR_RT_SIGSUSPEND: u64 = 133;
pub const NR_RT_SIGACTION: u64 = 134;
pub const NR_RT_SIGPROCMASK: u64 = 135;
pub const NR_RT_SIGRETURN: u64 = 139;
pub const NR_REBOOT: u64 = 142;
pub const NR_SETPGID: u64 = 154;
pub const NR_GETPGID: u64 = 155;
pub const NR_GETSID: u64 = 156;
pub const NR_SETSID: u64 = 157;
pub const NR_UNAME: u64 = 160;
pub const NR_UMASK: u64 = 166;
pub const NR_GETCPU: u64 = 168;
pub const NR_GETTIMEOFDAY: u64 = 169;
pub const NR_GETPID: u64 = 172;
pub const NR_GETPPID: u64 = 173;
/// The first of `getuid`, `geteuid`, `getgid` and `getegid`.
pub const NR_GETUID: u64 = 174;
pub const NR_SYSINFO: u64 = 179;
pub const NR_BRK: u64 = 214;
pub const NR_MUNMAP: u64 = 215;
pub const NR_CLONE: u64 = 220;
pub const NR_EXECVE: u64 = 221;
pub const NR_MMAP: u64 = 222;
pub const NR_WAIT4: u64 = 260;
pub const NR_MEMBARRIER: u64 = 283;

// The first instruction of the program: the kernel enters EL0 here, with
// `sp` at `argc` (`create_elf_tables`). The linker script puts it at the
// start of the text. It hands `sp` to `start`, as nolibc's `_start` does
// (`arch-arm64.h:146-152`).
//
// Before that, it relocates a static PIE (`pie.ld`), as musl's start code
// does: the kernel puts such a program somewhere else than at its link
// address 0, so every pointer in its data must grow by that distance. Each
// entry of the table is `r_offset`, `r_info`, `r_addend` (`Elf64_Rela`), and
// only `R_AARCH64_RELATIVE` (1027) can occur in a program without symbols;
// any other one stops the program here. No Rust code may run earlier: it
// could use such a pointer. The table is empty for all other programs.
global_asm!(
    ".pushsection .text._start, \"ax\"",
    ".global _start",
    ".type _start, %function",
    "_start:",
    "mov x0, sp",
    // `_start` is in the first page of the file, which is linked at 0.
    "adr x9, _start",
    "and x9, x9, #0xfffffffffffff000",
    "adrp x10, __rela_start",
    "add x10, x10, :lo12:__rela_start",
    "adrp x11, __rela_end",
    "add x11, x11, :lo12:__rela_end",
    "2: cmp x10, x11",
    "b.hs 4f",
    "ldp x12, x13, [x10]",
    "ldr x14, [x10, #16]",
    "add x10, x10, #24",
    "cmp x13, #1027",
    "b.ne 3f",
    "add x14, x14, x9",
    "str x14, [x9, x12]",
    "b 2b",
    "3: udf #0",
    "4: b {start}",
    ".popsection",
    start = sym start,
);

// Where a signal handler returns to (musl's `__restore_rt`): `rt_sigreturn`,
// with `sp` at the frame, as the handler got it.
global_asm!(
    ".pushsection .text.__restore_rt, \"ax\"",
    ".global __restore_rt",
    ".type __restore_rt, %function",
    "__restore_rt:",
    "mov x8, #{nr}",
    "svc #0",
    "udf #0",
    ".popsection",
    nr = const NR_RT_SIGRETURN,
);

/// A system call with up to three arguments (`__nolibc_syscall3`).
pub fn syscall3(nr: u64, a0: u64, a1: u64, a2: u64) -> i64 {
    let ret: u64;
    // SAFETY: `svc #0` enters the kernel, which reads only x8 and x0–x2 for
    // the calls we make, writes only x0, and restores every other register
    // before it returns (or never returns, for `exit`). Only x8 may have
    // changed: a sleep that a stop has interrupted ends as another call. It may
    // read the memory that the arguments point at, so the asm is not `nomem`.
    // It leaves `sp` alone.
    unsafe {
        asm!("svc #0", inout("x8") nr => _, inout("x0") a0 => ret, in("x1") a1, in("x2") a2, options(nostack));
    }
    ret as i64
}

/// A system call with up to six arguments (`__nolibc_syscall6`).
pub fn syscall6(nr: u64, a: [u64; 6]) -> i64 {
    let ret: u64;
    // SAFETY: as in `syscall3`, with x3–x5 as well. A `fork` returns twice,
    // once in each process, each with its own copy of this frame; to the
    // code here each return looks like an ordinary one.
    unsafe {
        asm!(
            "svc #0",
            inout("x8") nr => _,
            inout("x0") a[0] => ret,
            in("x1") a[1],
            in("x2") a[2],
            in("x3") a[3],
            in("x4") a[4],
            in("x5") a[5],
            options(nostack),
        );
    }
    ret as i64
}

/// `vfork` with a stack for the child, as musl's `posix_spawn` makes it: the
/// child calls `f(arg)` on `stack`, in this program's memory, while the
/// caller sleeps. Returns the child's PID once the child has a new program
/// or has ended, or a negative errno.
pub fn vfork_run(f: extern "C" fn(u64) -> !, arg: u64, stack: &mut [u8]) -> i64 {
    // The stack pointer must be a multiple of 16.
    let top = stack.as_mut_ptr_range().end as u64 & !0xf;
    let ret: u64;
    // SAFETY: `svc #0` as in `syscall6`. In the parent it returns with every
    // register but x0 as it was, and the branch leaves the block. The child
    // has a copy of all registers, but its `sp` is in `stack`, which is
    // borrowed for the whole call; it never leaves `f`, so it never uses the
    // parent's frames. It may change any other memory that `f` can reach:
    // the asm is not `nomem`, so the compiler expects that, and the parent
    // sleeps meanwhile, so there is no data race.
    unsafe {
        asm!(
            "svc #0",
            "cbnz x0, 2f",
            "mov x29, xzr",
            "mov x0, x10",
            "blr x9",
            "udf #0",
            "2:",
            in("x8") NR_CLONE,
            inout("x0") VFORK => ret,
            in("x1") top,
            in("x2") 0u64,
            in("x3") 0u64,
            in("x4") 0u64,
            in("x9") f,
            in("x10") arg,
            options(nostack),
        );
    }
    ret as i64
}

/// `vfork` and `execve(path, argv, NULL)` in the child, which exits with 127
/// if that fails. `argv` ends in a NULL. Returns the child's PID, or a
/// negative errno.
pub fn vfork_exec(path: &CStr, argv: &[*const u8]) -> i64 {
    let ret: u64;
    // SAFETY: as in `vfork_run`, but the child keeps the parent's `sp`. So it
    // must not write to the stack: it uses registers only, and it never
    // leaves the block. The kernel only reads `path` and `argv`, and checks
    // every address itself.
    unsafe {
        asm!(
            "svc #0",
            "cbnz x0, 2f",
            "mov x0, x9",
            "mov x1, x10",
            "mov x2, xzr",
            "mov x8, #{execve}",
            "svc #0",
            "mov x0, #127",
            "mov x8, #{exit_group}",
            "svc #0",
            "udf #0",
            "2:",
            execve = const NR_EXECVE,
            exit_group = const NR_EXIT_GROUP,
            in("x8") NR_CLONE,
            inout("x0") VFORK => ret,
            in("x1") 0u64,
            in("x2") 0u64,
            in("x3") 0u64,
            in("x4") 0u64,
            in("x9") path.as_ptr(),
            in("x10") argv.as_ptr(),
            options(nostack),
        );
    }
    ret as i64
}

/// `rt_sigreturn` with the stack pointer at `frame`, which may be a bad one.
pub fn sigreturn_to(frame: u64) -> ! {
    // SAFETY: the kernel replaces every register from the frame, or ends the
    // program, so nothing after the `svc` runs with this `sp`, as `noreturn`
    // says.
    unsafe {
        asm!("mov sp, x9", "svc #0", "udf #0", in("x8") NR_RT_SIGRETURN, in("x9") frame, options(noreturn));
    }
}

/// `kill(pid, sig)` with the stack pointer at `sp`, which may be a bad one.
/// The signal must end the program.
pub fn kill_with_stack(sp: u64, pid: i32, sig: i32) -> ! {
    // SAFETY: nothing after the `svc` uses the stack: if the program still
    // runs, `udf` ends it, as `noreturn` says.
    unsafe {
        asm!(
            "mov sp, x9",
            "svc #0",
            "udf #0",
            in("x8") NR_KILL,
            in("x0") pid as u64,
            in("x1") sig as u64,
            in("x9") sp,
            options(noreturn),
        );
    }
}

/// The virtual counter, `CNTVCT_EL0` (the kernel opens it to EL0).
pub fn counter() -> u64 {
    let v: u64;
    // SAFETY: reading CNTVCT_EL0 has no side effects and touches no
    // memory; the `isb` keeps the read from being taken early, as Linux's
    // `__arch_counter_get_cntvct` does.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// The counter's frequency in Hz, `CNTFRQ_EL0`.
pub fn counter_rate() -> u64 {
    let v: u64;
    // SAFETY: reading CNTFRQ_EL0 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// The register test (M4 plan, Task 19, Q8): loads `x19 + k` (k = 0..9)
/// with `(id << 32) | (0x1900 + k)` and `TPIDR_EL0` with
/// `(id << 32) | 0x7e1d`, counts `rounds` down in a tight loop (where the
/// tick may switch this process out), then returns how many of the eleven
/// values changed. Rust may not name `x19` as an operand, so the block
/// saves and restores `x19`-`x28` on the stack itself. It leaves
/// `TPIDR_EL0` set.
pub fn check_registers(id: u64, rounds: u64) -> u64 {
    let mismatches: u64;
    // SAFETY: the block saves x19-x28 below `sp` (80 bytes, so `sp` stays
    // 16-byte aligned) and restores them and `sp` before it ends; every
    // other register it writes is an operand (x0, x9-x12, all in the
    // caller-saved x0-x17, so the compiler keeps nothing of its own
    // there). It writes only that stack space and `TPIDR_EL0`, which no
    // Rust code in the user programs reads. The flags are clobbered (no
    // `preserves_flags`), and it uses the stack (no `nostack`).
    unsafe {
        asm!(
            "sub sp, sp, #80",
            "stp x19, x20, [sp, #0]",
            "stp x21, x22, [sp, #16]",
            "stp x23, x24, [sp, #32]",
            "stp x25, x26, [sp, #48]",
            "stp x27, x28, [sp, #64]",
            // x19 = base | 0x1900, and x20..x28 count up from it.
            "mov x11, #0x1900",
            "add x19, x9, x11",
            "add x20, x19, #1",
            "add x21, x19, #2",
            "add x22, x19, #3",
            "add x23, x19, #4",
            "add x24, x19, #5",
            "add x25, x19, #6",
            "add x26, x19, #7",
            "add x27, x19, #8",
            "add x28, x19, #9",
            "mov x11, #0x7e1d",
            "add x11, x9, x11",
            "msr tpidr_el0, x11",
            // The countdown; none at all for 0 rounds.
            "cbz x10, 2f",
            "1:",
            "subs x10, x10, #1",
            "b.ne 1b",
            "2:",
            // Compare each value with what it should be.
            "mov x0, #0",
            "mov x11, #0x1900",
            "add x11, x9, x11",
            "cmp x19, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x20, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x21, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x22, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x23, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x24, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x25, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x26, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x27, x11",
            "cinc x0, x0, ne",
            "add x11, x11, #1",
            "cmp x28, x11",
            "cinc x0, x0, ne",
            "mov x11, #0x7e1d",
            "add x11, x9, x11",
            "mrs x12, tpidr_el0",
            "cmp x12, x11",
            "cinc x0, x0, ne",
            "ldp x19, x20, [sp, #0]",
            "ldp x21, x22, [sp, #16]",
            "ldp x23, x24, [sp, #32]",
            "ldp x25, x26, [sp, #48]",
            "ldp x27, x28, [sp, #64]",
            "add sp, sp, #80",
            in("x9") id << 32,
            inout("x10") rounds => _,
            out("x11") _,
            out("x12") _,
            out("x0") mismatches,
        );
    }
    mismatches
}

/// The signal test's register check: gives every register its own value, makes
/// the system call `nr(a0, a1)`, and then waits until `flag` is not 0 or `ms`
/// milliseconds are over. Returns whether every register still has its value:
/// `x1`-`x30`, the condition flags, and the FP/SIMD registers. A handler that
/// interrupts this program anywhere in between must not change one of them.
/// Not checked: `x0`, the call's result, and `x11`, which the wait uses.
pub fn check_all_registers_across(nr: u64, a0: u64, a1: u64, flag: &AtomicU32, ms: u64) -> bool {
    let mut before = [0u64; 31];
    for (i, v) in before.iter_mut().enumerate() {
        *v = 0x5151_0000_0000_0000 | (i as u64 * 0x0101_0101);
    }
    (before[0], before[1], before[8]) = (a0, a1, nr);
    (before[12], before[13]) = (flag.as_ptr() as u64, counter() + counter_rate() * ms / 1000);
    let mut after = [0u64; 32];
    fp_fill(9);
    // SAFETY: the block saves x18-x30 and the address of `after` below `sp`
    // (128 bytes, so `sp` stays 16-byte aligned) and restores them and `sp`
    // before it ends; every other register it writes is an operand. It reads
    // `before` and `flag`, and writes `after` and its own stack space: all of
    // them live, and the asm is not `nomem`. The kernel writes a signal frame
    // only below `sp`. The flags are clobbered (no `preserves_flags`), and it
    // uses the stack (no `nostack`).
    unsafe {
        asm!(
            "sub sp, sp, #128",
            "stp x18, x19, [sp, #0]",
            "stp x20, x21, [sp, #16]",
            "stp x22, x23, [sp, #32]",
            "stp x24, x25, [sp, #48]",
            "stp x26, x27, [sp, #64]",
            "stp x28, x29, [sp, #80]",
            "stp x30, x10, [sp, #96]",
            // N and C set, Z and V clear.
            "mov x0, #0xa0000000",
            "msr nzcv, x0",
            "ldp x0, x1, [x9, #0]",
            "ldp x2, x3, [x9, #16]",
            "ldp x4, x5, [x9, #32]",
            "ldp x6, x7, [x9, #48]",
            "ldp x10, x11, [x9, #80]",
            "ldp x12, x13, [x9, #96]",
            "ldp x14, x15, [x9, #112]",
            "ldp x16, x17, [x9, #128]",
            "ldp x18, x19, [x9, #144]",
            "ldp x20, x21, [x9, #160]",
            "ldp x22, x23, [x9, #176]",
            "ldp x24, x25, [x9, #192]",
            "ldp x26, x27, [x9, #208]",
            "ldp x28, x29, [x9, #224]",
            "ldr x30, [x9, #240]",
            "ldp x8, x9, [x9, #64]",
            "svc #0",
            // None of these changes the condition flags.
            "2:",
            "ldr w11, [x12]",
            "cbnz w11, 3f",
            "mrs x11, cntvct_el0",
            "sub x11, x11, x13",
            "tbnz x11, #63, 2b",
            "3:",
            "str x0, [sp, #112]",
            "ldr x0, [sp, #104]",
            "str x1, [x0, #8]",
            "stp x2, x3, [x0, #16]",
            "stp x4, x5, [x0, #32]",
            "stp x6, x7, [x0, #48]",
            "stp x8, x9, [x0, #64]",
            "stp x10, x11, [x0, #80]",
            "stp x12, x13, [x0, #96]",
            "stp x14, x15, [x0, #112]",
            "stp x16, x17, [x0, #128]",
            "stp x18, x19, [x0, #144]",
            "stp x20, x21, [x0, #160]",
            "stp x22, x23, [x0, #176]",
            "stp x24, x25, [x0, #192]",
            "stp x26, x27, [x0, #208]",
            "stp x28, x29, [x0, #224]",
            "str x30, [x0, #240]",
            "mrs x1, nzcv",
            "str x1, [x0, #248]",
            "ldr x1, [sp, #112]",
            "str x1, [x0]",
            "ldp x18, x19, [sp, #0]",
            "ldp x20, x21, [sp, #16]",
            "ldp x22, x23, [sp, #32]",
            "ldp x24, x25, [sp, #48]",
            "ldp x26, x27, [sp, #64]",
            "ldp x28, x29, [sp, #80]",
            "ldr x30, [sp, #96]",
            "add sp, sp, #128",
            inout("x9") before.as_ptr() => _,
            inout("x10") after.as_mut_ptr() => _,
            out("x0") _,
            out("x1") _,
            out("x2") _,
            out("x3") _,
            out("x4") _,
            out("x5") _,
            out("x6") _,
            out("x7") _,
            out("x8") _,
            out("x11") _,
            out("x12") _,
            out("x13") _,
            out("x14") _,
            out("x15") _,
            out("x16") _,
            out("x17") _,
        );
    }
    let fp = fp_check(9);
    let same = (1..31).all(|i| i == 11 || after[i] == before[i]);
    fp && same && after[31] == 0xa000_0000
}

/// The FP/SIMD registers as `fp_fill` loads them and `fp_check` stores them:
/// `v0`-`v31` as two 64-bit halves each, then `FPSR` and `FPCR`.
#[repr(C, align(16))]
#[derive(PartialEq, Eq)]
struct FpBlock {
    v: [u64; 64],
    fpsr: u64,
    fpcr: u64,
}

impl FpBlock {
    /// The values that `seed` stands for: all zeros for seed 0, and for any
    /// other small seed a different value in every half of every register.
    fn from_seed(seed: u64) -> FpBlock {
        let base = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut v = [0; 64];
        for (i, pair) in v.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            pair[0] = base.wrapping_mul(i as u64 + 1);
            pair[1] = pair[0].rotate_left(17);
        }
        // `FPSR` bits 0-4 are the exception flags; `FPCR` bits 22-26 are the
        // rounding mode, FZ, DN and AHP. Every CPU lets us write them.
        FpBlock { v, fpsr: seed & 0x1f, fpcr: (seed & 0x1f) << 22 }
    }
}

/// Loads every FP/SIMD register, `FPSR` and `FPCR` with values made from
/// `seed`. The compiler never uses them: the programs are built soft-float.
pub fn fp_fill(seed: u64) {
    let block = FpBlock::from_seed(seed);
    // SAFETY: the block reads `block`, which is live and 16-byte aligned,
    // and writes x9, x10 (operands) and the FP/SIMD registers. On this
    // soft-float target the compiler keeps nothing in those, so they need
    // no clobber list.
    unsafe {
        asm!(
            ".arch_extension fp",
            ".arch_extension simd",
            "ldp q0, q1, [x9, #0]",
            "ldp q2, q3, [x9, #32]",
            "ldp q4, q5, [x9, #64]",
            "ldp q6, q7, [x9, #96]",
            "ldp q8, q9, [x9, #128]",
            "ldp q10, q11, [x9, #160]",
            "ldp q12, q13, [x9, #192]",
            "ldp q14, q15, [x9, #224]",
            "ldp q16, q17, [x9, #256]",
            "ldp q18, q19, [x9, #288]",
            "ldp q20, q21, [x9, #320]",
            "ldp q22, q23, [x9, #352]",
            "ldp q24, q25, [x9, #384]",
            "ldp q26, q27, [x9, #416]",
            "ldp q28, q29, [x9, #448]",
            "ldp q30, q31, [x9, #480]",
            "ldr x10, [x9, #512]",
            "msr fpsr, x10",
            "ldr x10, [x9, #520]",
            "msr fpcr, x10",
            in("x9") &raw const block,
            out("x10") _,
            options(nostack, readonly, preserves_flags),
        );
    }
}

/// Whether the registers hold exactly what `fp_fill(seed)` loaded. For seed
/// 0: whether they are all zero.
pub fn fp_check(seed: u64) -> bool {
    let mut now = FpBlock { v: [0; 64], fpsr: 0, fpcr: 0 };
    // SAFETY: the block writes `now`, which is live, 16-byte aligned and
    // borrowed by nobody else, and x10 (an operand). It only reads the
    // FP/SIMD registers.
    unsafe {
        asm!(
            ".arch_extension fp",
            ".arch_extension simd",
            "stp q0, q1, [x9, #0]",
            "stp q2, q3, [x9, #32]",
            "stp q4, q5, [x9, #64]",
            "stp q6, q7, [x9, #96]",
            "stp q8, q9, [x9, #128]",
            "stp q10, q11, [x9, #160]",
            "stp q12, q13, [x9, #192]",
            "stp q14, q15, [x9, #224]",
            "stp q16, q17, [x9, #256]",
            "stp q18, q19, [x9, #288]",
            "stp q20, q21, [x9, #320]",
            "stp q22, q23, [x9, #352]",
            "stp q24, q25, [x9, #384]",
            "stp q26, q27, [x9, #416]",
            "stp q28, q29, [x9, #448]",
            "stp q30, q31, [x9, #480]",
            "mrs x10, fpsr",
            "str x10, [x9, #512]",
            "mrs x10, fpcr",
            "str x10, [x9, #520]",
            in("x9") &raw mut now,
            out("x10") _,
            options(nostack, preserves_flags),
        );
    }
    now == FpBlock::from_seed(seed)
}

/// Runs an undefined instruction, for the user-fault test.
pub fn undefined_instruction() -> ! {
    // SAFETY: `udf #0` always raises an undefined-instruction exception; the
    // kernel kills the program, so control never comes back here, as
    // `noreturn` says. It touches no memory and no stack.
    unsafe { asm!("udf #0", options(noreturn, nomem, nostack)) }
}

/// Runs a `brk` instruction, for the signal test. The kernel sends
/// `SIGTRAP`, which ends the program unless it has a handler.
pub fn breakpoint() {
    // SAFETY: `brk` raises an exception, which the kernel turns into a
    // signal. It touches no memory, no register and no stack.
    unsafe { asm!("brk #0", options(nomem, nostack, preserves_flags)) }
}
