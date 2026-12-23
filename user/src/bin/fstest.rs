// SPDX-License-Identifier: GPL-2.0-only
//! Files from user space: `openat`, `read`, `close` and `dup3`, the errors
//! Linux gives for them, what `fork` and `execve` do with fds, and scratch
//! files in `/tmp` with `unlinkat` (M5 plan, Tasks 8-10). Each step prints
//! `fstest: <what> OK`, or `fstest: FAIL step N` and returns N. With
//! `argv[1] == "quiet"` it prints only failures. It must start with only
//! fds 0-2 open. Linux counterpart: none (`tools/testing/selftests` has
//! similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use sys::{
    AT_FDCWD, AT_REMOVEDIR, EACCES, EBADF, EEXIST, EFAULT, EFBIG, EINVAL, EISDIR, EMFILE, ENAMETOOLONG, ENOENT,
    ENOEXEC, ENOSPC, ENOTDIR, Line, MESSAGE_LEN, O_CLOEXEC, O_CREAT, O_DIRECTORY, O_EXCL, O_LARGEFILE, O_NOCTTY,
    O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY, message_byte,
};

/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// The kernel's load address (`kernel.ld`).
const KERNEL_IMAGE: u64 = 0x4008_0000;
const MESSAGE: &[u8] = b"/etc/message\0";
/// How many fds a process can have.
const FD_SLOTS: i64 = 64;

/// Whether to print the OK lines.
static LOUD: AtomicBool = AtomicBool::new(true);

fn ok(what: &[u8]) {
    if LOUD.load(Relaxed) {
        Line::new().push(b"fstest: ").push(what).push(b" OK\n").print();
    }
}

fn check(cond: bool, step: u8) -> Result<(), u8> {
    if cond { Ok(()) } else { Err(step) }
}

/// Opens `path`, which ends in a NUL, from the working directory.
fn open(path: &[u8], flags: u32) -> i64 {
    sys::openat(AT_FDCWD, path, flags, 0)
}

/// `open` works, and so does closing the new fd.
fn opens(path: &[u8], flags: u32) -> bool {
    let fd = open(path, flags);
    fd >= 0 && sys::close(fd as u32) == 0
}

/// Whether reading `n` bytes from `fd` gives the message's bytes from
/// `from` on.
fn reads(fd: u32, from: usize, n: usize) -> bool {
    let mut buf = [0u8; 16];
    sys::read(fd, &mut buf[..n]) == n as i64 && is_message(&buf[..n], from)
}

/// Whether `bytes` are the message's from `from` on.
fn is_message(bytes: &[u8], from: usize) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| b == message_byte(from + i))
}

fn main(args: &sys::Args) -> i32 {
    if args.arg(1) == Some(b"quiet") {
        LOUD.store(false, Relaxed);
    }
    match run() {
        Ok(()) => 0,
        Err(step) => {
            Line::new().push(b"fstest: FAIL step ").num(u64::from(step)).push(b"\n").print();
            i32::from(step)
        }
    }
}

fn run() -> Result<(), u8> {
    open_and_read()?;
    lookups()?;
    fd_numbers()?;
    fork_and_exec()?;
    scratch_files()?;
    scratch_limits()
}

/// Steps 1-4. They leave fd 3 inside the message and fd 4 at its end.
fn open_and_read() -> Result<(), u8> {
    check(open(MESSAGE, O_RDONLY) == 3, 1)?;
    check(reads(3, 0, 5), 1)?;
    ok(b"open and read /etc/message");

    check(open(MESSAGE, O_RDONLY) == 4, 2)?;
    check(reads(4, 0, 3) && reads(3, 5, 3), 2)?;
    ok(b"a second open has its own position");

    let mut at = 3;
    let mut buf = [0u8; 1000];
    loop {
        let n = sys::read(4, &mut buf);
        check(n >= 0, 3)?;
        if n == 0 {
            break;
        }
        check(is_message(&buf[..n as usize], at), 3)?;
        at += n as usize;
    }
    check(at == MESSAGE_LEN && sys::read(4, &mut buf) == 0, 3)?;
    ok(b"read to EOF");

    check(sys::read_raw(3, UNMAPPED, 10) == -EFAULT, 4)?;
    check(sys::read_raw(3, KERNEL_IMAGE, 10) == -EFAULT, 4)?;
    check(reads(3, 8, 10), 4)?;
    ok(b"read into a bad buffer gives -EFAULT, position kept");
    Ok(())
}

