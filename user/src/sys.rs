// SPDX-License-Identifier: GPL-2.0-only
//! The system calls and the start-up code of every user program. Only this
//! file and the one of each architecture beside it, `sys/<arch>.rs`, may use
//! `unsafe` (`cargo xtask test` checks this). Linux counterpart: nolibc,
//! `tools/include/nolibc/sys.h` (`_sys_exit` at `:342-346`); the stack the
//! kernel builds is read as nolibc's `_start_c` reads it
//! (`tools/include/nolibc/crt.h`).

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The numbers, the registers and the assembly of this architecture.
#[cfg(target_arch = "aarch64")]
#[path = "sys/aarch64.rs"]
mod arch;
pub use arch::*;

/// Only the kernel of the scenario `gate` has this one, for `vforksmp`
/// (`kernel/src/kernel/sched/gate.rs`).
pub const NR_GATE: u64 = 0x6761_7465;
/// Only the kernel of the scenario `reserve-smp` has this one, for `memtest`
/// (`kernel/src/mm/reserve_test.rs`).
pub const NR_RESERVE: u64 = 0x7265_7376;

/// Error numbers (`errno-base.h:6-36`, `errno.h:8`, `:79`).
pub const EPERM: i64 = 1;
pub const ENOENT: i64 = 2;
pub const ESRCH: i64 = 3;
pub const EINTR: i64 = 4;
pub const EIO: i64 = 5;
pub const ENXIO: i64 = 6;
pub const ENOEXEC: i64 = 8;
pub const EBADF: i64 = 9;
pub const ECHILD: i64 = 10;
pub const EAGAIN: i64 = 11;
pub const ENOMEM: i64 = 12;
pub const EACCES: i64 = 13;
pub const EFAULT: i64 = 14;
pub const EBUSY: i64 = 16;
pub const EEXIST: i64 = 17;
pub const ENODEV: i64 = 19;
pub const ENOTDIR: i64 = 20;
pub const EISDIR: i64 = 21;
pub const EINVAL: i64 = 22;
pub const EMFILE: i64 = 24;
pub const ENOTTY: i64 = 25;
pub const EFBIG: i64 = 27;
pub const ENOSPC: i64 = 28;
pub const ESPIPE: i64 = 29;
pub const EPIPE: i64 = 32;
pub const ERANGE: i64 = 34;
pub const ENAMETOOLONG: i64 = 36;
pub const ENOSYS: i64 = 38;
pub const ENOTEMPTY: i64 = 39;
pub const EOPNOTSUPP: i64 = 95;

/// `openat`'s flags (`include/uapi/asm-generic/fcntl.h:18-66`). `O_DIRECTORY`
/// and `O_LARGEFILE` are in the architecture's file.
pub const O_RDONLY: u32 = 0;
pub const O_WRONLY: u32 = 1;
pub const O_RDWR: u32 = 2;
pub const O_CREAT: u32 = 0x40;
pub const O_EXCL: u32 = 0x80;
pub const O_NOCTTY: u32 = 0x100;
pub const O_TRUNC: u32 = 0x200;
pub const O_APPEND: u32 = 0x400;
pub const O_NONBLOCK: u32 = 0x800;
pub const O_CLOEXEC: u32 = 0x8_0000;
/// As a directory fd: the working directory (`linux/fcntl.h:106`).
pub const AT_FDCWD: i32 = -100;
/// `unlinkat`'s flag: remove a directory (`linux/fcntl.h:181`).
pub const AT_REMOVEDIR: u32 = 0x200;
/// What `lseek` counts from (`linux/fs.h:52-56`).
pub const SEEK_SET: u32 = 0;
pub const SEEK_CUR: u32 = 1;
pub const SEEK_END: u32 = 2;
pub const SEEK_DATA: u32 = 3;
pub const SEEK_HOLE: u32 = 4;
/// `newfstatat`'s flags (`linux/fcntl.h:133-139`).
pub const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
pub const AT_NO_AUTOMOUNT: u32 = 0x800;
pub const AT_EMPTY_PATH: u32 = 0x1000;

/// `fcntl`'s commands (`asm-generic/fcntl.h:110-114`, `linux/fcntl.h:30`),
/// and the one flag of an fd.
pub const F_DUPFD: u32 = 0;
pub const F_GETFD: u32 = 1;
pub const F_SETFD: u32 = 2;
pub const F_GETFL: u32 = 3;
pub const F_SETFL: u32 = 4;
pub const F_DUPFD_CLOEXEC: u32 = 1030;
pub const FD_CLOEXEC: u32 = 1;

/// The terminal's `ioctl`s (`asm-generic/ioctls.h:20-40`). `TIOCSTI`, which
/// types into a terminal, is one that the kernel must refuse.
pub const TCGETS: u32 = 0x5401;
pub const TCSETS: u32 = 0x5402;
pub const TCSETSF: u32 = 0x5404;
pub const TIOCSCTTY: u32 = 0x540e;
pub const TIOCGPGRP: u32 = 0x540f;
pub const TIOCSPGRP: u32 = 0x5410;
pub const TIOCSTI: u32 = 0x5412;
pub const TIOCGWINSZ: u32 = 0x5413;
/// Flags in `c_lflag` (`asm-generic/termbits.h:127-135`).
pub const ISIG: u32 = 1;
pub const ICANON: u32 = 2;
pub const ECHO: u32 = 8;
pub const TOSTOP: u32 = 0x100;

/// `poll`'s events (`asm-generic/poll.h:6-11`).
pub const POLLIN: i16 = 1;
pub const POLLOUT: i16 = 4;
pub const POLLERR: i16 = 8;
pub const POLLHUP: i16 = 0x10;
pub const POLLNVAL: i16 = 0x20;

