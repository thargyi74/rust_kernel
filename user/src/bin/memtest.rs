// SPDX-License-Identifier: GPL-2.0-only
//! The memory calls (M6 plan, Task 7): `brk`, `mmap`, `munmap`, their
//! errors, and what happens when memory runs out. Each step prints
//! `memtest: <what> OK`, or `memtest: FAIL step N` and returns N. With
//! `argv[1] == "quiet"` it prints only failures and skips steps 8 to 10,
//! which use nearly all memory. Linux counterpart: none
//! (`tools/testing/selftests/mm` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use sys::{
    AT_FDCWD, EACCES, EEXIST, EFAULT, EINVAL, ENODEV, ENOENT, ENOMEM, EPERM, Line, MAP_ANONYMOUS, MAP_FIXED,
    MAP_FIXED_NOREPLACE, MAP_PRIVATE, MAP_SHARED, O_RDONLY, PROT_EXEC, PROT_NONE, PROT_READ, PROT_WRITE, brk, fill,
    filled, mmap, munmap,
};

const PAGE: u64 = 4096;
const MIB: u64 = 1 << 20;
const RW: i32 = PROT_READ | PROT_WRITE;
const ANON: i32 = MAP_PRIVATE | MAP_ANONYMOUS;
/// The most areas an address space has (`VMA_MAX` in `klib`).
const AREA_LIMIT: u64 = 256;
/// `wait4` statuses: killed by `SIGSEGV`, and by `SIGKILL`.
const SEGV: i32 = 11;
const KILLED: i32 = 9;

/// Whether to print the OK lines.
static LOUD: AtomicBool = AtomicBool::new(true);
/// The address that a child touches (its code is a plain `fn`, which
/// captures nothing).
static TARGET: AtomicU64 = AtomicU64::new(0);

