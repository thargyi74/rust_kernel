// SPDX-License-Identifier: GPL-2.0-only
//! Files from user space: `openat`, `read`, `close` and `dup3`, the errors
//! Linux gives for them, what `fork` and `execve` do with fds, and scratch
//! files in `/tmp` with `unlinkat` (M5 plan, Tasks 8-10); `newfstatat`,
//! `getdents64`, `chdir` and `getcwd` (M6 plan, Task 13); `fcntl`, `O_APPEND`,
//! `writev` and the small calls (Task 14); hard links, `/dev/null`, `/dev/tty`
//! (Task 18); `lseek`, `readv` and `sendfile` (M7 leftovers plan, Task 2);
//! `mkdirat`, `unlinkat` with `AT_REMOVEDIR`, and `umask` (its Task 3). Each
//! step prints `fstest: <what> OK`, or `fstest: FAIL step N`
//! and returns N. With `argv[1] == "quiet"` it prints only failures; with
//! `load` it says on fd 2 what works, for `loadtest`. It must
//! start with only fds 0-2 open, and nobody else may use `/tmp` meanwhile.
//! Linux counterpart: none
//! (`tools/testing/selftests` has similar checks).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

#[allow(unsafe_code, dead_code)]
#[path = "../sys.rs"]
mod sys;

use sys::{
    AT_EMPTY_PATH, AT_FDCWD, AT_NO_AUTOMOUNT, AT_REMOVEDIR, AT_SYMLINK_NOFOLLOW, EACCES, EAGAIN, EBADF, EBUSY, EEXIST,
    EFAULT, EFBIG, EINVAL, EISDIR, EMFILE, ENAMETOOLONG, ENOENT, ENOEXEC, ENOSPC, ENOSYS, ENOTDIR, ENOTEMPTY, ENXIO,
    ERANGE, ESPIPE,
    F_DUPFD, F_DUPFD_CLOEXEC, F_GETFD, F_GETFL, F_SETFD, F_SETFL, FD_CLOEXEC, Line, MESSAGE_LEN, O_APPEND, O_CLOEXEC,
    O_CREAT, O_DIRECTORY, O_EXCL, O_LARGEFILE, O_NOCTTY, O_NONBLOCK, O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY, SEEK_CUR,
    SEEK_DATA, SEEK_END, SEEK_HOLE, SEEK_SET, Stat, fcntl, lseek, message_byte, piece, piece_mut, readv, sendfile,
    writev,
};

/// Below `TASK_SIZE`, past the program and far below the stack: no area
/// holds it.
const UNMAPPED: u64 = 0x50_0000;
/// The kernel's load address (`kernel.ld`).
const KERNEL_IMAGE: u64 = 0x4008_0000;
const MESSAGE: &[u8] = b"/etc/message\0";
/// How many fds a process can have.
const FD_SLOTS: i64 = 64;


fn ok(what: &[u8]) {
    sys::report_ok(b"fstest", what);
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
    sys::set_mode(args.arg(1));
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
    scratch_limits()?;
    file_information()?;
    directory_lists()?;
    working_directory()?;
    fcntl_commands()?;
    appending()?;
    small_calls()?;
    links_and_null()?;
    seeking()?;
    several_pieces()?;
    sending()?;
    directories()?;
    removed_directory()?;
    long_path()?;
    directory_limit()?;
    file_mask()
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

/// `openat(path, flags, mode 0o777)`, where `path` ends in a NUL. The new file
/// has mode 0644: it never gets an execute bit, and the mask is 022.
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
    check(sys::unlinkat(AT_FDCWD, TMP_A, AT_REMOVEDIR) == -ENOTDIR, 15)?;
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

/// `newfstatat(path, 0)` from the working directory.
fn stat(path: &[u8]) -> Result<Stat, i64> {
    sys::fstatat(AT_FDCWD, path, 0)
}

/// Steps 18 and 19. They end with only fds 0-2 open and nothing in `/tmp`.
fn file_information() -> Result<(), u8> {
    let message = stat(MESSAGE).map_err(|_| 18)?;
    check(message.mode == 0o100_644 && message.nlink == 1 && message.rdev == 0, 18)?;
    check(message.size == MESSAGE_LEN as i64 && message.blocks == 24, 18)?;
    let console = stat(b"/dev/console\0").map_err(|_| 18)?;
    check(console.mode == 0o020_600 && console.rdev == 0x501, 18)?;
    let tmp = stat(b"/tmp\0").map_err(|_| 18)?;
    check(tmp.mode == 0o041_777 && tmp.nlink == 2, 18)?;
    // `/`, its `.`, and the `..` of `/dev`, `/etc` and `/tmp`; and of `/bin`.
    let links = 5 + u32::from(has_bin());
    check(stat(b"/\0").is_ok_and(|root| root.mode == 0o040_755 && root.nlink == links), 18)?;
    let flags = AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH;
    check(sys::fstatat(AT_FDCWD, MESSAGE, flags) == Ok(message), 18)?;
    check(stat(b"/nope\0") == Err(-ENOENT) && stat(b"\0") == Err(-ENOENT), 18)?;
    check(sys::fstatat(AT_FDCWD, MESSAGE, 0x200) == Err(-EINVAL), 18)?;
    check(sys::fstatat_raw(AT_FDCWD, MESSAGE, UNMAPPED, 0) == -EFAULT, 18)?;
    ok(b"newfstatat tells type, size and mode");

    check(open(MESSAGE, O_RDONLY) == 3 && sys::fstat(3) == Ok(message), 19)?;
    check(sys::fstatat(3, b"\0", AT_EMPTY_PATH) == Ok(message), 19)?;
    check(sys::fstatat(AT_FDCWD, b"\0", AT_EMPTY_PATH) == stat(b".\0"), 19)?;
    check(sys::close(3) == 0 && sys::fstat(3) == Err(-EBADF), 19)?;
    check(sys::fstatat(3, b"\0", AT_EMPTY_PATH) == Err(-EBADF), 19)?;
    let mut fds = [0i32; 2];
    check(sys::pipe2(&mut fds, 0) == 0 && fds == [3, 4], 19)?;
    check(sys::fstat(3).is_ok_and(|pipe| pipe.mode == 0o010_600 && pipe.ino == 0), 19)?;
    check(sys::close(3) == 0 && sys::close(4) == 0, 19)?;
    // A new file has a number of its own, and no name after `unlinkat`.
    check(create(TMP_A, O_EXCL | O_WRONLY) == 3 && sys::write(3, SCRATCH) == 8, 19)?;
    let new = sys::fstat(3).map_err(|_| 19)?;
    check(new.size == 8 && new.nlink == 1 && new.mode == 0o100_644, 19)?;
    check([message.ino, console.ino, tmp.ino].iter().all(|&ino| ino != new.ino && ino != 0), 19)?;
    check(message.ino != console.ino && stat(TMP_A) == Ok(new), 19)?;
    check(unlink(TMP_A) == 0 && sys::fstat(3).is_ok_and(|gone| gone.nlink == 0 && gone.ino == new.ino), 19)?;
    check(sys::close(3) == 0, 19)?;
    ok(b"fstat");
    Ok(())
}

/// Whether this is the image with busybox, which has a `/bin`.
fn has_bin() -> bool {
    stat(b"/bin\0").is_ok()
}

/// Where `bin` is in `ROOT_NAMES`.
const BIN: usize = 26;

/// What `/` holds (`xtask/src/initramfs.rs`), after `.` and `..`. The last one
/// is there only in the image with busybox.
const ROOT_NAMES: [&[u8]; BIN + 1] = [
    b".",
    b"..",
    b"dev",
    b"etc",
    b"tmp",
    b"init",
    b"hello",
    b"fault",
    b"undef",
    b"forktest",
    b"spin",
    b"fstest",
    b"cat",
    b"pipetest",
    b"fptest",
    b"memtest",
    b"pie",
    b"vforktest",
    b"sigtest",
    b"smptest",
    b"timetest",
    b"proctest",
    b"ttytest",
    b"vforksmp",
    b"loadtest",
    b"junk",
    b"bin",
];

/// One record of `getdents64`.
struct Entry<'a> {
    ino: u64,
    kind: u8,
    name: &'a [u8],
}