/// `mmap`'s rights and flags (`asm-generic/mman-common.h:10-31`,
/// `linux/mman.h:17-18`).
pub const PROT_NONE: i32 = 0;
pub const PROT_READ: i32 = 1;
pub const PROT_WRITE: i32 = 2;
pub const PROT_EXEC: i32 = 4;
pub const MAP_SHARED: i32 = 1;
pub const MAP_PRIVATE: i32 = 2;
pub const MAP_FIXED: i32 = 0x10;
pub const MAP_ANONYMOUS: i32 = 0x20;
pub const MAP_FIXED_NOREPLACE: i32 = 0x10_0000;

/// Keys of the auxiliary vector (`uapi/linux/auxvec.h:11-17`).
pub const AT_PHDR: u64 = 3;
pub const AT_PHNUM: u64 = 5;
pub const AT_ENTRY: u64 = 9;

/// The length of `/etc/message`.
pub const MESSAGE_LEN: usize = 12_288;

/// Byte `i` of `/etc/message` (`xtask/src/initramfs.rs`).
pub fn message_byte(i: usize) -> u8 {
    if i % 64 == 63 { b'\n' } else { b'a' + (i % 26) as u8 }
}

/// The signal a child sends its parent at exit (`signal.h:28`); `fork` is
/// `clone(SIGCHLD)`.
pub const SIGCHLD: u64 = 17;
/// More signals (`signal.h:11-46`). `SIGCHLD` is a `u64`, because it is also
/// a `clone` flag word.
pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGTRAP: i32 = 5;
pub const SIGKILL: i32 = 9;
pub const SIGUSR1: i32 = 10;
pub const SIGSEGV: i32 = 11;
pub const SIGUSR2: i32 = 12;
pub const SIGPIPE: i32 = 13;
pub const SIGTERM: i32 = 15;
pub const SIGCONT: i32 = 18;
pub const SIGSTOP: i32 = 19;
pub const SIGTSTP: i32 = 20;
pub const SIGTTIN: i32 = 21;
pub const SIGTTOU: i32 = 22;
/// The two handlers that are not addresses, and how `sigprocmask` changes
/// the mask (`signal-defs.h:71-89`).
pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;
pub const SIG_BLOCK: i32 = 0;
pub const SIG_UNBLOCK: i32 = 1;
pub const SIG_SETMASK: i32 = 2;
/// `sa_flags` (`signal-defs.h:30-65`; `SA_RESTORER`: `asm/signal.h:21`).
pub const SA_NOCLDSTOP: u64 = 1;
pub const SA_NOCLDWAIT: u64 = 2;
pub const SA_SIGINFO: u64 = 4;
pub const SA_RESTORER: u64 = 0x0400_0000;
pub const SA_RESTART: u64 = 0x1000_0000;
pub const SA_NODEFER: u64 = 0x4000_0000;
pub const SA_RESETHAND: u64 = 0x8000_0000;
/// More `clone` flags (`uapi/linux/sched.h:11-17`), and the ones that
/// `vfork` uses.
pub const CLONE_VM: u64 = 0x100;
pub const CLONE_FS: u64 = 0x200;
pub const CLONE_VFORK: u64 = 0x4000;
pub const VFORK: u64 = CLONE_VM | CLONE_VFORK | SIGCHLD;
/// `wait4`'s options: do not sleep, and report children that stopped or that
/// go on (`wait.h:5-9`).
pub const WNOHANG: i32 = 1;
pub const WUNTRACED: i32 = 2;
pub const WCONTINUED: i32 = 8;
/// The wait status of a child that goes on after a stop.
pub const CONTINUED: i32 = 0xffff;

/// `reboot`'s magic numbers and its power-off command
/// (`uapi/linux/reboot.h:9-10`, `:33`).
pub const LINUX_REBOOT_MAGIC1: u32 = 0xfee1_dead;
pub const LINUX_REBOOT_MAGIC2: u32 = 672_274_793;
pub const LINUX_REBOOT_CMD_POWER_OFF: u32 = 0x4321_fedc;

extern "C" fn start(sp: *const u64) -> ! {
    exit(crate::main(&Args { sp }))
}

/// The arguments and environment on the stack the kernel built: `argc` at
/// `sp`, then the `argv` pointers and a NULL, then the `envp` pointers and
/// a NULL (`fs/binfmt_elf.c`, `create_elf_tables`).
pub struct Args {
    sp: *const u64,
}

impl Args {
    /// The word `i` words above `sp`.
    fn word(&self, i: usize) -> u64 {
        // SAFETY: the kernel built the table at `sp` before the first
        // instruction ran, and nothing writes it: `argc`, `argc + 1` argv
        // words, the envp words up to their NULL and the auxv pairs up to
        // `AT_NULL` all lie above `sp`, and callers read only those (`arg`
        // checks `argc`, `env` and `aux` stop at the end). The stack memory stays mapped for the life of the program.
        unsafe { self.sp.add(i).read() }
    }

    /// `argc`.
    pub fn argc(&self) -> usize {
        self.word(0) as usize
    }