fn ok(what: &[u8]) {
    if LOUD.load(Relaxed) {
        Line::new().push(b"memtest: ").push(what).push(b" OK\n").print();
    }
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

fn main(args: &sys::Args) -> i32 {
    if args.arg(1) == Some(b"quiet") {
        LOUD.store(false, Relaxed);
    }
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"memtest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

/// Runs `child` in a forked process; the status it ends with, or -1.
fn status_of(child: fn() -> i32) -> i32 {
    let pid = match sys::fork() {
        0 => sys::exit(child()),
        pid => pid,
    };
    let mut status = -1;
    if pid > 0 && sys::wait4(pid as i32, &mut status, 0) == pid { status } else { -1 }
}

/// The status of a child that writes one byte at `addr`.
fn status_of_write(addr: u64) -> i32 {
    TARGET.store(addr, Relaxed);
    status_of(|| {
        fill(TARGET.load(Relaxed), 1, 1, 1);
        0
    })
}

/// New private memory at a place of the kernel's choice.
fn map(len: u64, prot: i32, step: u8) -> Result<u64, u8> {
    let at = mmap(0, len, prot, ANON, 0);
    check(at > 0 && (at as u64).is_multiple_of(PAGE), step)?;
    Ok(at as u64)
}

fn run() -> Result<(), u8> {
    // 1. The heap starts empty, at the end of the program. The pages that a
    // shrink gave back are new ones, with zeros, after the next growth: this
    // also fails if an old translation is still cached.
    let heap = brk(0);
    check(heap == sys::user_end(), 1)?;
    let top = heap + 2 * PAGE + 100;
    check(brk(top) == top && filled(heap, 3 * PAGE, 1, 0), 1)?;
    fill(heap, 3 * PAGE, 1, 0x5a);
    check(brk(heap + 100) == heap + 100, 1)?;
    check(brk(top) == top, 1)?;
    check(filled(heap, PAGE, 1, 0x5a) && filled(heap + PAGE, 2 * PAGE, 1, 0), 1)?;
    check(brk(heap) == heap, 1)?;
    ok(b"brk grows, shrinks and gives zeros again");

    // 2. At the kernel's choice, then at a hint that is free, then at one
    // that is not.
    let a = map(3 * PAGE, RW, 2)?;
    check(filled(a, 3 * PAGE, 1, 0), 2)?;
    fill(a, 3 * PAGE, 1, 0xa1);
    let hint = a - 16 * PAGE;
    check(mmap(hint, PAGE, RW, ANON, 0) == hint as i64 && filled(hint, PAGE, 1, 0), 2)?;
    let other = mmap(hint, PAGE, RW, ANON, 0);
    check(other > 0 && other != hint as i64, 2)?;
    check(filled(a, 3 * PAGE, 1, 0xa1), 2)?;
    check(munmap(hint, PAGE) == 0 && munmap(other as u64, PAGE) == 0, 2)?;
    ok(b"mmap gives zeroed memory");

    // 3. A hole in `a`; then new memory in the hole, which must be zero.
    check(munmap(a + PAGE, PAGE) == 0, 3)?;
    check(status_of_write(a + PAGE) == SEGV, 3)?;
    check(filled(a, PAGE, 1, 0xa1) && filled(a + 2 * PAGE, PAGE, 1, 0xa1), 3)?;
    let hole = mmap(a + PAGE, PAGE, RW, ANON | MAP_FIXED_NOREPLACE, 0);
    check(hole == (a + PAGE) as i64 && filled(a + PAGE, PAGE, 1, 0), 3)?;
    check(munmap(a, 3 * PAGE) == 0, 3)?;
    ok(b"munmap in the middle leaves both sides");

    // 4. As musl's `malloc` does: a page with no rights over the heap.
    check(brk(heap + 3 * PAGE) == heap + 3 * PAGE, 4)?;
    fill(heap, 3 * PAGE, 1, 0x4b);
    let guard = heap + PAGE;
    check(mmap(guard, PAGE, PROT_NONE, ANON | MAP_FIXED, 0) == guard as i64, 4)?;
    check(status_of_write(guard) == SEGV, 4)?;
    check(filled(heap, PAGE, 1, 0x4b) && filled(heap + 2 * PAGE, PAGE, 1, 0x4b), 4)?;
    ok(b"a guard page over the heap");

    // 5. The heap is still there, for `NOREPLACE`.
    check(mmap(0, PAGE, RW | PROT_EXEC, ANON, 0) == -EACCES, 5)?;
    check(mmap(0, PAGE, RW, MAP_SHARED | MAP_ANONYMOUS, 0) == -EINVAL, 5)?;
    check(mmap(0, PAGE, RW, MAP_PRIVATE, 0) == -ENODEV, 5)?;
    check(mmap(0, PAGE, RW, ANON | MAP_FIXED, 0) == -EPERM, 5)?;
    check(mmap(0, 0, RW, ANON, 0) == -EINVAL, 5)?;
    check(mmap(0, PAGE, RW, ANON, 1) == -EINVAL, 5)?;
    check(mmap(0, 2048 * MIB, RW, ANON, 0) == -ENOMEM, 5)?;
    check(mmap(heap, PAGE, RW, ANON | MAP_FIXED_NOREPLACE, 0) == -EEXIST, 5)?;
    check(munmap(1, PAGE) == -EINVAL, 5)?;
    let end = heap + 3 * PAGE;
    check(brk(1) == end && brk(u64::MAX) == end, 5)?;
    // An area right above the heap: the heap stays one page away from it.
    let above = end + 2 * PAGE;
    check(mmap(above, PAGE, RW, ANON | MAP_FIXED_NOREPLACE, 0) == above as i64, 5)?;
    check(brk(end + 2 * PAGE) == end && brk(end + PAGE) == end + PAGE, 5)?;
    check(munmap(above, PAGE) == 0, 5)?;
    check(filled(heap, PAGE, 1, 0x4b) && brk(heap) == heap, 5)?;
    ok(b"bad requests");

    // 6. The kernel's own store must miss the page too.
    let mut fds = [0i32; 2];
    check(sys::pipe2(&mut fds, 0) == 0, 6)?;
    let (r, w) = (fds[0] as u32, fds[1] as u32);
    check(sys::write(w, b"kept") == 4, 6)?;
    let gone = map(PAGE, RW, 6)?;
    fill(gone, PAGE, 1, 1);
    check(munmap(gone, PAGE) == 0, 6)?;
    check(sys::read_raw(r, gone, 4) == -EFAULT, 6)?;
    let mut buf = [0u8; 8];
    check(sys::read(r, &mut buf) == 4 && buf[..4] == *b"kept", 6)?;
    check(sys::close(r) == 0 && sys::close(w) == 0, 6)?;
    ok(b"a read into unmapped memory gives -EFAULT");

    area_limit()?;
    ok(b"the area limit gives -ENOMEM");

    if !LOUD.load(Relaxed) {
        return Ok(());
    }

    // 8. The child takes pages until only the kernel's reserve is left.
    let eater = status_of(|| {
        let at = mmap(0, 900 * MIB, RW, ANON, 0);
        if at < 0 {
            return 1;
        }
        fill(at as u64, 900 * MIB, PAGE, 1);
        2
    });
    check(eater == KILLED, 8)?;
    let after = map(MIB, RW, 8)?;
    fill(after, MIB, 1, 0x77);
    check(filled(after, MIB, 1, 0x77) && munmap(after, MIB) == 0, 8)?;
    ok(b"a program that eats all memory dies alone");

    // 9. 300 MiB fit once, not twice.
    let forker = status_of(|| {
        let at = mmap(0, 300 * MIB, RW, ANON, 0);
        if at < 0 {
            return 1;
        }
        fill(at as u64, 300 * MIB, PAGE, 0x3c);
        match sys::fork() {
            0 => sys::exit(0),
            e if e == -ENOMEM => {}
            _ => return 2,
        }
        if filled(at as u64, 300 * MIB, PAGE, 0x3c) { 0 } else { 3 }
    });
    check(forker == 0, 9)?;
    ok(b"fork without enough memory gives -ENOMEM");

    let last = status_of(use_all_but_the_reserve);
    check(last == 0, 10)?;
    let after = map(MIB, RW, 10)?;
    fill(after, MIB, 1, 0x78);
    check(filled(after, MIB, 1, 0x78) && munmap(after, MIB) == 0, 10)?;
    ok(b"vfork and exec cannot take the kernel's reserve");
    Ok(())
}

extern "C" fn leave(_: u64) -> ! {
    sys::exit(0)
}

/// Step 10's child: takes every page it may have and stays alive, then tries
/// `vfork` and `execve`, which must both give `-ENOMEM`. Without a check, each
/// `vfork` child that nobody reaps would take a kernel stack from the reserve.
fn use_all_but_the_reserve() -> i32 {
    let mut stack = [0u8; 8 * 1024];
    let envp = [0u64];
    // If this exec works after all, the new program exits with 5.
    let argv = [b"vforktest\0".as_ptr() as u64, b"spin\0".as_ptr() as u64, 0];
    let exec = |path: &[u8]| sys::execve(path.as_ptr() as u64, argv.as_ptr() as u64, envp.as_ptr() as u64);
    // Both once while there is memory: they must work, and they touch the
    // stack pages that they need. No new one can come later.
    let mut status = -1;
    let pid = sys::vfork_run(leave, 0, &mut stack);
    if pid <= 0 || sys::wait4(pid as i32, &mut status, 0) != pid || status != 0 || exec(b"/nope\0") != -ENOENT {
        return 1;
    }
    let at = mmap(0, 900 * MIB, RW, ANON, 0);
    if at < 0 {
        return 2;
    }
    let (start, end) = (at as u64, at as u64 + 900 * MIB);
    fill(start, 300 * MIB, PAGE, 1);
    // A write by this program without a free page would kill it. The kernel
    // reading a path there gives an error instead: `-ENOENT` for the empty
    // path in a new page, `-EFAULT` if there was none.
    let mut page = start + 300 * MIB;
    loop {
        match sys::openat_raw(AT_FDCWD, page, O_RDONLY, 0) {
            e if e == -ENOENT => page += PAGE,
            e if e == -EFAULT => break,
            _ => return 3,
        }
        if page == end {
            return 4;
        }
    }
    if sys::vfork_run(leave, 0, &mut stack) != -ENOMEM {
        return 6;
    }
    if exec(b"/vforktest\0") != -ENOMEM {
        return 7;
    }
    0
}

/// Step 7: single pages, read-only and read-write in turn so that no two
/// become one area, until there are too many. A refused call changes
/// nothing; after an unmap there is room again.
fn area_limit() -> Result<(), u8> {
    let big = map(3 * PAGE, RW, 7)?;
    fill(big, 3 * PAGE, 1, 0x66);
    // Each goes right below the last one.
    let mut lowest = big;
    let mut count = 0;
    let error = loop {
        let prot = if count % 2 == 0 { PROT_READ } else { RW };
        let at = mmap(0, PAGE, prot, ANON, 0);
        if at < 0 {
            break at;
        }
        check(at as u64 == lowest - PAGE, 7)?;
        lowest = at as u64;
        count += 1;
        check(count <= AREA_LIMIT, 7)?;
    };
    check(error == -ENOMEM && count > AREA_LIMIT / 2, 7)?;
    // A cut in the middle of `big` needs one area more, and a new page there
    // two. With one free, the cut alone would work: the old page must
    // survive that too.
    let middle = big + PAGE;
    check(munmap(middle, PAGE) == -ENOMEM, 7)?;
    check(mmap(middle, PAGE, PROT_READ, ANON | MAP_FIXED, 0) == -ENOMEM, 7)?;
    check(munmap(lowest, PAGE) == 0, 7)?;
    check(mmap(middle, PAGE, PROT_READ, ANON | MAP_FIXED, 0) == -ENOMEM, 7)?;
    check(filled(big, 3 * PAGE, 1, 0x66), 7)?;
    // All of them at once, `big` too.
    check(munmap(lowest, big + 3 * PAGE - lowest) == 0, 7)?;
    let again = map(PAGE, RW, 7)?;
    check(filled(again, PAGE, 1, 0) && munmap(again, PAGE) == 0, 7)
}