/// The record at the front of `buf`, and the bytes after it. `None` if it is
/// not a well-formed one.
fn split_entry(buf: &[u8]) -> Option<(Entry<'_>, &[u8])> {
    let (ino, _) = buf.split_first_chunk::<8>()?;
    let len = usize::from(u16::from_le_bytes([*buf.get(16)?, *buf.get(17)?]));
    if len % 8 != 0 || len < 24 || len > buf.len() {
        return None;
    }
    let name = &buf[19..len];
    let end = name.iter().position(|&b| b == 0)?;
    // Zeros up to the end: no kernel bytes in the padding.
    if name[end..].iter().any(|&b| b != 0) {
        return None;
    }
    Some((Entry { ino: u64::from_le_bytes(*ino), kind: buf[18], name: &name[..end] }, &buf[len..]))
}

/// Reads the next entry of the directory `fd` into `buf`, which has room for
/// just one short name; `None` at the end, or if something is wrong.
fn next_entry(fd: u32, buf: &mut [u8; 24]) -> Option<Entry<'_>> {
    let n = sys::getdents64(fd, buf);
    if n <= 0 {
        return None;
    }
    split_entry(&buf[..n as usize]).map(|(entry, _)| entry)
}

/// Steps 20 and 21. They end with only fds 0-2 open and nothing in `/tmp`.
fn directory_lists() -> Result<(), u8> {
    check(open(b"/\0", O_DIRECTORY) == 3, 20)?;
    let root = stat(b"/\0").map_err(|_| 20)?;
    let mut seen = [false; ROOT_NAMES.len()];
    let mut buf = [0u8; 100];
    loop {
        let n = sys::getdents64(3, &mut buf);
        check((0..=100).contains(&n), 20)?;
        if n == 0 {
            break;
        }
        let mut rest = &buf[..n as usize];
        while !rest.is_empty() {
            let (entry, after) = split_entry(rest).ok_or(20)?;
            rest = after;
            let i = ROOT_NAMES.iter().position(|&name| name == entry.name).ok_or(20)?;
            check(!seen[i], 20)?;
            seen[i] = true;
            // The first five and `bin` are directories (`DT_DIR`), the others
            // files (`DT_REG`). The root is its own parent.
            check(entry.kind == if i < 5 || i == BIN { 4 } else { 8 }, 20)?;
            check((entry.ino == root.ino) == (i < 2), 20)?;
        }
    }
    check(seen[..BIN].iter().all(|&s| s) && seen[BIN] == has_bin(), 20)?;
    check(sys::getdents64(3, &mut buf) == 0, 20)?;
    check(sys::close(3) == 0 && open(MESSAGE, O_RDONLY) == 3, 20)?;
    check(sys::getdents64(3, &mut buf) == -ENOTDIR && sys::close(3) == 0, 20)?;
    check(sys::getdents64(3, &mut buf) == -EBADF, 20)?;
    ok(b"getdents64 lists every name once");

    for n in 0..5 {
        check(create(&scratch_path(n), O_EXCL | O_WRONLY) == 3 && sys::close(3) == 0, 21)?;
    }
    check(open(b"/tmp\0", O_DIRECTORY) == 3, 21)?;
    check(sys::getdents64(3, &mut buf[..10]) == -EINVAL, 21)?;
    let mut one = [0u8; 24];
    for dots in [&b"."[..], b".."] {
        check(next_entry(3, &mut one).is_some_and(|e| e.name == dots), 21)?;
    }
    // The first file goes while the list stands right behind it.
    check(next_entry(3, &mut one).is_some_and(|e| e.name == b"f0" && e.kind == 8), 21)?;
    check(unlink(&scratch_path(0)) == 0, 21)?;
    for want in [b"f1", b"f2", b"f3", b"f4"] {
        check(next_entry(3, &mut one).is_some_and(|e| e.name == want), 21)?;
    }
    check(sys::getdents64(3, &mut one) == 0 && sys::close(3) == 0, 21)?;
    for n in 1..5 {
        check(unlink(&scratch_path(n)) == 0, 21)?;
    }
    ok(b"removing while listing skips nothing");
    Ok(())
}