/// Steps 5-7.
fn lookups() -> Result<(), u8> {
    for path in [&b"/nope\0"[..], b"/missing/../init\0", b"\0"] {
        check(open(path, O_RDONLY) == -ENOENT, 5)?;
    }
    check(open(b"/init/\0", O_RDONLY) == -ENOTDIR, 5)?;
    check(open(b"/init/../etc\0", O_RDONLY) == -ENOTDIR, 5)?;
    // A name of 256 bytes, one more than `NAME_MAX`.
    let mut name = [b'a'; 258];
    name[0] = b'/';
    name[257] = 0;
    check(open(&name, O_RDONLY) == -ENAMETOOLONG, 5)?;
    // No NUL within `PATH_MAX` bytes.
    let long = [b'/'; 4096];
    check(open(&long, O_RDONLY) == -ENAMETOOLONG, 5)?;
    check(sys::openat_raw(AT_FDCWD, UNMAPPED, O_RDONLY, 0) == -EFAULT, 5)?;
    check(opens(b"//etc/./message\0", O_RDONLY) && opens(b"/../etc/message\0", O_RDONLY), 5)?;
    ok(b"path lookup errors");

    let d = open(b"/etc\0", O_RDONLY);
    let mut buf = [0u8; 4];
    check(d == 5 && sys::read(5, &mut buf) == -EISDIR && sys::close(5) == 0, 6)?;
    check(open(b"/etc\0", O_WRONLY) == -EISDIR, 6)?;
    check(open(MESSAGE, O_DIRECTORY) == -ENOTDIR, 6)?;
    check(open(MESSAGE, O_WRONLY) == -EACCES, 6)?;
    check(open(MESSAGE, O_RDONLY | O_TRUNC) == -EACCES, 6)?;
    for flags in [3, 0x4000_0000, O_CREAT | O_DIRECTORY] {
        check(open(MESSAGE, flags) == -EINVAL, 6)?;
    }
    check(opens(MESSAGE, O_RDONLY | O_LARGEFILE | O_NOCTTY), 6)?;
    ok(b"directories and open flags");

    check(open(b"/etc\0", O_DIRECTORY) == 5, 7)?;
    check(sys::openat(5, b"message\0", O_RDONLY, 0) == 6 && reads(6, 0, 5) && sys::close(6) == 0, 7)?;
    check(opens(b"etc/message\0", O_RDONLY), 7)?;
    check(sys::openat(3, b"x\0", O_RDONLY, 0) == -ENOTDIR, 7)?;
    check(sys::openat(99, b"x\0", O_RDONLY, 0) == -EBADF, 7)?;
    check(sys::openat(99, MESSAGE, O_RDONLY, 0) == 6 && sys::close(6) == 0, 7)?;
    check(sys::close(5) == 0, 7)?;
    ok(b"openat relative to a directory fd");
    Ok(())
}

/// Forks a child that runs `child` and exits with what it returns, waits
/// for it, and gives its exit code; `None` if a call failed or a signal
/// killed it.
fn exit_code_of(child: fn() -> i32) -> Option<i32> {
    let pid = sys::fork();
    if pid == 0 {
        sys::exit(child());
    }
    let mut status = 0i32;
    if pid < 0 || sys::wait4(pid as i32, &mut status, 0) != pid || status & 0xff != 0 {
        return None;
    }
    Some(status >> 8)
}

/// `execve(path, argv, {NULL})`, where `path` ends in a NUL.
fn exec(path: &[u8], argv: u64) -> i64 {
    let envp = [0u64];
    sys::execve(path.as_ptr() as u64, argv, envp.as_ptr() as u64)
}

/// Execs `/cat` with no file names. Returns only if that failed.
fn exec_cat() -> i32 {
    let argv = [c"cat".as_ptr() as u64, 0];
    exec(b"/cat\0", argv.as_ptr() as u64);
    100
}

/// Steps 11-13.
fn fork_and_exec() -> Result<(), u8> {
    check(open(MESSAGE, O_RDONLY) == 3 && reads(3, 0, 2), 11)?;
    let child = exit_code_of(|| if reads(3, 2, 1) && sys::close(1) == 0 { 0 } else { 1 });
    check(child == Some(0) && reads(3, 3, 1) && sys::close(3) == 0, 11)?;
    ok(b"fork shares the open file, not the table");

    let child = exit_code_of(|| {
        if open(MESSAGE, O_CLOEXEC) != 3 || open(MESSAGE, O_RDONLY) != 4 {
            return 1;
        }
        // The lookup comes first, so the bad `argv` does not matter.
        if exec(b"/nope\0", UNMAPPED) != -ENOENT {
            return 2;
        }
        let argv = [0u64];
        let argv = argv.as_ptr() as u64;
        if exec(MESSAGE, argv) != -EACCES || exec(b"/etc\0", argv) != -EACCES {
            return 3;
        }
        // These get past the lookup: one fails on `argv`, and one only when
        // the kernel loads the file, the last step that can fail.
        if exec(b"/cat\0", UNMAPPED) != -EFAULT || exec(b"/junk\0", argv) != -ENOEXEC {
            return 4;
        }
        let mut buf = [0u8; 0];
        if sys::read(3, &mut buf) != 0 || sys::read(4, &mut buf) != 0 { 5 } else { 0 }
    });
    check(child == Some(0), 12)?;
    ok(b"a failed exec keeps every fd");

    let child = exit_code_of(|| {
        if open(MESSAGE, O_CLOEXEC) != 3 || open(MESSAGE, O_CLOEXEC) != 4 {
            return 1;
        }
        exec_cat()
    });
    check(child == Some(0), 13)?;
    let child = exit_code_of(|| if open(MESSAGE, O_RDONLY) == 3 { exec_cat() } else { 1 });
    check(child == Some(2), 13)?;
    ok(b"exec closes close-on-exec fds only");
    Ok(())
}