    /// `argv[i]` without its NUL, or `None` past the end.
    pub fn arg(&self, i: usize) -> Option<&'static [u8]> {
        if i >= self.argc() {
            return None;
        }
        Some(c_str(self.word(1 + i)))
    }

    /// Writes `byte`, which is not 0, over each byte of `argv[i]`; nothing past
    /// the end. Do not use a slice from [`arg`](Self::arg) for the same `i`.
    pub fn overwrite(&self, i: usize, byte: u8) {
        if i >= self.argc() {
            return;
        }
        let mut p = self.word(1 + i) as *mut u8;
        // SAFETY: as in `c_str`, the pointer leads to a NUL-terminated string on
        // the stack, which is writable, and the loop ends at the NUL. Callers
        // hold no slice of this string, so nothing aliases it.
        unsafe {
            while p.read_volatile() != 0 {
                p.write_volatile(byte);
                p = p.add(1);
            }
        }
    }

    /// `envp[i]` without its NUL, or `None` past the end.
    pub fn env(&self, i: usize) -> Option<&'static [u8]> {
        let first = 1 + self.argc() + 1;
        for k in 0..=i {
            if self.word(first + k) == 0 {
                return None;
            }
        }
        Some(c_str(self.word(first + i)))
    }

    /// The value of `key` in the auxiliary vector, the key and value pairs
    /// after `envp`'s NULL, up to `AT_NULL`.
    pub fn aux(&self, key: u64) -> Option<u64> {
        let mut at = 1 + self.argc() + 1;
        while self.word(at) != 0 {
            at += 1;
        }
        at += 1;
        while self.word(at) != 0 {
            if self.word(at) == key {
                return Some(self.word(at + 1));
            }
            at += 2;
        }
        None
    }
}

/// The NUL-terminated string at `addr`, without the NUL.
fn c_str(addr: u64) -> &'static [u8] {
    let p = addr as *const u8;
    let mut len = 0;
    // SAFETY: `addr` is an `argv` or `envp` pointer the kernel wrote; it
    // points at a NUL-terminated string on the stack, which stays mapped
    // for the life of the program. Nothing changes it but `overwrite`, whose
    // callers hold no slice of it. So the bytes up to the NUL can be read and
    // borrowed for `'static`.
    unsafe {
        while p.add(len).read() != 0 {
            len += 1;
        }
        core::slice::from_raw_parts(p, len)
    }
}

/// `fork()` as nolibc makes it, `clone(SIGCHLD, 0, 0, 0, 0)`
/// (`tools/include/nolibc/sys.h`): the child's PID in the parent, 0 in the
/// child, or a negative errno.
pub fn fork() -> i64 {
    clone(SIGCHLD)
}

/// `clone(flags, 0, 0, 0, 0)`, for any flags.
pub fn clone(flags: u64) -> i64 {
    syscall6(NR_CLONE, [flags, 0, 0, 0, 0, 0])
}

/// `wait4(pid, status, options, NULL)`: the reaped child's PID, 0 (with
/// `WNOHANG`), or a negative errno. `status` may be any address: it is
/// only handed to the kernel.
pub fn wait4(pid: i32, status: *mut i32, options: i32) -> i64 {
    syscall6(NR_WAIT4, [pid as i64 as u64, status as u64, options as i64 as u64, 0, 0, 0])
}

/// The wait status of a child that signal `sig` stopped.
pub const fn stopped_by(sig: i32) -> i32 {
    (sig << 8) | 0x7f
}

/// `execve(filename, argv, envp)`, with every argument a plain address (a
/// NUL-ended string, and two NULL-ended arrays of string addresses), so a
/// program can hand the kernel bad ones. Returns only on an error.
pub fn execve(filename: u64, argv: u64, envp: u64) -> i64 {
    syscall6(NR_EXECVE, [filename, argv, envp, 0, 0, 0])
}

/// `reboot(magic1, magic2, cmd, arg)`: with the right magic numbers and
/// `LINUX_REBOOT_CMD_POWER_OFF` it does not return; otherwise a negative
/// errno.
pub fn reboot(magic1: u32, magic2: u32, cmd: u32, arg: u64) -> i64 {
    syscall6(NR_REBOOT, [magic1 as u64, magic2 as u64, cmd as u64, arg, 0, 0])
}

/// `sched_yield()`: gives up the rest of the time slice; 0.
pub fn sched_yield() -> i64 {
    syscall6(NR_SCHED_YIELD, [0; 6])
}

/// `sched_setaffinity(0, 8, &mask)`: from now on this program runs only on the
/// CPUs whose bits are set. 0, or a negative errno.
pub fn sched_setaffinity(mask: u64) -> i64 {
    syscall3(NR_SCHED_SETAFFINITY, 0, 8, (&raw const mask) as u64)
}

/// `sched_getaffinity(0, 8, &mask)`: the CPUs that this program may use; 0 if
/// the call does not give 8 bytes.
pub fn sched_getaffinity() -> u64 {
    let mut mask = 0u64;
    let len = syscall3(NR_SCHED_GETAFFINITY, 0, 8, (&raw mut mask) as u64);
    if len == 8 { mask } else { 0 }
}

/// `getcpu(&cpu, NULL, NULL)`: the CPU that runs this program, or a negative
/// errno.
pub fn getcpu() -> i64 {
    let mut cpu = -1i32;
    let error = syscall3(NR_GETCPU, (&raw mut cpu) as u64, 0, 0);
    if error == 0 { i64::from(cpu) } else { error }
}

/// `getpid()`.
pub fn getpid() -> i64 {
    syscall6(NR_GETPID, [0; 6])
}

/// `getppid()`.
pub fn getppid() -> i64 {
    syscall6(NR_GETPPID, [0; 6])
}

/// `kill(pid, sig)`: 0, or a negative errno.
pub fn kill(pid: i32, sig: i32) -> i64 {
    syscall3(NR_KILL, pid as u64, sig as u64, 0)
}

/// `tkill(pid, sig)`: 0, or a negative errno.
pub fn tkill(pid: i32, sig: i32) -> i64 {
    syscall3(NR_TKILL, pid as u64, sig as u64, 0)
}

/// `setpgid(pid, pgid)`: 0, or a negative errno.
pub fn setpgid(pid: i32, pgid: i32) -> i64 {
    syscall3(NR_SETPGID, pid as u64, pgid as u64, 0)
}