/// Whether the working directory's path is `want`, which ends in a NUL.
fn cwd_is(want: &[u8]) -> bool {
    let mut buf = [0xffu8; 16];
    sys::getcwd(&mut buf) == want.len() as i64 && &buf[..want.len()] == want
}

/// Step 22. It ends in `/`.
fn working_directory() -> Result<(), u8> {
    check(cwd_is(b"/\0") && sys::chdir(b"/etc\0") == 0 && cwd_is(b"/etc\0"), 22)?;
    check(opens(b"message\0", O_RDONLY) && opens(b"../etc/message\0", O_RDONLY), 22)?;
    check(open(b"etc/message\0", O_RDONLY) == -ENOENT, 22)?;
    check(sys::getcwd(&mut [0; 3]) == -ERANGE, 22)?;
    check(sys::chdir(b"message\0") == -ENOTDIR && sys::chdir(b"nope\0") == -ENOENT && cwd_is(b"/etc\0"), 22)?;
    let child = exit_code_of(|| {
        if !cwd_is(b"/etc\0") || sys::chdir(b"/tmp\0") != 0 || !cwd_is(b"/tmp\0") { 1 } else { 0 }
    });
    check(child == Some(0) && cwd_is(b"/etc\0"), 22)?;
    check(sys::chdir(b"..\0") == 0 && cwd_is(b"/\0"), 22)?;
    check(sys::chdir(b"..\0") == 0 && cwd_is(b"/\0"), 22)?;
    ok(b"chdir and getcwd");
    Ok(())
}

/// Step 23. It ends with only fds 0-2 open and nothing in `/tmp`.
fn fcntl_commands() -> Result<(), u8> {
    check(open(MESSAGE, O_RDONLY) == 3 && fcntl(3, F_DUPFD_CLOEXEC, 10) == 10, 23)?;
    check(fcntl(3, F_DUPFD_CLOEXEC, 10) == 11 && fcntl(3, F_DUPFD, 10) == 12, 23)?;
    check(fcntl(10, F_GETFD, 0) == 1 && fcntl(12, F_GETFD, 0) == 0 && fcntl(3, F_GETFD, 0) == 0, 23)?;
    // One open file: one position.
    check(reads(3, 0, 5) && reads(11, 5, 5) && reads(12, 10, 5), 23)?;
    check(fcntl(3, F_DUPFD, 64) == -EINVAL && fcntl(3, F_DUPFD, u32::MAX) == -EINVAL, 23)?;
    check(fcntl(3, F_DUPFD, 63) == 63 && fcntl(3, F_DUPFD, 63) == -EMFILE, 23)?;
    for fd in [3, 10, 11, 12, 63] {
        check(sys::close(fd) == 0, 23)?;
    }
    // `cat` exits with 2 if `exec` left an fd open.
    let child = exit_code_of(|| {
        if open(MESSAGE, O_CLOEXEC) == 3 && fcntl(3, F_SETFD, 0) == 0 { exec_cat() } else { 1 }
    });
    check(child == Some(2), 23)?;
    let child = exit_code_of(|| {
        if open(MESSAGE, O_RDONLY) == 3 && fcntl(3, F_SETFD, FD_CLOEXEC) == 0 { exec_cat() } else { 1 }
    });
    check(child == Some(0), 23)?;

    check(create(TMP_A, O_EXCL | O_WRONLY | O_APPEND) == 3 && fcntl(3, F_GETFL, 0) == 0x2_0401, 23)?;
    // Only `O_APPEND` and `O_NONBLOCK` change; the access mode stays.
    check(fcntl(3, F_SETFL, O_RDWR | O_NONBLOCK | O_TRUNC) == 0 && fcntl(3, F_GETFL, 0) == 0x2_0801, 23)?;
    check(sys::close(3) == 0 && unlink(TMP_A) == 0, 23)?;
    let mut fds = [0i32; 2];
    let mut buf = [0u8; 1];
    check(sys::pipe2(&mut fds, 0) == 0 && fds == [3, 4], 23)?;
    check(fcntl(3, F_SETFL, O_NONBLOCK) == 0 && sys::read(3, &mut buf) == -EAGAIN, 23)?;
    check(fcntl(3, F_GETFL, 0) == i64::from(O_NONBLOCK) && fcntl(4, F_GETFL, 0) == i64::from(O_WRONLY), 23)?;
    check(fcntl(3, 99, 0) == -EINVAL && fcntl(5, F_GETFD, 0) == -EBADF && fcntl(5, 99, 0) == -EBADF, 23)?;
    check(sys::close(3) == 0 && sys::close(4) == 0, 23)?;
    ok(b"fcntl");
    Ok(())
}