/// Steps 8-10. They end with only fds 0-2 open.
fn fd_numbers() -> Result<(), u8> {
    let mut buf = [0u8; 1];
    check(sys::write(3, b"x") == -EBADF, 8)?;
    check(sys::close(3) == 0 && sys::close(3) == -EBADF, 8)?;
    check(sys::read(3, &mut buf) == -EBADF, 8)?;
    check(open(MESSAGE, O_RDONLY) == 3, 8)?;
    ok(b"close, and the lowest free fd is reused");

    check(sys::dup3(3, 3, 0) == -EINVAL && sys::dup3(3, 10, 1) == -EINVAL, 9)?;
    check(sys::dup3(99, 10, 0) == -EBADF && sys::dup3(3, 64, 0) == -EBADF, 9)?;
    check(sys::dup3(3, 10, 0) == 10 && reads(10, 0, 5) && reads(3, 5, 5), 9)?;
    // fd 4 is at the end of the file, so now 10 is too.
    check(sys::dup3(4, 10, 0) == 10 && sys::read(10, &mut buf) == 0 && reads(3, 10, 5), 9)?;
    check(sys::close(3) == 0 && sys::close(4) == 0 && sys::close(10) == 0, 9)?;
    ok(b"dup3 shares a position and replaces the target");

    for fd in 3..FD_SLOTS {
        check(open(MESSAGE, O_RDONLY) == fd, 10)?;
    }
    check(open(MESSAGE, O_RDONLY) == -EMFILE, 10)?;
    for fd in 3..FD_SLOTS {
        check(sys::close(fd as u32) == 0, 10)?;
    }
    // A failed open gives its slot back.
    check(open(b"/nope\0", O_RDONLY) == -ENOENT, 10)?;
    check(open(MESSAGE, O_RDONLY) == 3 && sys::close(3) == 0, 10)?;
    ok(b"64 fds, then -EMFILE");
    Ok(())
}

const TMP_A: &[u8] = b"/tmp/a\0";
const SCRATCH: &[u8] = b"scratch\n";

/// `openat(path, flags, mode 0o777)`, where `path` ends in a NUL.
fn create(path: &[u8], flags: u32) -> i64 {
    sys::openat(AT_FDCWD, path, flags | O_CREAT, 0o777)
}

fn unlink(path: &[u8]) -> i64 {
    sys::unlinkat(AT_FDCWD, path, 0)
}

/// Whether one read of up to 16 bytes from `fd` gives exactly `want`.
fn gives(fd: u32, want: &[u8]) -> bool {
    let mut buf = [0xffu8; 16];
    sys::read(fd, &mut buf) == want.len() as i64 && &buf[..want.len()] == want
}

