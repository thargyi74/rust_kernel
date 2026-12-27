// SPDX-License-Identifier: GPL-2.0-only
//! Processes from user space: `fork`, `wait4`, `getpid`, `getppid` and
//! `execve`, and the errors Linux gives for them (M4 plan, Tasks 15-16);
//! `sched_yield` and preemption at EL0 (Task 18); `sched_setaffinity`,
//! `sched_getaffinity` and `getcpu` (M7 plan, Task 10). Each step
//! prints `forktest: <what> OK`, or `forktest: FAIL step N` and returns N.
//! With `argv[1] == "quiet"` it prints only failures; with `load <PID>` it
//! says on fd 2 what works, for `loadtest`, whose lane has that PID; with
//! `argv[1] == "exit"` it exits 0 at once (step 13 execs it so in quiet
//! mode), with `argv[1] == "letters"` it only checks step 15's
//! arguments, and with `argv[1] == "cpu-0"` that it is held on CPU 0 (step
//! 16). Linux counterpart: none (the kernel's
//! `tools/testing/selftests` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use sys::{EPERM, ESRCH, NR_GETCPU, NR_SCHED_GETAFFINITY, NR_SCHED_SETAFFINITY, syscall3};

/// `EINVAL`, `ECHILD`, `EFAULT`, `ENOENT`, `ENOEXEC`, `E2BIG`
/// (`errno-base.h:26`, `:14`, `:18`, `:6`, `:12`, `:11`) and
/// `ENAMETOOLONG` (`errno.h:8`).
const EINVAL: i64 = 22;
const ECHILD: i64 = 10;
const EFAULT: i64 = 14;
const ENOENT: i64 = 2;
const ENOEXEC: i64 = 8;
const E2BIG: i64 = 7;
const ENAMETOOLONG: i64 = 36;

/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;

/// More argument pointers than `execve` takes: 4200 * 8 bytes is past its
/// 32 KiB (each points at the same short string).
const TOO_MANY: usize = 4200;
static MANY_ARGS: [AtomicU64; TOO_MANY + 1] = [const { AtomicU64::new(0) }; TOO_MANY + 1];

/// Step 15: this many one-letter arguments, letter `i % 26` of the alphabet
/// for number `i`. They are 18,000 bytes with their pointers, which fits.
const LETTER_ARGS: usize = 1800;
/// Each letter with its NUL.
static LETTERS: [[u8; 2]; 26] = {
    let mut letters = [[0; 2]; 26];
    let mut i = 0;
    while i < 26 {
        letters[i][0] = b'a' + i as u8;
        i += 1;
    }
    letters
};

/// `CLONE_VM` (`uapi/linux/sched.h:11`): refused without `CLONE_VFORK`.
const CLONE_VM: u64 = 0x100;

/// A PID that no process has.
const NO_PID: u64 = 999_999;
/// Step 16's masks: one for the kernel to read, one for it to write.
static CPU_0: u64 = 1;
static GOT: AtomicU64 = AtomicU64::new(0);

/// How long step 14's parent and child each spin, in counter time.
const PREEMPT_SPIN_MS: u64 = 40;
/// The kernel's tick rate (`CONFIG_HZ`, M3).
const HZ: u64 = 250;

/// The first byte of the text: mapped, but read-only.
const TEXT: u64 = 0x40_0000;

/// The lowest page of the 8 MiB stack area (`STACK_TOP - STACK_SIZE`):
/// inside the area, but far below anything this program's stack reaches,
/// so it is mapped only when something first touches it.
const STACK_AREA_BOTTOM: u64 = 0x3f80_0000;

/// A `.data` static that a child changes in its own copy (step 3).
static SHARED: AtomicU64 = AtomicU64::new(1);

/// The parent's PID, for a child to check `getppid` against.
static PARENT: AtomicU64 = AtomicU64::new(0);

fn ok(line: &[u8]) {
    sys::report(line);
}

/// Prints `forktest: FAIL step N` in one `write` and returns N (N < 100).
fn fail(step: u8) -> i32 {
    let mut line = *b"forktest: FAIL step 00\n";
    line[20] = b'0' + step / 10;
    line[21] = b'0' + step % 10;
    // No leading zero: drop the tens digit for steps below 10.
    if step < 10 {
        line.copy_within(21.., 20);
        sys::write(1, &line[..line.len() - 1]);
    } else {
        sys::write(1, &line);
    }
    i32::from(step)
}