/// Step 24. It ends with only fds 0-2 open and nothing in `/tmp`.
fn appending() -> Result<(), u8> {
    check(create(TMP_A, O_EXCL | O_WRONLY | O_APPEND) == 3 && open(TMP_A, O_WRONLY | O_APPEND) == 4, 24)?;
    check(sys::write(3, b"one ") == 4 && sys::write(4, b"two ") == 4 && sys::write(3, b"three ") == 6, 24)?;
    // Without the flag fd 5 writes at its own position, 0; with it, at the end.
    check(open(TMP_A, O_WRONLY) == 5 && sys::write(5, b"O") == 1, 24)?;
    check(fcntl(5, F_SETFL, O_APPEND) == 0 && sys::write(5, b"!") == 1, 24)?;
    check(open(TMP_A, O_RDONLY) == 6 && gives(6, b"One two three !"), 24)?;
    for fd in 3..7 {
        check(sys::close(fd) == 0, 24)?;
    }
    check(unlink(TMP_A) == 0, 24)?;
    ok(b"O_APPEND");
    Ok(())
}

/// Step 25. It ends with only fds 0-2 open and nothing in `/tmp`.
fn small_calls() -> Result<(), u8> {
    check(create(TMP_A, O_EXCL | O_RDWR) == 3 && open(TMP_A, O_RDONLY) == 4, 25)?;
    check(writev(3, &[piece(b"ab"), [0, 0], piece(b"cde")]) == 5 && gives(4, b"abcde"), 25)?;
    // The pieces before a bad one are written.
    check(writev(3, &[piece(b"fg"), [UNMAPPED, 4], piece(b"h")]) == 2 && gives(4, b"fg"), 25)?;
    check(writev(3, &[[UNMAPPED, 4], piece(b"h")]) == -EFAULT, 25)?;
    check(writev(3, &[piece(b"h"), [0, 1 << 63]]) == -EINVAL && gives(4, b""), 25)?;
    check(writev(3, &[]) == 0 && writev(3, &[[0, 0]; 1024]) == 0 && writev(3, &[[0, 0]; 1025]) == -EINVAL, 25)?;
    check(writev(4, &[piece(b"x")]) == -EBADF, 25)?;
    check(sys::close(3) == 0 && sys::close(4) == 0 && unlink(TMP_A) == 0, 25)?;

    let mut name = [0xffu8; 390];
    check(sys::uname(&mut name) == 0, 25)?;
    for (i, want) in [&b"Linux"[..], b"(none)", b"7.3.0", b"#1 rust_kernel", b"aarch64", b"(none)"].iter().enumerate() {
        let field = &name[i * 65..][..65];
        check(field.starts_with(want) && field[want.len()..].iter().all(|&b| b == 0), 25)?;
    }
    for nr in sys::NR_GETUID..sys::NR_GETUID + 4 {
        check(sys::syscall3(nr, 0, 0, 0) == 0, 25)?;
    }
    check(sys::syscall3(sys::NR_SET_TID_ADDRESS, 0, 0, 0) == sys::getpid(), 25)?;
    check(sys::syscall3(sys::NR_SYNC, 0, 0, 0) == 0, 25)?;
    // The kernel names the call in one line, not two. Not in the leak self-test,
    // which also runs before busybox: the line would be there already, and hide
    // that busybox itself makes the call.
    if sys::loud() {
        for _ in 0..2 {
            check(sys::syscall3(sys::NR_MEMBARRIER, 0, 0, 0) == -ENOSYS, 25)?;
        }
    }
    ok(b"writev, uname, ids");
    Ok(())
}

/// Steps 26 and 27. They end with only fds 0-2 open.
fn links_and_null() -> Result<(), u8> {
    const LINKS: [&[u8]; 2] = [b"/etc/link-a\0", b"/etc/link-b\0"];
    let link = stat(LINKS[0]).map_err(|_| 26)?;
    check(link.mode == 0o100_644 && link.nlink == 2 && link.size == 7, 26)?;
    check(stat(LINKS[1]) == Ok(link) && stat(MESSAGE).is_ok_and(|m| m.ino != link.ino), 26)?;
    for name in LINKS {
        check(open(name, O_RDONLY) == 3 && gives(3, b"linked\n") && sys::close(3) == 0, 26)?;
    }
    // `/etc` lists both names, with one inode number.
    let mut buf = [0u8; 256];
    check(open(b"/etc\0", O_DIRECTORY) == 3, 26)?;
    let n = sys::getdents64(3, &mut buf);
    check((1..=256).contains(&n) && sys::getdents64(3, &mut [0u8; 256]) == 0 && sys::close(3) == 0, 26)?;
    let mut rest = &buf[..n as usize];
    let mut names = 0;
    while !rest.is_empty() {
        let (entry, after) = split_entry(rest).ok_or(26)?;
        rest = after;
        let linked = entry.name == b"link-a" || entry.name == b"link-b";
        check(linked == (entry.ino == link.ino), 26)?;
        names += u32::from(linked);
    }
    check(names == 2, 26)?;
    ok(b"two names, one file");

    let null = stat(b"/dev/null\0").map_err(|_| 27)?;
    check(null.mode == 0o020_666 && null.rdev == 0x103 && null.nlink == 1, 27)?;
    // As a shell opens it for `> /dev/null`.
    check(create(b"/dev/null\0", O_RDWR | O_TRUNC) == 3, 27)?;
    check(sys::write(3, b"0123456789") == 10 && sys::read(3, &mut [0u8; 4]) == 0, 27)?;
    // It never looks at the bytes, but they must be in user space.
    check(sys::write_raw(3, UNMAPPED, 10) == 10 && sys::write_raw(3, u64::MAX - 5, 10) == -EFAULT, 27)?;
    check(sys::close(3) == 0, 27)?;
    // This program has no terminal of its own, whatever its fds are.
    let tty = stat(b"/dev/tty\0").map_err(|_| 27)?;
    check(tty.mode == 0o020_666 && tty.rdev == 0x500 && open(b"/dev/tty\0", O_RDWR) == -ENXIO, 27)?;
    ok(b"/dev/null");
    Ok(())
}