/// Steps 14-16. They end with only fds 0-2 open and nothing in `/tmp`.
fn scratch_files() -> Result<(), u8> {
    check(create(TMP_A, O_EXCL | O_RDWR) == 3 && create(TMP_A, O_EXCL | O_RDWR) == -EEXIST, 14)?;
    check(sys::write(3, SCRATCH) == 8, 14)?;
    check(open(TMP_A, O_RDONLY) == 4 && gives(4, SCRATCH) && gives(4, b""), 14)?;
    // `O_CREAT` opens a file that is there, and keeps what it holds.
    check(create(TMP_A, O_RDONLY) == 5 && gives(5, SCRATCH) && sys::close(5) == 0, 14)?;
    // fd 5 has read nothing yet when fd 6 truncates the file.
    check(open(TMP_A, O_RDONLY) == 5, 14)?;
    check(open(TMP_A, O_WRONLY | O_TRUNC) == 6 && gives(5, b""), 14)?;
    // fd 3 is at byte 8 of the empty file: the gap reads as zeros.
    check(sys::write(3, b"x") == 1 && gives(5, b"\0\0\0\0\0\0\0\0x"), 14)?;
    for fd in 3..7 {
        check(sys::close(fd) == 0, 14)?;
    }
    ok(b"create, write and read back /tmp/a");

    check(open(b"/init\0", O_WRONLY) == -EACCES, 15)?;
    check(open(b"/tmp/../init\0", O_RDWR) == -EACCES, 15)?;
    check(open(b"/tmp/../init\0", O_RDONLY | O_TRUNC) == -EACCES, 15)?;
    check(create(b"/init\0", O_WRONLY) == -EACCES && create(b"/init\0", O_EXCL) == -EEXIST, 15)?;
    check(create(b"/tmp/../x\0", O_WRONLY) == -EACCES && create(b"/etc/new\0", O_WRONLY) == -EACCES, 15)?;
    check(unlink(b"/tmp/../init\0") == -EACCES && unlink(MESSAGE) == -EACCES, 15)?;
    let argv = [0u64];
    check(exec(TMP_A, argv.as_ptr() as u64) == -EACCES, 15)?;
    check(create(b"/tmp/.\0", O_RDWR) == -EISDIR && create(b"/tmp/.\0", O_EXCL) == -EEXIST, 15)?;
    check(create(b"/tmp/new/\0", O_RDWR) == -EISDIR && create(b"/tmp\0", O_RDONLY) == -EISDIR, 15)?;
    check(unlink(b"/tmp/.\0") == -EISDIR && unlink(b"/tmp/\0") == -EISDIR, 15)?;
    check(sys::unlinkat(AT_FDCWD, TMP_A, AT_REMOVEDIR) == -EINVAL, 15)?;
    check(unlink(b"/tmp/nope\0") == -ENOENT && unlink(b"/tmp/nope/\0") == -ENOENT, 15)?;
    check(unlink(b"/tmp/a/\0") == -ENOTDIR && unlink(TMP_A) == 0, 15)?;
    ok(b"the boot files cannot be changed");

    check(create(TMP_A, O_EXCL | O_WRONLY) == 3 && sys::write(3, SCRATCH) == 8, 16)?;
    check(open(TMP_A, O_RDONLY) == 4, 16)?;
    check(unlink(TMP_A) == 0 && open(TMP_A, O_RDONLY) == -ENOENT, 16)?;
    check(create(TMP_A, O_EXCL | O_RDWR) == 5 && gives(5, b""), 16)?;
    check(gives(4, SCRATCH), 16)?;
    check(unlink(TMP_A) == 0, 16)?;
    for fd in 3..6 {
        check(sys::close(fd) == 0, 16)?;
    }
    ok(b"an unlinked file lives while it is open");
    Ok(())
}

/// The path of scratch file `n`, below 17: `/tmp/f0` to `/tmp/f16`.
fn scratch_path(n: u8) -> [u8; 9] {
    let mut path = *b"/tmp/f\0\0\0";
    if n < 10 {
        path[6] = b'0' + n;
    } else {
        path[6] = b'1';
        path[7] = b'0' + (n - 10);
    }
    path
}

/// Step 17. It ends with only fds 0-2 open and nothing in `/tmp`.
fn scratch_limits() -> Result<(), u8> {
    for n in 0..16 {
        check(create(&scratch_path(n), O_EXCL | O_WRONLY) == 3 + i64::from(n), 17)?;
    }
    check(create(&scratch_path(16), O_WRONLY) == -ENOSPC, 17)?;
    // An unlinked file counts until its last fd is closed.
    check(unlink(&scratch_path(0)) == 0 && create(&scratch_path(16), O_WRONLY) == -ENOSPC, 17)?;
    check(sys::close(3) == 0 && create(&scratch_path(16), O_WRONLY) == 3, 17)?;

    let buf = [b's'; 5000];
    // f1 to f4 are fds 4 to 7: 64 KiB each, 256 KiB in all.
    for fd in 4..8 {
        for _ in 0..13 {
            check(sys::write(fd, &buf) == 5000, 17)?;
        }
        check(sys::write(fd, &buf) == 536 && sys::write(fd, &buf) == -EFBIG, 17)?;
    }
    check(sys::write(8, &buf) == -ENOSPC, 17)?;
    // Truncating f1 gives its bytes back.
    check(open(&scratch_path(1), O_WRONLY | O_TRUNC) == 19, 17)?;
    check(sys::write(8, &buf) == 5000 && sys::close(19) == 0, 17)?;

    for n in 1..17 {
        check(unlink(&scratch_path(n)) == 0, 17)?;
    }
    for fd in 3..19 {
        check(sys::close(fd) == 0, 17)?;
    }
    ok(b"/tmp limits give -ENOSPC and -EFBIG");
    Ok(())
}