/// `getpgid(pid)`: its process group, or a negative errno.
pub fn getpgid(pid: i32) -> i64 {
    syscall3(NR_GETPGID, pid as u64, 0, 0)
}

/// `getsid(pid)`: its session, or a negative errno.
pub fn getsid(pid: i32) -> i64 {
    syscall3(NR_GETSID, pid as u64, 0, 0)
}

/// `setsid()`: the new session, or a negative errno.
pub fn setsid() -> i64 {
    syscall3(NR_SETSID, 0, 0, 0)
}

/// The bit of signal `sig` in a signal set.
pub const fn sigbit(sig: i32) -> u64 {
    1 << (sig - 1)
}

/// `rt_sigaction` with the kernel's 32-byte `struct sigaction`: handler,
/// flags, restorer and mask. 0, or a negative errno.
pub fn sigaction_raw(sig: i32, action: &[u64; 4]) -> i64 {
    syscall6(NR_RT_SIGACTION, [sig as u64, action.as_ptr() as u64, 0, 8, 0, 0])
}

/// A signal handler: the signal, and with `SA_SIGINFO` the addresses of its
/// `siginfo_t`, which starts the signal frame, and of its `ucontext` (else 0).
pub type Handler = extern "C" fn(i32, u64, u64);

/// `sigaction` as the C library makes it: `handler` is a [`Handler`]'s
/// address, `SIG_DFL` or `SIG_IGN`, and a handler returns through our
/// `__restore_rt`.
pub fn sigaction(sig: i32, handler: u64, flags: u64, mask: u64) -> i64 {
    sigaction_raw(sig, &[handler, flags | SA_RESTORER, __restore_rt as *const () as u64, mask])
}

/// The address of `f`, for [`sigaction`].
pub fn handler(f: Handler) -> u64 {
    f as *const () as u64
}

/// Writes `v` at `addr`, inside a signal frame.
pub fn poke_u32(addr: u64, v: u32) {
    // SAFETY: callers pass a 4-byte aligned address in the signal frame of
    // the handler that runs. The kernel wrote the frame below the
    // interrupted stack, so it is mapped and holds no Rust object.
    unsafe { core::ptr::write_volatile(addr as *mut u32, v) }
}

/// Writes `v` at `addr`, inside a signal frame.
pub fn poke_u64(addr: u64, v: u64) {
    // SAFETY: as in `poke_u32`, for an 8-byte aligned address.
    unsafe { core::ptr::write_volatile(addr as *mut u64, v) }
}

/// What `sig` does now, as in [`sigaction_raw`]; all ones if the call fails.
pub fn sigaction_get(sig: i32) -> [u64; 4] {
    let mut action = [u64::MAX; 4];
    syscall6(NR_RT_SIGACTION, [sig as u64, 0, action.as_mut_ptr() as u64, 8, 0, 0]);
    action
}

/// `rt_sigprocmask(how, &set, NULL, 8)`: 0, or a negative errno.
pub fn sigprocmask(how: i32, set: u64) -> i64 {
    syscall6(NR_RT_SIGPROCMASK, [how as u64, (&raw const set) as u64, 0, 8, 0, 0])
}

/// `rt_sigsuspend(&set, 8)`: blocks only `set` until a handler has run;
/// `-EINTR`.
pub fn sigsuspend(set: u64) -> i64 {
    syscall3(NR_RT_SIGSUSPEND, (&raw const set) as u64, 8, 0)
}

/// The signals that are blocked now.
pub fn blocked() -> u64 {
    let mut old = u64::MAX;
    syscall6(NR_RT_SIGPROCMASK, [0, 0, (&raw mut old) as u64, 8, 0, 0]);
    old
}

/// `mmap(addr, len, prot, flags, -1, off)`: the address, or a negative
/// errno.
pub fn mmap(addr: u64, len: u64, prot: i32, flags: i32, off: u64) -> i64 {
    syscall6(NR_MMAP, [addr, len, prot as u64, flags as u64, -1i64 as u64, off])
}

/// `munmap(addr, len)`: 0, or a negative errno. No Rust object may live
/// there: callers pass only what `mmap` or `brk` gave them.
pub fn munmap(addr: u64, len: u64) -> i64 {
    syscall3(NR_MUNMAP, addr, len, 0)
}

/// `brk(end)`: the heap's end after the call.
pub fn brk(end: u64) -> u64 {
    syscall3(NR_BRK, end, 0, 0) as u64
}

/// Writes `byte` at every `step`th address of `[addr, addr + len)`.
pub fn fill(addr: u64, len: u64, step: u64, byte: u8) {
    let mut a = addr;
    while a < addr + len {
        // SAFETY: callers pass only memory from `mmap` or `brk`, where no
        // Rust object lives, or an address no area lets them write: then the
        // store faults and the kernel kills the program.
        unsafe { core::ptr::write_volatile(a as *mut u8, byte) };
        a += step;
    }
}

/// Whether every `step`th byte of `[addr, addr + len)` is `byte`.
pub fn filled(addr: u64, len: u64, step: u64, byte: u8) -> bool {
    let mut a = addr;
    while a < addr + len {
        // SAFETY: as in `fill`, for a load. Fresh pages are zeroed by the
        // kernel, so every byte has a value.
        if unsafe { core::ptr::read_volatile(a as *const u8) } != byte {
            return false;
        }
        a += step;
    }
    true
}

/// The milliseconds of counter time since `start`, from [`counter`].
pub fn ms_since(start: u64) -> u64 {
    counter().wrapping_sub(start) * 1000 / counter_rate()
}

/// Spins for `ms` milliseconds of counter time (M4 plan: spins are timed,
/// not counted).
pub fn spin_ms(ms: u64) {
    let ticks = counter_rate() * ms / 1000;
    let start = counter();
    while counter().wrapping_sub(start) < ticks {
        core::hint::spin_loop();
    }
}