/// The position of `fd`.
fn at(fd: u32) -> i64 {
    lseek(fd, 0, SEEK_CUR)
}

/// Step 28. It ends with only fds 0-2 open and nothing in `/tmp`.
fn seeking() -> Result<(), u8> {
    let mut buf = [0u8; 16];
    check(open(MESSAGE, O_RDONLY) == 3 && reads(3, 0, 5) && at(3) == 5, 28)?;
    check(lseek(3, 100, SEEK_SET) == 100 && reads(3, 100, 10) && lseek(3, -10, SEEK_CUR) == 100, 28)?;
    check(lseek(3, -3, SEEK_END) == 12_285, 28)?;
    check(sys::read(3, &mut buf) == 3 && is_message(&buf[..3], 12_285), 28)?;
    // An error leaves the position alone.
    check(lseek(3, -1, SEEK_SET) == -EINVAL && lseek(3, 0, 5) == -EINVAL && at(3) == 12_288, 28)?;
    check(lseek(3, 7, SEEK_DATA) == 7 && lseek(3, 7, SEEK_HOLE) == 12_288, 28)?;
    check(lseek(3, 12_288, SEEK_DATA) == -ENXIO, 28)?;
    check(lseek(3, i64::MAX, SEEK_SET) == i64::MAX && sys::read(3, &mut buf) == 0, 28)?;
    check(sys::close(3) == 0 && lseek(3, 0, SEEK_SET) == -EBADF, 28)?;

    // A directory, from its start again.
    let (mut first, mut second) = ([0u8; 256], [0u8; 256]);
    check(open(b"/etc\0", O_DIRECTORY) == 3, 28)?;
    let n = sys::getdents64(3, &mut first);
    check(n > 0 && sys::getdents64(3, &mut second) == 0 && lseek(3, 0, SEEK_SET) == 0, 28)?;
    check(sys::getdents64(3, &mut second) == n && first == second, 28)?;
    check(lseek(3, 0, SEEK_END) == -EINVAL && sys::close(3) == 0, 28)?;

    check(open(b"/dev/null\0", O_RDWR) == 3 && lseek(3, 7, SEEK_SET) == 0 && sys::close(3) == 0, 28)?;
    let mut fds = [0; 2];
    check(sys::pipe2(&mut fds, 0) == 0 && lseek(3, 0, SEEK_SET) == -ESPIPE, 28)?;
    check(lseek(4, 0, SEEK_SET) == -ESPIPE && sys::close(3) == 0 && sys::close(4) == 0, 28)?;

    // A gap reads as zeros.
    let mut whole = [0xffu8; 400];
    check(create(TMP_A, O_EXCL | O_RDWR) == 3 && sys::write(3, b"ab") == 2, 28)?;
    check(lseek(3, 300, SEEK_SET) == 300 && sys::write(3, b"z") == 1 && lseek(3, 0, SEEK_SET) == 0, 28)?;
    check(sys::read(3, &mut whole) == 301 && whole[..2] == *b"ab" && whole[300] == b'z', 28)?;
    check(whole[2..300].iter().all(|&b| b == 0), 28)?;
    // Nothing can be written past the largest file.
    for far in [i64::MAX, 65_536] {
        check(lseek(3, far, SEEK_SET) == far && sys::write(3, b"x") == -EFBIG, 28)?;
        check(sys::read(3, &mut whole) == 0 && at(3) == far && stat(TMP_A).is_ok_and(|s| s.size == 301), 28)?;
    }
    check(sys::close(3) == 0 && unlink(TMP_A) == 0, 28)?;
    ok(b"lseek");
    Ok(())
}

/// Step 29: `readv` from a file. It ends with only fds 0-2 open.
fn several_pieces() -> Result<(), u8> {
    let mut text = [0u8; 16];
    check(open(MESSAGE, O_RDONLY) == 3, 29)?;
    let (a, b) = text.split_at_mut(5);
    check(readv(3, &[piece_mut(a), [0, 0], piece_mut(b)]) == 16 && is_message(&text, 0), 29)?;

    // What arrived before a bad piece counts, and nothing else.
    check(lseek(3, 0, SEEK_SET) == 0, 29)?;
    check(readv(3, &[piece_mut(&mut text[..5]), [UNMAPPED, 4]]) == 5 && at(3) == 5 && is_message(&text[..5], 0), 29)?;
    check(readv(3, &[[UNMAPPED, 4], piece_mut(&mut text)]) == -EFAULT && at(3) == 5, 29)?;
    // A kernel address is seen before anything is read.
    text.fill(0);
    check(readv(3, &[piece_mut(&mut text[..5]), [KERNEL_IMAGE, 4]]) == -EFAULT && at(3) == 5, 29)?;
    check(text == [0; 16], 29)?;
    check(readv(3, &[[0, 0]; 1024]) == 0 && readv(3, &[[0, 0]; 1025]) == -EINVAL, 29)?;
    check(readv(3, &[piece_mut(&mut text), [0, 1 << 63]]) == -EINVAL && at(3) == 5, 29)?;
    check(sys::close(3) == 0 && readv(3, &[]) == -EBADF, 29)?;
    ok(b"readv");
    Ok(())
}