/// Forks a child that runs `child` and exits with what it returns.
/// The parent gets the child's PID; `None` if the fork failed.
fn spawn(child: impl FnOnce() -> i32) -> Option<i32> {
    match sys::fork() {
        0 => sys::exit(child()),
        pid if pid > 0 => Some(pid as i32),
        _ => None,
    }
}

/// The address of a NUL-ended byte string, for `execve`.
fn addr(s: &[u8]) -> u64 {
    s.as_ptr() as u64
}

/// Runs `execve(path, argv, envp)` and returns its error.
fn exec(path: u64, argv: &[u64], envp: &[u64]) -> i64 {
    sys::execve(path, argv.as_ptr() as u64, envp.as_ptr() as u64)
}

fn main(args: &sys::Args) -> i32 {
    match args.arg(1) {
        Some(b"exit") => return 0,
        Some(b"letters") => return i32::from(!letters_arrived(args)),
        Some(b"cpu-0") => return i32::from(!held_on_cpu_0()),
        mode => sys::set_mode(mode),
    }
    match run(args) {
        Ok(()) => 0,
        Err(step) => fail(step),
    }
}

/// Whether the arguments after `letters` are the ones step 15 passes.
fn letters_arrived(args: &sys::Args) -> bool {
    args.argc() == 2 + LETTER_ARGS && (0..LETTER_ARGS).all(|i| args.arg(2 + i) == Some(&LETTERS[i % 26][..1]))
}