/// Reads the `i32` at `addr`, which the kernel wrote (a `wait4` status
/// outside every Rust object, or a field of a signal frame).
pub fn peek_i32(addr: u64) -> i32 {
    // SAFETY: callers pass only an address the kernel has just written
    // through a successful system call, so it is mapped and readable, and
    // 4-byte aligned; no Rust object lives there, so nothing aliases it.
    unsafe { core::ptr::read_volatile(addr as *const i32) }
}

/// `openat(dfd, path, flags, mode)`: the new fd, or a negative errno.
/// `path` ends in a NUL.
pub fn openat(dfd: i32, path: &[u8], flags: u32, mode: u32) -> i64 {
    openat_raw(dfd, path.as_ptr() as u64, flags, mode)
}

/// `openat` with any path address, so a program can hand the kernel a bad
/// one.
pub fn openat_raw(dfd: i32, addr: u64, flags: u32, mode: u32) -> i64 {
    syscall6(NR_OPENAT, [dfd as i64 as u64, addr, flags as u64, mode as u64, 0, 0])
}

/// `mkdirat(dfd, path, mode)`: 0, or a negative errno. `path` ends in a NUL.
pub fn mkdirat(dfd: i32, path: &[u8], mode: u32) -> i64 {
    syscall3(NR_MKDIRAT, dfd as i64 as u64, path.as_ptr() as u64, mode as u64)
}

/// `umask(mask)`: the mask before.
pub fn umask(mask: u32) -> i64 {
    syscall3(NR_UMASK, mask as u64, 0, 0)
}

/// `unlinkat(dfd, path, flags)`: 0, or a negative errno. `path` ends in a
/// NUL.
pub fn unlinkat(dfd: i32, path: &[u8], flags: u32) -> i64 {
    syscall3(NR_UNLINKAT, dfd as i64 as u64, path.as_ptr() as u64, flags as u64)
}

/// What `newfstatat` and `fstat` tell about a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub ino: u64,
    pub mode: u32,
    pub nlink: u32,
    pub rdev: u64,
    pub size: i64,
    pub blocks: i64,
}

/// Turns the result `r` of a call that fills a 128-byte `struct stat`
/// (`asm-generic/stat.h:24-50`) into the fields we look at.
fn stat_result(r: i64, b: &[u8; 128]) -> Result<Stat, i64> {
    if r != 0 {
        return Err(r);
    }
    let word = |i: usize| b.as_chunks::<8>().0[i];
    let half = |i: usize| b.as_chunks::<4>().0[i];
    Ok(Stat {
        ino: u64::from_le_bytes(word(1)),
        mode: u32::from_le_bytes(half(4)),
        nlink: u32::from_le_bytes(half(5)),
        rdev: u64::from_le_bytes(word(4)),
        size: i64::from_le_bytes(word(6)),
        blocks: i64::from_le_bytes(word(8)),
    })
}

/// `newfstatat(dfd, path, &stat, flags)`: the answer, or a negative errno.
/// `path` ends in a NUL.
pub fn fstatat(dfd: i32, path: &[u8], flags: u32) -> Result<Stat, i64> {
    let mut b = [0u8; 128];
    let r = fstatat_raw(dfd, path, b.as_mut_ptr() as u64, flags);
    stat_result(r, &b)
}

/// `newfstatat` with any buffer address, so a program can hand the kernel a
/// bad one. It must not be the address of a Rust object: use [`fstatat`] for
/// those.
pub fn fstatat_raw(dfd: i32, path: &[u8], addr: u64, flags: u32) -> i64 {
    syscall6(NR_NEWFSTATAT, [dfd as i64 as u64, path.as_ptr() as u64, addr, flags as u64, 0, 0])
}

/// `fstat(fd, &stat)`: the answer, or a negative errno.
pub fn fstat(fd: u32) -> Result<Stat, i64> {
    let mut b = [0u8; 128];
    let r = syscall3(NR_FSTAT, fd as u64, b.as_mut_ptr() as u64, 0);
    stat_result(r, &b)
}