/// Whether the next `n` bytes of `fd` are the message's from `from` on.
fn holds(fd: u32, from: usize, n: usize) -> bool {
    let mut buf = [0u8; 5000];
    sys::read(fd, &mut buf[..n]) == n as i64 && is_message(&buf[..n], from)
}

const TMP_B: &[u8] = b"/tmp/b\0";

/// Step 29 as well: `sendfile` between files. It ends with only fds 0-2 open
/// and nothing in `/tmp`.
fn sending() -> Result<(), u8> {
    check(open(MESSAGE, O_RDONLY) == 3 && create(TMP_A, O_EXCL | O_RDWR) == 4, 29)?;
    check(lseek(3, 10, SEEK_SET) == 10 && sendfile(4, 3, None, 5000) == 5000, 29)?;
    check(at(3) == 5010 && at(4) == 5000, 29)?;
    // With an offset, the input's own position plays no part.
    let mut offset = 12_000;
    check(sendfile(4, 3, Some(&mut offset), 1000) == 288 && offset == 12_288 && at(3) == 5010, 29)?;
    check(sendfile(4, 3, Some(&mut offset), 1000) == 0 && sendfile(4, 3, None, 0) == 0 && at(4) == 5288, 29)?;
    check(lseek(4, 0, SEEK_SET) == 0 && holds(4, 10, 5000) && holds(4, 12_000, 288), 29)?;

    send_errors()?;

    // One open file on both sides: it writes the same bytes to the same place.
    check(lseek(4, 50, SEEK_SET) == 50 && sendfile(4, 4, None, 100) == 100 && at(4) == 150, 29)?;
    check(lseek(4, 0, SEEK_SET) == 0 && holds(4, 10, 5000) && holds(4, 12_000, 288), 29)?;
    // Two opens of one file: its start goes to its end.
    check(open(TMP_A, O_RDONLY) == 5 && sendfile(4, 5, None, 100) == 100 && sys::close(5) == 0, 29)?;
    check(lseek(4, 5288, SEEK_SET) == 5288 && holds(4, 10, 100), 29)?;
    check(sys::read(4, &mut [0u8; 1]) == 0, 29)?;
    ok(b"sendfile");

    check(create(TMP_B, O_EXCL | O_RDWR) == 5 && sys::write(5, &[b'b'; 4096]) == 4096, 29)?;
    check(opposite_directions(), 29)?;
    check((3..6).all(|fd| sys::close(fd) == 0) && unlink(TMP_A) == 0 && unlink(TMP_B) == 0, 29)?;
    ok(b"sendfile in two directions at once");
    Ok(())
}

/// The errors of `sendfile`, with the message on fd 3 and `/tmp/a` on fd 4. No
/// position moves.
fn send_errors() -> Result<(), u8> {
    check(sendfile(3, 3, None, 1) == -EBADF && sendfile(4, 60, None, 1) == -EBADF, 29)?;
    check(sendfile(60, 3, None, 1) == -EBADF, 29)?;
    let mut offset = -1;
    check(sendfile(4, 3, Some(&mut offset), 1) == -EINVAL && offset == -1, 29)?;
    check(sys::sendfile_raw(4, 3, UNMAPPED, 1) == -EFAULT, 29)?;
    check(open(TMP_A, O_WRONLY | O_APPEND) == 5, 29)?;
    check(sendfile(5, 3, None, 1) == -EINVAL && sendfile(4, 5, None, 1) == -EBADF && sys::close(5) == 0, 29)?;
    // Inputs that have no positions.
    let mut fds = [0; 2];
    offset = 0;
    check(sys::pipe2(&mut fds, 0) == 0 && fds == [5, 6] && sys::write(6, b"x") == 1, 29)?;
    check(sendfile(4, 5, None, 1) == -EINVAL && sendfile(4, 5, Some(&mut offset), 1) == -ESPIPE, 29)?;
    check(sys::close(5) == 0 && sys::close(6) == 0, 29)?;
    check(open(b"/etc\0", O_DIRECTORY) == 5 && sendfile(4, 5, None, 1) == -EINVAL && sys::close(5) == 0, 29)?;
    check(at(3) == 5010 && at(4) == 5288, 29)
}

/// Copies from fd `from` to fd `to` again and again, always from the start. Runs
/// on `cpu`.
fn copy_often(cpu: u32, from: u32, to: u32) -> i32 {
    // The leak self-test runs all of this six times.
    let rounds = if sys::loud() { 2000 } else { 200 };
    if sys::sched_setaffinity(1 << cpu) != 0 {
        return 1;
    }
    for _ in 0..rounds {
        // The other child does the same, so each position may be anywhere up to
        // 8,192 a moment later.
        if lseek(from, 0, SEEK_SET) != 0 || lseek(to, 0, SEEK_SET) != 0 {
            return 2;
        }
        if !(0..=4096).contains(&sendfile(to, from, None, 4096)) {
            return 3;
        }
    }
    0
}

/// Two children share the open files on fds 4 and 5, and copy in opposite
/// directions, on two CPUs if there are two. If each held one file and waited
/// for the other one, they would never end.
fn opposite_directions() -> bool {
    let usable = sys::sched_getaffinity();
    if usable == 0 {
        return false;
    }
    let others = usable & (usable - 1);
    let cpus = [usable, if others != 0 { others } else { usable }].map(|mask| mask.trailing_zeros());
    let start = sys::read_cntvct();
    let mut pids = [0; 2];
    for (pid, (cpu, from, to)) in pids.iter_mut().zip([(cpus[0], 4, 5), (cpus[1], 5, 4)]) {
        *pid = sys::fork();
        if *pid == 0 {
            sys::exit(copy_often(cpu, from, to));
        }
    }
    pids.into_iter().all(|pid| ends_well(pid, start))
}