/// Whether this process may run on CPU 0 only, and does.
fn held_on_cpu_0() -> bool {
    sys::sched_getaffinity() == 1 && sys::getcpu() == 0
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn run(args: &sys::Args) -> Result<(), u8> {
    // 1. PID 1 started us; under load a lane of `loadtest`, which says who it
    // is.
    let starter = if sys::under_load() { args.arg(2).and_then(sys::number) } else { Some(1) };
    check(starter == Some(sys::getppid() as u64), 1)?;
    ok(if sys::under_load() { b"forktest: getppid is the lane OK\n" } else { b"forktest: getppid is 1 OK\n" });

    // 2. Only plain `fork` and `vfork` are supported.
    check(sys::clone(sys::SIGCHLD | CLONE_VM) == -EINVAL, 2)?;
    ok(b"forktest: clone with CLONE_VM gives -EINVAL OK\n");

    // 3. The child's parent is us; it has its own copy of memory; its exit
    // code arrives.
    PARENT.store(sys::getpid() as u64, Relaxed);
    let child = spawn(|| {
        if sys::getppid() != PARENT.load(Relaxed) as i64 {
            return 99;
        }
        SHARED.store(2, Relaxed);
        42
    })
    .ok_or(3)?;
    let mut st = 0i32;
    check(sys::wait4(child, &mut st, 0) == i64::from(child), 3)?;
    check(st == 42 << 8 && SHARED.load(Relaxed) == 1, 3)?;
    ok(b"forktest: fork, exit 42 and wait OK\n");

    // 4. No children left; and we are not our own child.
    check(sys::wait4(-1, &mut st, 0) == -ECHILD, 4)?;
    check(sys::wait4(sys::getpid() as i32, &mut st, 0) == -ECHILD, 4)?;
    ok(b"forktest: wait4 with no child gives -ECHILD OK\n");

    // 5. WNOHANG returns 0 while the child runs, and it runs until it gets a
    // byte; a blocking wait reaps it.
    // The blocking wait's status goes to an untouched page of the stack
    // area: the kernel's `STTR` takes a translation fault there, and
    // demand paging maps the page during the copy.
    let mut fds = [0; 2];
    check(sys::pipe2(&mut fds, 0) == 0, 5)?;
    let (word, tell) = (fds[0] as u32, fds[1] as u32);
    let child = spawn(|| {
        sys::read(word, &mut [0]);
        sys::spin_ms(50);
        5
    })
    .ok_or(5)?;
    let runs = sys::wait4(child, &mut st, sys::WNOHANG) == 0;
    check(sys::write(tell, b"g") == 1 && runs, 5)?;
    check(sys::wait4(child, STACK_AREA_BOTTOM as *mut i32, 0) == i64::from(child), 5)?;
    check(sys::peek_i32(STACK_AREA_BOTTOM) == 5 << 8, 5)?;
    check(sys::close(word) == 0 && sys::close(tell) == 0, 5)?;
    ok(b"forktest: wait4 WNOHANG OK\n");

    // 6. An option that we do not have (Linux's `__WALL`).
    check(sys::wait4(-1, &mut st, 0x4000_0000) == -EINVAL, 6)?;
    ok(b"forktest: wait4 with unknown options gives -EINVAL OK\n");

    // 7. A status pointer into read-only text: `STTR` takes a permission
    // fault, the call gives -EFAULT, and the child is reaped anyway.
    let child = spawn(|| 0).ok_or(7)?;
    check(sys::wait4(child, TEXT as *mut i32, 0) == -EFAULT, 7)?;
    check(sys::wait4(child, &mut st, 0) == -ECHILD, 7)?;
    ok(b"forktest: wait4 into read-only text gives -EFAULT, child reaped OK\n");

    // 8. An orphan: C forks G and exits; G waits until `init` adopts it,
    // then exits 7 (`kernel_init` reaps it and prints its status).
    let c = spawn(|| {
        let g = spawn(|| {
            while sys::getppid() != 1 {
                core::hint::spin_loop();
            }
            7
        });
        if g.is_some() { 0 } else { 1 }
    })
    .ok_or(8)?;
    check(sys::wait4(c, &mut st, 0) == i64::from(c), 8)?;
    check(st == 0, 8)?;
    ok(b"forktest: orphan adopted by init OK\n");

    // 9-12: a failed exec returns its error, and this program goes on.
    let argv = [addr(b"forktest\0"), 0];
    let envp = [0u64];
    check(exec(addr(b"/nope\0"), &argv, &envp) == -ENOENT, 9)?;
    ok(b"forktest: execve of a missing file gives -ENOENT OK\n");
    check(exec(addr(b"/junk\0"), &argv, &envp) == -ENOEXEC, 10)?;
    ok(b"forktest: execve of a file that is not ELF gives -ENOEXEC OK\n");
    check(exec(UNMAPPED, &argv, &envp) == -EFAULT, 11)?;
    // A path with no NUL in PATH_MAX (4096) bytes.
    let long = [b'a'; 4096];
    check(exec(addr(&long), &argv, &envp) == -ENAMETOOLONG, 11)?;
    ok(b"forktest: execve with a bad filename gives -EFAULT, a long one -ENAMETOOLONG OK\n");
    check(exec(addr(b"/hello\0"), &[addr(b"hello\0"), UNMAPPED, 0], &envp) == -EFAULT, 12)?;
    let x = addr(b"x\0");
    for slot in &MANY_ARGS[..TOO_MANY] {
        slot.store(x, Relaxed);
    }
    let many = sys::execve(addr(b"/hello\0"), MANY_ARGS.as_ptr() as u64, envp.as_ptr() as u64);
    check(many == -E2BIG, 12)?;
    ok(b"forktest: execve with a bad argv string gives -EFAULT, too many gives -E2BIG OK\n");

    // 13: a child execs hello with an argument and an environment string;
    // in quiet mode it execs `forktest exit`, which prints nothing. Either
    // way the exec frees the child's copy of this address space, which the
    // leak self-test counts.
    let child = if sys::loud() {
        spawn(|| {
            let argv = [addr(b"hello\0"), addr(b"from-exec\0"), 0];
            let envp = [addr(b"K=V\0"), 0];
            exec(addr(b"/hello\0"), &argv, &envp);
            100
        })
    } else {
        spawn(|| {
            let argv = [addr(b"forktest\0"), addr(b"exit\0"), 0];
            exec(addr(b"/forktest\0"), &argv, &[0]);
            100
        })
    }
    .ok_or(13)?;
    let mut st = -1i32;
    check(sys::wait4(child, &mut st, 0) == i64::from(child), 13)?;
    check(st == 0, 13)?;
    ok(b"forktest: fork+exec+wait OK\n");

    // 14: preemption at EL0. While a child spins, the parent spins too and
    // reads the counter in a loop; a gap of half a tick or more between
    // two reads means it was switched out. Without preemption on the way
    // back to EL0, the child runs only once the parent waits. Both are held
    // on CPU 0: on another one the child would take nothing from the parent.
    check(sys::sched_setaffinity(1) == 0, 14)?;
    check(sys::sched_yield() == 0, 14)?;
    let child = spawn(|| {
        sys::spin_ms(PREEMPT_SPIN_MS);
        0
    })
    .ok_or(14)?;
    let freq = sys::read_cntfrq();
    let gap = freq / (2 * HZ);
    let end = sys::read_cntvct() + freq * PREEMPT_SPIN_MS / 1000;
    let mut last = sys::read_cntvct();
    let mut preempted = false;
    while last < end {
        let now = sys::read_cntvct();
        if now - last >= gap {
            preempted = true;
        }
        last = now;
    }
    check(sys::wait4(child, &mut st, 0) == i64::from(child) && st == 0, 14)?;
    check(preempted, 14)?;
    ok(b"forktest: a spinning child preempted its parent OK\n");

    // 15: many short arguments, in order and whole.
    MANY_ARGS[0].store(addr(b"forktest\0"), Relaxed);
    MANY_ARGS[1].store(addr(b"letters\0"), Relaxed);
    for (i, slot) in MANY_ARGS[2..2 + LETTER_ARGS].iter().enumerate() {
        slot.store(addr(&LETTERS[i % 26]), Relaxed);
    }
    MANY_ARGS[2 + LETTER_ARGS].store(0, Relaxed);
    let child = spawn(|| {
        let envp = [0u64];
        sys::execve(addr(b"/forktest\0"), MANY_ARGS.as_ptr() as u64, envp.as_ptr() as u64);
        100
    })
    .ok_or(15)?;
    check(sys::wait4(child, &mut st, 0) == i64::from(child) && st == 0, 15)?;
    ok(b"forktest: 1800 short arguments arrive whole OK\n");

    affinity(16)?;
    ok(b"forktest: sched_setaffinity, sched_getaffinity and getcpu OK\n");
    Ok(())
}

/// Step 16: the CPUs on which a process may run.
fn affinity(step: u8) -> Result<(), u8> {
    let (mask, out) = ((&raw const CPU_0) as u64, GOT.as_ptr() as u64);
    let set = |pid: u64, mask: u64| syscall3(NR_SCHED_SETAFFINITY, pid, 8, mask);
    let get = |pid: u64, len: u64, out: u64| syscall3(NR_SCHED_GETAFFINITY, pid, len, out);
    let parent = sys::getppid() as u64;

    // All CPUs that there are. CPU 0 is always one of them.
    check(sys::sched_setaffinity(u64::MAX) == 0, step)?;
    let usable = sys::sched_getaffinity();
    check(usable & 1 != 0 && sys::getcpu() >= 0 && usable & (1 << sys::getcpu()) != 0, step)?;

    // A call that fails changes nothing: no CPU in the mask, only CPUs that
    // are not there, a bad address, no such process, another process.
    let unchanged = || sys::sched_getaffinity() == usable;
    let first_missing = !usable & (usable + 1);
    check(sys::sched_setaffinity(0) == -EINVAL && unchanged(), step)?;
    check(sys::sched_setaffinity(first_missing) == -EINVAL && unchanged(), step)?;
    check(sys::sched_setaffinity(!usable) == -EINVAL && unchanged(), step)?;
    check(sys::sched_setaffinity(1 << 63) == -EINVAL && unchanged(), step)?;
    check(syscall3(NR_SCHED_SETAFFINITY, 0, 0, 0) == -EINVAL && unchanged(), step)?;
    check(set(0, UNMAPPED) == -EFAULT && unchanged(), step)?;
    check(set(NO_PID, mask) == -ESRCH && set(-1i64 as u64, mask) == -ESRCH && unchanged(), step)?;
    check(set(parent, mask) == -EPERM && unchanged(), step)?;

    check(get(0, 4, out) == -EINVAL && get(0, 12, out) == -EINVAL && get(0, 0, out) == -EINVAL, step)?;
    check(get(0, 8, UNMAPPED) == -EFAULT && get(NO_PID, 8, out) == -ESRCH, step)?;
    // Another process's mask may be read.
    check(get(parent, 16, out) == 8 && GOT.load(Relaxed) != 0, step)?;
    check(syscall3(NR_GETCPU, UNMAPPED, 0, 0) == -EFAULT && syscall3(NR_GETCPU, 0, UNMAPPED, 0) == -EFAULT, step)?;
    check(syscall3(NR_GETCPU, 0, 0, 0) == 0, step)?;

    // One byte is a mask, too.
    check(syscall3(NR_SCHED_SETAFFINITY, 0, 1, mask) == 0 && set(0, mask) == 0, step)?;
    check(get(0, 8, out) == 8 && GOT.load(Relaxed) == 1 && held_on_cpu_0(), step)?;

    // A child has its parent's mask, and keeps it for a new program.
    let child = spawn(|| {
        if !held_on_cpu_0() {
            return 99;
        }
        exec(addr(b"/forktest\0"), &[addr(b"forktest\0"), addr(b"cpu-0\0"), 0], &[0]);
        100
    })
    .ok_or(step)?;
    let mut st = -1i32;
    check(sys::wait4(child, &mut st, 0) == i64::from(child) && st == 0, step)
}