/// `getdents64(fd, buf, len)`: the bytes of the records, 0 at the end, or a
/// negative errno.
pub fn getdents64(fd: u32, buf: &mut [u8]) -> i64 {
    syscall3(NR_GETDENTS64, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// One record of `getdents64`.
pub struct Entry<'a> {
    pub ino: u64,
    pub kind: u8,
    pub name: &'a [u8],
}

/// The record at the front of `buf`, and the bytes after it. `None` if it is
/// not a well-formed one.
pub fn split_entry(buf: &[u8]) -> Option<(Entry<'_>, &[u8])> {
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

/// `chdir(path)`: 0, or a negative errno. `path` ends in a NUL.
pub fn chdir(path: &[u8]) -> i64 {
    syscall3(NR_CHDIR, path.as_ptr() as u64, 0, 0)
}

/// `getcwd(buf, len)`: the length of the path with its NUL, or a negative
/// errno.
pub fn getcwd(buf: &mut [u8]) -> i64 {
    syscall3(NR_GETCWD, buf.as_mut_ptr() as u64, buf.len() as u64, 0)
}

/// `dup3(old, new, flags)`: `new`, or a negative errno.
pub fn dup3(old: u32, new: u32, flags: u32) -> i64 {
    syscall3(NR_DUP3, old as u64, new as u64, flags as u64)
}

/// `fcntl(fd, cmd, arg)`: what the command gives, or a negative errno.
pub fn fcntl(fd: u32, cmd: u32, arg: u32) -> i64 {
    syscall3(NR_FCNTL, fd as u64, cmd as u64, arg as u64)
}

/// `ioctl(fd, cmd, arg)`: what the request gives, or a negative errno. `arg`
/// may be any address, also a bad one, but not that of a Rust object: use
/// [`tcgets`], [`tcsets`] and [`window_size`] for those.
pub fn ioctl_raw(fd: u32, cmd: u32, arg: u64) -> i64 {
    syscall3(NR_IOCTL, fd as u64, cmd as u64, arg)
}

/// The settings of the terminal `fd`, a `struct termios` of 36 bytes, or a
/// negative errno.
pub fn tcgets(fd: u32) -> Result<[u8; 36], i64> {
    let mut termios = [0; 36];
    match ioctl_raw(fd, TCGETS, termios.as_mut_ptr() as u64) {
        0 => Ok(termios),
        e => Err(e),
    }
}

/// Changes the settings of the terminal `fd`; `cmd` is `TCSETS` or a relative
/// of it. 0, or a negative errno.
pub fn tcsets(fd: u32, cmd: u32, termios: &[u8; 36]) -> i64 {
    ioctl_raw(fd, cmd, termios.as_ptr() as u64)
}

/// The process group in front on the terminal `fd`, or a negative errno.
pub fn tcgetpgrp(fd: u32) -> Result<i64, i64> {
    let mut pgrp = -1i32;
    match ioctl_raw(fd, TIOCGPGRP, &raw mut pgrp as u64) {
        0 => Ok(i64::from(pgrp)),
        e => Err(e),
    }
}

/// Puts process group `pgrp` in front. 0, or a negative errno.
pub fn tcsetpgrp(fd: u32, pgrp: i32) -> i64 {
    ioctl_raw(fd, TIOCSPGRP, &raw const pgrp as u64)
}

/// The window size of the terminal `fd`, a `struct winsize` of 8 bytes, or a
/// negative errno.
pub fn window_size(fd: u32) -> Result<[u8; 8], i64> {
    let mut size = [0xff; 8];
    match ioctl_raw(fd, TIOCGWINSZ, size.as_mut_ptr() as u64) {
        0 => Ok(size),
        e => Err(e),
    }
}

/// One entry for [`ppoll`] (`struct pollfd`, `asm-generic/poll.h:36-40`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    fd: i32,
    events: i16,
    /// The kernel's answer.
    pub revents: i16,
}

impl PollFd {
    pub fn new(fd: i32, events: i16) -> PollFd {
        // The kernel must write the answer, also a 0.
        PollFd { fd, events, revents: 0x7fff }
    }
}

/// `ppoll(fds, len, limit, NULL, 0)`: how many entries have an answer, 0 once
/// `limit_ms` milliseconds are over, or a negative errno. `None` is no limit.
pub fn ppoll(fds: &mut [PollFd], limit_ms: Option<u64>) -> i64 {
    // The kernel writes the time that is left.
    let mut limit = limit_ms.map(|ms| [ms / 1000, ms % 1000 * 1_000_000]);
    let limit = limit.as_mut().map_or(0, |l| l.as_mut_ptr() as u64);
    ppoll_raw(fds.as_mut_ptr() as u64, fds.len() as u64, limit, 0)
}

/// `ppoll` with no entries: sleeps for `limit_ms` milliseconds with only the
/// signals in `mask` blocked. 0, or a negative errno.
pub fn ppoll_mask(limit_ms: u64, mask: u64) -> i64 {
    let mut limit = [limit_ms / 1000, limit_ms % 1000 * 1_000_000];
    ppoll_raw(0, 0, limit.as_mut_ptr() as u64, (&raw const mask) as u64)
}

/// `ppoll` with any addresses, so a program can hand the kernel bad ones.
/// They must not be those of Rust objects: use [`ppoll`] for those.
pub fn ppoll_raw(fds: u64, n: u64, limit: u64, mask: u64) -> i64 {
    syscall6(NR_PPOLL, [fds, n, limit, mask, 8, 0])
}

/// `nanosleep([sec, nsec], rem)`: 0, or a negative errno; after `-EINTR`,
/// `rem` is the time that was left.
pub fn nanosleep(sec: i64, nsec: i64, rem: &mut [i64; 2]) -> i64 {
    let time = [sec, nsec];
    syscall3(NR_NANOSLEEP, time.as_ptr() as u64, rem.as_mut_ptr() as u64, 0)
}

/// `clock_nanosleep(clock, flags, [sec, nsec], rem)`: 0, or a negative errno. A
/// `rem` of `None` is NULL.
pub fn clock_nanosleep(clock: i32, flags: i32, time: [i64; 2], rem: Option<&mut [i64; 2]>) -> i64 {
    let rem = rem.map_or(0, |rem| rem.as_mut_ptr() as u64);
    clock_nanosleep_raw(clock, flags, time.as_ptr() as u64, rem)
}

/// [`clock_nanosleep`] with any addresses, so a program can hand the kernel bad
/// ones. They must not be those of Rust objects.
pub fn clock_nanosleep_raw(clock: i32, flags: i32, time: u64, rem: u64) -> i64 {
    syscall6(NR_CLOCK_NANOSLEEP, [clock as u64, flags as u64, time, rem, 0, 0])
}

/// `restart_syscall()`, which only the kernel should make.
pub fn restart_syscall() -> i64 {
    syscall6(NR_RESTART_SYSCALL, [0; 6])
}

/// `clock_gettime(clock, &time)`: seconds and nanoseconds, or a negative errno.
pub fn clock_gettime(clock: i32) -> Result<[i64; 2], i64> {
    let mut time = [-1; 2];
    match clock_gettime_raw(clock, time.as_mut_ptr() as u64) {
        0 => Ok(time),
        e => Err(e),
    }
}

/// `clock_gettime` with any address, so a program can hand the kernel a bad
/// one. It must not be the address of a Rust object: use [`clock_gettime`] for
/// those.
pub fn clock_gettime_raw(clock: i32, addr: u64) -> i64 {
    syscall3(NR_CLOCK_GETTIME, clock as u64, addr, 0)
}

/// `clock_getres(clock, &time)`: seconds and nanoseconds, or a negative errno.
pub fn clock_getres(clock: i32) -> Result<[i64; 2], i64> {
    let mut time = [-1; 2];
    match clock_getres_raw(clock, time.as_mut_ptr() as u64) {
        0 => Ok(time),
        e => Err(e),
    }
}

/// `clock_getres` with any address, as [`clock_gettime_raw`]; also with 0.
pub fn clock_getres_raw(clock: i32, addr: u64) -> i64 {
    syscall3(NR_CLOCK_GETRES, clock as u64, addr, 0)
}

/// `gettimeofday(&time, &zone)`: seconds and microseconds, and the time zone,
/// or a negative errno.
pub fn gettimeofday() -> Result<([i64; 2], [i32; 2]), i64> {
    let (mut time, mut zone) = ([-1; 2], [-1; 2]);
    match gettimeofday_raw(time.as_mut_ptr() as u64, zone.as_mut_ptr() as u64) {
        0 => Ok((time, zone)),
        e => Err(e),
    }
}

/// `gettimeofday` with any addresses, as [`clock_gettime_raw`]; also with 0.
pub fn gettimeofday_raw(time: u64, zone: u64) -> i64 {
    syscall3(NR_GETTIMEOFDAY, time, zone, 0)
}

/// `writev(fd, pieces)`: the bytes written, or a negative errno. A piece is
/// an address and a length, as in `struct iovec`; the address may be bad.
pub fn writev(fd: u32, pieces: &[[u64; 2]]) -> i64 {
    syscall3(NR_WRITEV, fd as u64, pieces.as_ptr() as u64, pieces.len() as u64)
}

/// `bytes` as a piece for [`writev`].
pub fn piece(bytes: &[u8]) -> [u64; 2] {
    [bytes.as_ptr() as u64, bytes.len() as u64]
}

/// `readv(fd, pieces)`: the bytes read, 0 at the end of the file, or a negative
/// errno. The kernel writes to the pieces, so make those of Rust objects with
/// [`piece_mut`].
pub fn readv(fd: u32, pieces: &[[u64; 2]]) -> i64 {
    syscall3(NR_READV, fd as u64, pieces.as_ptr() as u64, pieces.len() as u64)
}

/// `bytes` as a piece for [`readv`].
pub fn piece_mut(bytes: &mut [u8]) -> [u64; 2] {
    [bytes.as_mut_ptr() as u64, bytes.len() as u64]
}

/// `lseek(fd, offset, whence)`: the new position, or a negative errno.
pub fn lseek(fd: u32, offset: i64, whence: u32) -> i64 {
    syscall3(NR_LSEEK, fd as u64, offset as u64, whence as u64)
}

/// `sendfile(to, from, offset, count)`: the bytes copied, 0 at the end of the
/// file, or a negative errno. With an `offset` it reads there, and moves that in
/// place of the position of `from`.
pub fn sendfile(to: u32, from: u32, offset: Option<&mut i64>, count: usize) -> i64 {
    sendfile_raw(to, from, offset.map_or(0, |offset| (&raw mut *offset) as u64), count)
}

/// `sendfile` with any address for the offset, so a program can hand the kernel
/// a bad one. It must not be the address of a Rust object: use [`sendfile`] for
/// those.
pub fn sendfile_raw(to: u32, from: u32, offset: u64, count: usize) -> i64 {
    syscall6(NR_SENDFILE, [to as u64, from as u64, offset, count as u64, 0, 0])
}

/// `sysinfo(info)`: 0 with a `struct sysinfo` in `info`, or a negative errno.
pub fn sysinfo(info: &mut [u8; 112]) -> i64 {
    sysinfo_raw(info.as_mut_ptr() as u64)
}

/// `sysinfo` with any address, so a program can hand the kernel a bad one. It
/// must not be the address of a Rust object: use [`sysinfo`] for those.
pub fn sysinfo_raw(addr: u64) -> i64 {
    syscall3(NR_SYSINFO, addr, 0, 0)
}

/// `uname(name)`: 0 with six fields of 65 bytes in `name`, or a negative
/// errno.
pub fn uname(name: &mut [u8; 390]) -> i64 {
    syscall3(NR_UNAME, name.as_mut_ptr() as u64, 0, 0)
}

/// `pipe2(fds, flags)`: 0 with the read end in `fds[0]` and the write end
/// in `fds[1]`, or a negative errno.
pub fn pipe2(fds: &mut [i32; 2], flags: u32) -> i64 {
    pipe2_raw(fds.as_mut_ptr() as u64, flags)
}

/// `pipe2` with any address, so a program can hand the kernel a bad one. It
/// must not be the address of a Rust object: use [`pipe2`] for those.
pub fn pipe2_raw(addr: u64, flags: u32) -> i64 {
    syscall3(NR_PIPE2, addr, flags as u64, 0)
}

/// `read(fd, buf, len)`: the bytes read, 0 at the end of the file, or a
/// negative errno.
pub fn read(fd: u32, buf: &mut [u8]) -> i64 {
    read_raw(fd, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// `read` to any address, so a program can hand the kernel a bad one. It
/// must not be the address of a Rust object: use [`read`] for those.
pub fn read_raw(fd: u32, addr: u64, len: u64) -> i64 {
    syscall3(NR_READ, fd as u64, addr, len)
}

/// `close(fd)`: 0, or a negative errno.
pub fn close(fd: u32) -> i64 {
    syscall3(NR_CLOSE, fd as u64, 0, 0)
}

/// `write(fd, buf, len)`: the bytes written, or a negative errno.
pub fn write(fd: u32, buf: &[u8]) -> i64 {
    write_raw(fd, buf.as_ptr() as u64, buf.len() as u64)
}

/// `write` with any address, so a program can hand the kernel a bad one.
pub fn write_raw(fd: u32, addr: u64, len: u64) -> i64 {
    syscall3(NR_WRITE, fd as u64, addr, len)
}

/// Where a test program says what works: fd 1, or nowhere, or [`LOAD_FD`]. What
/// fails always goes to fd 1.
static REPORT_FD: AtomicU32 = AtomicU32::new(1);
const NOWHERE: u32 = u32::MAX;
/// Under load, `loadtest` listens here. So it can tell how far a program came
/// that does not end.
pub const LOAD_FD: u32 = 2;

/// How a test program runs, from its first argument: `quiet` for the leak
/// self-test, `load` for `loadtest`, and otherwise loud.
pub fn set_mode(mode: Option<&[u8]>) {
    match mode {
        Some(b"quiet") => REPORT_FD.store(NOWHERE, Relaxed),
        Some(b"load") => REPORT_FD.store(LOAD_FD, Relaxed),
        _ => {}
    }
}

/// Whether what works is printed.
pub fn loud() -> bool {
    REPORT_FD.load(Relaxed) == 1
}

/// Whether many other programs run at the same time.
pub fn under_load() -> bool {
    REPORT_FD.load(Relaxed) == LOAD_FD
}

/// A time limit of `ms` milliseconds, or ten times that under load.
pub fn patience(ms: u64) -> u64 {
    if under_load() { 10 * ms } else { ms }
}

/// Says that something works, in one `write`.
pub fn report(line: &[u8]) {
    let fd = REPORT_FD.load(Relaxed);
    if fd != NOWHERE {
        write(fd, line);
    }
}

/// Says `<program>: <what> OK`.
pub fn report_ok(program: &[u8], what: &[u8]) {
    let mut line = Line::new();
    line.push(program).push(b": ").push(what).push(b" OK\n");
    report(line.bytes());
}

/// `vforktest wait` runs until something comes from this fd. So whoever starts
/// it knows that it still runs.
pub const WAIT_FD: u32 = 9;

/// The decimal number `digits`.
pub fn number(digits: &[u8]) -> Option<u64> {
    let digit = |b: u8| b.is_ascii_digit().then(|| u64::from(b - b'0'));
    let more = |n: Option<u64>, &b: &u8| n?.checked_mul(10)?.checked_add(digit(b)?);
    if digits.is_empty() { None } else { digits.iter().fold(Some(0), more) }
}

/// A line built in a stack buffer, so that it goes out in one `write`
/// (M4 plan, Global Constraints: one line, one `write`). Bytes past the
/// buffer are dropped.
pub struct Line {
    buf: [u8; 128],
    len: usize,
}

impl Line {
    pub fn new() -> Line {
        Line { buf: [0; 128], len: 0 }
    }

    pub fn push(&mut self, bytes: &[u8]) -> &mut Line {
        for &b in bytes {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        self
    }

    /// `n` in decimal.
    pub fn num(&mut self, mut n: u64) -> &mut Line {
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

    /// `n` in hexadecimal, without zeros in front.
    pub fn hex(&mut self, n: u64) -> &mut Line {
        let digits = (64 - n.leading_zeros()).div_ceil(4).max(1);
        for i in (0..digits).rev() {
            self.push(&[b"0123456789abcdef"[(n >> (4 * i)) as usize & 0xf]]);
        }
        self
    }

    /// `n` in decimal, with a `-` if it is negative.
    pub fn int(&mut self, n: i64) -> &mut Line {
        if n < 0 {
            self.push(b"-");
        }
        self.num(n.unsigned_abs())
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Writes the line to fd 1.
    pub fn print(&self) {
        self.print_to(1);
    }

    /// Writes the line to `fd`.
    pub fn print_to(&self, fd: u32) {
        write(fd, &self.buf[..self.len]);
    }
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

unsafe extern "C" {
    /// The page-aligned end of the program's memory (`user.ld`); only its
    /// address is used.
    static __user_end: u8;
    /// The first instruction; only its address is used.
    fn _start();
    /// Where a signal handler returns to; only its address is used.
    fn __restore_rt();
}

/// The address where `_start` is now.
pub fn start_address() -> u64 {
    _start as *const () as u64
}

/// The page-aligned end of the program's memory: the end of the area that
/// holds `.data` and `.bss`. Nothing is mapped at or above it (until the
/// stack, near the top of user space).
pub fn user_end() -> u64 {
    // Taking the address of an extern static is safe; we never read it.
    (&raw const __user_end) as u64
}

/// Runs `fp_check(seed)` again and again for `ms` milliseconds; false at the
/// first one that fails.
pub fn fp_check_for(seed: u64, ms: u64) -> bool {
    let ticks = counter_rate() * ms / 1000;
    let start = counter();
    while counter().wrapping_sub(start) < ticks {
        if !fp_check(seed) {
            return false;
        }
    }
    true
}

/// Reads 8 bytes at `addr`, for the user-fault test and to look at the
/// program's own ELF header or at a signal frame.
pub fn read_u64(addr: u64) -> u64 {
    // SAFETY: callers pass an address they may not read (the kernel image),
    // so the load faults, the kernel kills the program, and this function
    // never returns; or an 8-byte aligned one in the program's ELF header or
    // program headers, which are mapped read-only and hold no Rust object,
    // or in the signal frame of the handler that runs, which holds none
    // either.
    unsafe { core::ptr::read_volatile(addr as *const u64) }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    write(2, b"user panic\n");
    exit(101)
}