/// Whether child `pid` ends with exit code 0, within 20 seconds after `start`. A
/// child that waits for a lock cannot be killed, so this one never waits for it
/// without a limit.
fn ends_well(pid: i64, start: u64) -> bool {
    if pid <= 0 {
        return false;
    }
    let mut status = -1;
    loop {
        match sys::wait4(pid as i32, &mut status, sys::WNOHANG) {
            0 if sys::ms_since(start) < sys::patience(20_000) => {
                sys::nanosleep(0, 1_000_000, &mut [0; 2]);
            }
            reaped => return reaped == pid && status == 0,
        }
    }
}

const DIR_D: &[u8] = b"/tmp/d\0";
const DIR_E: &[u8] = b"/tmp/d/e\0";

/// `mkdirat(path, mode 0o777)`, where `path` ends in a NUL.
fn mkdir(path: &[u8]) -> i64 {
    sys::mkdirat(AT_FDCWD, path, 0o777)
}

fn rmdir(path: &[u8]) -> i64 {
    sys::unlinkat(AT_FDCWD, path, AT_REMOVEDIR)
}

/// Whether `path` is a directory with the rights `mode` and `nlink` links.
fn is_dir(path: &[u8], mode: u32, nlink: u32) -> bool {
    stat(path).is_ok_and(|dir| dir.mode == (0o040_000 | mode) && dir.nlink == nlink)
}

/// Step 30. It ends in `/`, with only fds 0-2 open and nothing in `/tmp`.
fn directories() -> Result<(), u8> {
    check(mkdir(DIR_D) == 0 && is_dir(DIR_D, 0o755, 2) && is_dir(b"/tmp\0", 0o1777, 3), 30)?;
    // Of the bits above the rights, only the sticky one counts.
    check(sys::mkdirat(AT_FDCWD, b"/tmp/d/e/\0", 0o7700) == 0, 30)?;
    check(is_dir(DIR_E, 0o1700, 2) && is_dir(DIR_D, 0o755, 3) && is_dir(b"/tmp\0", 0o1777, 3), 30)?;
    for path in [DIR_D, MESSAGE, b"/\0", b"/tmp/.\0", b"/tmp/d/..\0"] {
        check(mkdir(path) == -EEXIST, 30)?;
    }
    check(mkdir(b"/new\0") == -EACCES && mkdir(b"/etc/new\0") == -EACCES, 30)?;
    check(mkdir(b"/tmp/nope/x\0") == -ENOENT && mkdir(b"/init/x\0") == -ENOTDIR && mkdir(b"\0") == -ENOENT, 30)?;

    check(rmdir(DIR_D) == -ENOTEMPTY && rmdir(b"/tmp/d/..\0") == -ENOTEMPTY, 30)?;
    check(rmdir(b"/tmp/d/.\0") == -EINVAL && rmdir(b"/\0") == -EBUSY && rmdir(b"/tmp/nope\0") == -ENOENT, 30)?;
    check(rmdir(b"/tmp\0") == -EACCES && rmdir(b"/etc\0") == -EACCES, 30)?;
    check(unlink(DIR_D) == -EISDIR && unlink(b"/tmp/d/\0") == -EISDIR, 30)?;
    check(sys::unlinkat(AT_FDCWD, DIR_E, AT_REMOVEDIR | 1) == -EINVAL, 30)?;

    // A file in it.
    check(create(b"/tmp/d/f\0", O_EXCL | O_RDWR) == 3 && sys::close(3) == 0, 30)?;
    check(opens(b"/tmp/d/e/../f\0", O_RDONLY) && rmdir(b"/tmp/d/f\0") == -ENOTDIR, 30)?;
    check(unlink(b"/tmp/d/f\0") == 0, 30)?;

    let tmp = stat(b"/tmp\0").map_err(|_| 30)?.ino;
    let mut one = [0u8; 24];
    check(open(DIR_D, O_DIRECTORY) == 3 && next_entry(3, &mut one).is_some_and(|e| e.name == b"."), 30)?;
    check(next_entry(3, &mut one).is_some_and(|e| e.name == b".." && e.ino == tmp), 30)?;
    check(next_entry(3, &mut one).is_some_and(|e| e.name == b"e" && e.kind == 4), 30)?;
    check(sys::getdents64(3, &mut one) == 0 && sys::close(3) == 0, 30)?;

    // Inside a directory that is removed, while its parent is still there. A
    // new one with the same name is another one.
    check(sys::chdir(DIR_E) == 0 && cwd_is(DIR_E) && rmdir(DIR_E) == 0 && mkdir(DIR_E) == 0, 30)?;
    check(sys::getcwd(&mut [0; 16]) == -ENOENT && mkdir(b"x\0") == -ENOENT, 30)?;
    check(sys::chdir(b"..\0") == 0 && cwd_is(DIR_D) && sys::chdir(b"/\0") == 0, 30)?;
    check(rmdir(b"/tmp/d/e/\0") == 0 && rmdir(DIR_D) == 0 && is_dir(b"/tmp\0", 0o1777, 2), 30)?;
    ok(b"mkdir and rmdir");
    Ok(())
}

/// Step 30 as well: a child is in `/tmp/d/e` while this program removes both
/// directories. It ends with only fds 0-2 open and nothing in `/tmp`.
fn removed_directory() -> Result<(), u8> {
    let (mut ready, mut gone) = ([0; 2], [0; 2]);
    check(mkdir(DIR_D) == 0 && mkdir(DIR_E) == 0, 30)?;
    check(sys::pipe2(&mut ready, 0) == 0 && ready == [3, 4], 30)?;
    check(sys::pipe2(&mut gone, 0) == 0 && gone == [5, 6], 30)?;
    let child = sys::fork();
    if child == 0 {
        sys::exit(stay_inside());
    }
    // So a child that ends too early ends the read.
    check(child > 0 && sys::close(4) == 0, 30)?;
    let inside = sys::read(3, &mut [0; 1]) == 1;
    let removed = rmdir(DIR_E) == 0 && rmdir(DIR_D) == 0;
    let told = sys::write(6, b"g") == 1;
    let mut status = -1;
    let ended = sys::wait4(child as i32, &mut status, 0) == child && status == 0;
    check(inside && removed && told && ended, 30)?;
    check([3, 5, 6].into_iter().all(|fd| sys::close(fd) == 0), 30)?;
    ok(b"a removed directory leads nowhere");
    Ok(())
}

/// The child of [`removed_directory`]. Its exit code says what is wrong.
fn stay_inside() -> i32 {
    let mut buf = [0u8; 100];
    let inside = sys::chdir(DIR_E) == 0 && cwd_is(DIR_E) && open(b".\0", O_DIRECTORY) == 7;
    if !inside || sys::write(4, b"r") != 1 || sys::read(5, &mut buf[..1]) != 1 {
        return 1;
    }
    if sys::getcwd(&mut buf) != -ENOENT {
        return 2;
    }
    if create(b"x\0", O_RDWR) != -ENOENT || mkdir(b"y\0") != -ENOENT {
        return 3;
    }
    if sys::getdents64(7, &mut buf) != -ENOENT {
        return 4;
    }
    // Its parent is gone too, and the root is not its parent.
    if stat(b"..\0") != Err(-ENOENT) || sys::chdir(b"..\0") != -ENOENT || open(b"../init\0", O_RDONLY) != -ENOENT {
        return 5;
    }
    if !stat(b".\0").is_ok_and(|dir| dir.nlink == 0) || !sys::fstat(7).is_ok_and(|dir| dir.nlink == 0) {
        return 6;
    }
    if sys::chdir(b"/\0") == 0 && cwd_is(b"/\0") { 0 } else { 7 }
}

/// Step 30 as well: `getcwd` gives at most `PATH_MAX` bytes, the NUL included,
/// however large the buffer is. It ends in `/`, with nothing in `/tmp`.
fn long_path() -> Result<(), u8> {
    let mut name = [b'n'; 256];
    name[255] = 0;
    let mut buf = [0xffu8; 8192];
    check(sys::chdir(b"/tmp\0") == 0, 30)?;
    for _ in 0..15 {
        check(mkdir(&name) == 0 && sys::chdir(&name) == 0, 30)?;
    }
    // `/tmp`, 15 names with their slashes, and the NUL.
    check(sys::getcwd(&mut buf) == 3845 && buf.starts_with(b"/tmp/nn") && buf[3843..3845] == *b"n\0", 30)?;
    check(mkdir(&name) == 0 && sys::chdir(&name) == 0 && sys::getcwd(&mut buf) == -ENAMETOOLONG, 30)?;
    for _ in 0..16 {
        check(sys::chdir(b"..\0") == 0 && rmdir(&name) == 0, 30)?;
    }
    check(cwd_is(b"/tmp\0") && sys::chdir(b"/\0") == 0, 30)?;
    ok(b"getcwd gives at most 4,096 bytes");
    Ok(())
}

/// The path of directory `n`, below 100: `/tmp/n00` to `/tmp/n99`.
fn dir_path(n: u8) -> [u8; 9] {
    let mut path = *b"/tmp/n00\0";
    path[6] += n / 10;
    path[7] += n % 10;
    path
}

/// Step 31. It ends with only fds 0-2 open and nothing in `/tmp`.
fn directory_limit() -> Result<(), u8> {
    for n in 0..64 {
        check(mkdir(&dir_path(n)) == 0, 31)?;
    }
    check(mkdir(&dir_path(64)) == -ENOSPC && mkdir(&dir_path(63)) == -EEXIST, 31)?;
    // A removed directory counts until its last fd is closed.
    check(open(&dir_path(0), O_DIRECTORY) == 3 && rmdir(&dir_path(0)) == 0, 31)?;
    check(mkdir(&dir_path(64)) == -ENOSPC && sys::close(3) == 0 && mkdir(&dir_path(64)) == 0, 31)?;
    for n in 1..65 {
        check(rmdir(&dir_path(n)) == 0, 31)?;
    }
    check(mkdir(&dir_path(0)) == 0 && rmdir(&dir_path(0)) == 0, 31)?;
    ok(b"64 directories, then -ENOSPC");
    Ok(())
}

/// Step 32. It ends with the mask as it was, only fds 0-2 open and nothing in
/// `/tmp`.
fn file_mask() -> Result<(), u8> {
    check(sys::umask(0o077) == 0o022, 32)?;
    check(create(TMP_A, O_EXCL | O_WRONLY) == 3 && sys::close(3) == 0 && mkdir(DIR_D) == 0, 32)?;
    check(stat(TMP_A).is_ok_and(|file| file.mode == 0o100_600) && is_dir(DIR_D, 0o700, 2), 32)?;
    // A child starts with the mask, and changes only its own.
    check(exit_code_of(|| i32::from(sys::umask(0) != 0o077 || sys::umask(0) != 0)) == Some(0), 32)?;
    // Only the rights count.
    check(sys::umask(0o7022) == 0o077 && sys::umask(0o022) == 0o022, 32)?;
    check(unlink(TMP_A) == 0 && rmdir(DIR_D) == 0, 32)?;
    ok(b"umask");
    Ok(())
}
