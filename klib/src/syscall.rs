// SPDX-License-Identifier: GPL-2.0-only
//! A system call's name and registers, unpacked into a typed call. Which
//! number is which call is the architecture's own
//! (`klib::arch::native::syscall`). Linux counterpart: the `SYSCALL_DEFINEx`
//! wrappers (`arch/arm64/include/asm/syscall_wrapper.h:49-70`), which cast
//! each 64-bit register to the C type of its argument.

/// A system call, with each argument in its C type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syscall {
    /// `getcwd(char __user *buf, unsigned long size)` (`fs/d_path.c:414`).
    Getcwd { buf: u64, size: u64 },
    /// `chdir(const char __user *filename)` (`fs/open.c:550`).
    Chdir { filename: u64 },
    /// `getdents64(unsigned int fd, struct linux_dirent64 __user *dirent,
    /// unsigned int count)` (`fs/readdir.c:389`).
    Getdents64 { fd: u32, dirent: u64, count: u32 },
    /// `newfstatat(int dfd, const char __user *filename, struct stat
    /// __user *statbuf, int flag)` (`fs/stat.c:532`).
    Newfstatat { dfd: i32, filename: u64, statbuf: u64, flag: i32 },
    /// `fstat(unsigned int fd, struct stat __user *statbuf)`
    /// (`fs/stat.c:546`).
    Fstat { fd: u32, statbuf: u64 },
    /// `dup3(unsigned int oldfd, unsigned int newfd, int flags)`
    /// (`fs/file.c:1457`).
    Dup3 { oldfd: u32, newfd: u32, flags: i32 },
    /// `mkdirat(int dfd, const char __user *pathname, umode_t mode)`
    /// (`fs/namei.c:5460`).
    Mkdirat { dfd: i32, pathname: u64, mode: u16 },
    /// `unlinkat(int dfd, const char __user *pathname, int flag)`
    /// (`fs/namei.c:5739`).
    Unlinkat { dfd: i32, pathname: u64, flag: i32 },
    /// `openat(int dfd, const char __user *filename, int flags, umode_t
    /// mode)` (`fs/open.c:1434`). `umode_t` has 16 bits.
    Openat { dfd: i32, filename: u64, flags: i32, mode: u16 },
    /// `close(unsigned int fd)` (`fs/open.c:1545`).
    Close { fd: u32 },
    /// `pipe2(int __user *fildes, int flags)` (`fs/pipe.c:1137`).
    Pipe2 { fildes: u64, flags: i32 },
    /// `read(unsigned int fd, char __user *buf, size_t count)`
    /// (`fs/read_write.c:723`).
    Read { fd: u32, buf: u64, count: u64 },
    /// `write(unsigned int fd, const char __user *buf, size_t count)`
    /// (`fs/read_write.c:747`).
    Write { fd: u32, buf: u64, count: u64 },
    /// `exit(int error_code)` (`kernel/exit.c:1094`).
    Exit { code: i32 },
    /// `exit_group(int error_code)` (`kernel/exit.c:1136`).
    ExitGroup { code: i32 },
    /// `brk(unsigned long brk)` (`mm/mmap.c:117`).
    Brk { brk: u64 },
    /// `munmap(unsigned long addr, size_t len)` (`mm/mmap.c:1091`).
    Munmap { addr: u64, len: u64 },
    /// `mmap(unsigned long addr, unsigned long len, unsigned long prot,
    /// unsigned long flags, unsigned long fd, unsigned long off)`
    /// (`arch/arm64/kernel/sys.c:21`). `prot`, `flags` and `fd` are `int` in
    /// the C library, so the high halves of their registers say nothing.
    Mmap { addr: u64, len: u64, prot: i32, flags: i32, fd: i32, off: u64 },
    /// `clone(unsigned long clone_flags, unsigned long newsp, int __user
    /// *parent_tidptr, unsigned long tls, int __user *child_tidptr)`, in
    /// the `CLONE_BACKWARDS` order that arm64 uses (`kernel/fork.c:2891`).
    Clone { flags: u64, newsp: u64, parent_tid: u64, tls: u64, child_tid: u64 },
    /// `execve(const char __user *filename, const char __user *const
    /// __user *argv, const char __user *const __user *envp)`
    /// (`fs/exec.c:2032`).
    Execve { filename: u64, argv: u64, envp: u64 },
    /// `wait4(pid_t upid, int __user *stat_addr, int options, struct
    /// rusage __user *ru)` (`kernel/exit.c:1916`).
    Wait4 { pid: i32, wstatus: u64, options: i32, rusage: u64 },
    /// `sched_setaffinity(pid_t pid, unsigned int len, unsigned long __user
    /// *user_mask_ptr)` (`kernel/sched/syscalls.c:1262`).
    SchedSetaffinity { pid: i32, len: u32, mask: u64 },
    /// `sched_getaffinity(pid_t pid, unsigned int len, unsigned long __user
    /// *user_mask_ptr)` (`kernel/sched/syscalls.c:1307`).
    SchedGetaffinity { pid: i32, len: u32, mask: u64 },
    /// `sched_yield(void)` (`kernel/sched/syscalls.c:1360`).
    SchedYield,
    /// `kill(pid_t pid, int sig)` (`kernel/signal.c:4028`).
    Kill { pid: i32, sig: i32 },
    /// `tkill(pid_t pid, int sig)` (`kernel/signal.c:4258`).
    Tkill { pid: i32, sig: i32 },
    /// `rt_sigaction(int sig, const struct sigaction __user *act, struct
    /// sigaction __user *oact, size_t sigsetsize)` (`kernel/signal.c:4698`).
    RtSigaction { sig: i32, act: u64, oact: u64, size: u64 },
    /// `rt_sigprocmask(int how, sigset_t __user *nset, sigset_t __user
    /// *oset, size_t sigsetsize)` (`kernel/signal.c:3388`).
    RtSigprocmask { how: i32, nset: u64, oset: u64, size: u64 },
    /// `rt_sigsuspend(sigset_t __user *unewset, size_t sigsetsize)`
    /// (`kernel/signal.c:4921`).
    RtSigsuspend { unewset: u64, size: u64 },
    /// `rt_sigreturn(void)` (`arch/arm64/kernel/signal.c:1132`). Its argument is
    /// the frame at the user stack pointer.
    RtSigreturn,
    /// `reboot(int magic1, int magic2, unsigned int cmd, void __user
    /// *arg)` (`kernel/reboot.c:738`).
    Reboot { magic1: i32, magic2: i32, cmd: u32, arg: u64 },
    /// `fcntl(unsigned int fd, unsigned int cmd, unsigned long arg)`
    /// (`fs/fcntl.c:590`).
    Fcntl { fd: u32, cmd: u32, arg: u64 },
    /// `ioctl(unsigned int fd, unsigned int cmd, unsigned long arg)`
    /// (`fs/ioctl.c:583`).
    Ioctl { fd: u32, cmd: u32, arg: u64 },
    /// `lseek(unsigned int fd, off_t offset, unsigned int whence)`
    /// (`fs/read_write.c:412`).
    Lseek { fd: u32, offset: i64, whence: u32 },
    /// `readv(unsigned long fd, const struct iovec __user *vec, unsigned long
    /// vlen)` (`fs/read_write.c:1163`). A file descriptor has 32 bits.
    Readv { fd: u32, vec: u64, vlen: u64 },
    /// `sendfile64(int out_fd, int in_fd, loff_t __user *offset, size_t count)`
    /// (`fs/read_write.c:1418`).
    Sendfile { out_fd: u32, in_fd: u32, offset: u64, count: u64 },
    /// `writev(unsigned long fd, const struct iovec __user *vec, unsigned
    /// long vlen)` (`fs/read_write.c:1169`). A file descriptor has 32 bits.
    Writev { fd: u32, vec: u64, vlen: u64 },
    /// `ppoll(struct pollfd __user *ufds, unsigned int nfds, struct
    /// __kernel_timespec __user *tsp, const sigset_t __user *sigmask, size_t
    /// sigsetsize)` (`fs/select.c:1092`).
    Ppoll { ufds: u64, nfds: u32, tsp: u64, sigmask: u64, size: u64 },
    /// `nanosleep(struct __kernel_timespec __user *rqtp, struct
    /// __kernel_timespec __user *rmtp)` (`kernel/time/hrtimer.c:2503`).
    Nanosleep { rqtp: u64, rmtp: u64 },
    /// `clock_gettime(const clockid_t which_clock, struct __kernel_timespec
    /// __user *tp)` (`kernel/time/posix-timers.c:1142`).
    ClockGettime { clock: i32, tp: u64 },
    /// `clock_getres(const clockid_t which_clock, struct __kernel_timespec
    /// __user *tp)` (`kernel/time/posix-timers.c:1262`).
    ClockGetres { clock: i32, tp: u64 },
    /// `clock_nanosleep(const clockid_t which_clock, int flags, const struct
    /// __kernel_timespec __user *rqtp, struct __kernel_timespec __user *rmtp)`
    /// (`kernel/time/posix-timers.c:1383`).
    ClockNanosleep { clock: i32, flags: i32, rqtp: u64, rmtp: u64 },
    /// `restart_syscall(void)` (`kernel/signal.c:3245`).
    RestartSyscall,
    /// `gettimeofday(struct __kernel_old_timeval __user *tv, struct timezone
    /// __user *tz)` (`kernel/time/time.c:148`).
    Gettimeofday { tv: u64, tz: u64 },
    /// `setpgid(pid_t pid, pid_t pgid)` (`kernel/sys.c:1114`).
    Setpgid { pid: i32, pgid: i32 },
    /// `getpgid(pid_t pid)` (`kernel/sys.c:1215`).
    Getpgid { pid: i32 },
    /// `getsid(pid_t pid)` (`kernel/sys.c:1229`).
    Getsid { pid: i32 },
    /// `setsid(void)` (`kernel/sys.c:1303`).
    Setsid,
    /// `sync(void)` (`fs/sync.c:109`).
    Sync,
    /// `set_tid_address(int __user *tidptr)` (`kernel/fork.c:1837`).
    SetTidAddress { tidptr: u64 },
    /// `uname(struct new_utsname __user *name)` (`kernel/sys.c:1351`).
    Uname { name: u64 },
    /// `sysinfo(struct sysinfo __user *info)` (`kernel/sys.c:2997`).
    Sysinfo { info: u64 },
    /// `umask(int mask)` (`kernel/sys.c:1960`).
    Umask { mask: i32 },
    /// `getuid`, `geteuid`, `getgid` and `getegid` (`kernel/sys.c:1027-1048`):
    /// everybody is user 0 in group 0.
    Getuid,
    /// `getcpu(unsigned __user *cpup, unsigned __user *nodep, void __user
    /// *unused)` (`kernel/sys.c:2918`).
    Getcpu { cpu: u64, node: u64 },
    /// `getpid(void)` (`kernel/sys.c:999`).
    Getpid,
    /// `getppid(void)` (`kernel/sys.c:1016`).
    Getppid,
    /// A number with no system call yet (`sys_ni_syscall`).
    Unknown { nr: u64 },
}

/// A system call that we have, without its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    Getcwd,
    Chdir,
    Getdents64,
    Newfstatat,
    Fstat,
    Dup3,
    Mkdirat,
    Unlinkat,
    Openat,
    Close,
    Pipe2,
    Read,
    Write,
    Exit,
    ExitGroup,
    Brk,
    Munmap,
    Mmap,
    Clone,
    Execve,
    Wait4,
    SchedSetaffinity,
    SchedGetaffinity,
    SchedYield,
    Kill,
    Tkill,
    RtSigaction,
    RtSigprocmask,
    RtSigsuspend,
    RtSigreturn,
    Reboot,
    Fcntl,
    Ioctl,
    Lseek,
    Readv,
    Sendfile,
    Writev,
    Ppoll,
    Nanosleep,
    ClockGettime,
    ClockGetres,
    ClockNanosleep,
    RestartSyscall,
    Gettimeofday,
    Sync,
    SetTidAddress,
    Setpgid,
    Getpgid,
    Getsid,
    Setsid,
    Uname,
    Sysinfo,
    Umask,
    Getuid,
    Getcpu,
    Getpid,
    Getppid,
}

impl Call {
    /// The call with its arguments cast as `SYSCALL_DEFINEx` casts them:
    /// `unsigned int` → `u32` and `int` → `i32` keep the low 32 bits,
    /// `umode_t` → `u16` the low 16, and `size_t` and pointers stay 64-bit.
    ///
    /// `args` are in the order of the generic table. `clone` is the one call
    /// whose order differs between architectures: here it is `(flags, newsp,
    /// parent_tid, tls, child_tid)`, as with `CLONE_BACKWARDS`.
    pub fn with_args(self, args: [u64; 6]) -> Syscall {
        match self {
            Call::Getcwd => Syscall::Getcwd { buf: args[0], size: args[1] },
            Call::Chdir => Syscall::Chdir { filename: args[0] },
            Call::Getdents64 => Syscall::Getdents64 { fd: args[0] as u32, dirent: args[1], count: args[2] as u32 },
            Call::Newfstatat => {
                Syscall::Newfstatat { dfd: args[0] as i32, filename: args[1], statbuf: args[2], flag: args[3] as i32 }
            }
            Call::Fstat => Syscall::Fstat { fd: args[0] as u32, statbuf: args[1] },
            Call::Dup3 => Syscall::Dup3 { oldfd: args[0] as u32, newfd: args[1] as u32, flags: args[2] as i32 },
            Call::Mkdirat => Syscall::Mkdirat { dfd: args[0] as i32, pathname: args[1], mode: args[2] as u16 },
            Call::Unlinkat => Syscall::Unlinkat { dfd: args[0] as i32, pathname: args[1], flag: args[2] as i32 },
            Call::Openat => {
                Syscall::Openat { dfd: args[0] as i32, filename: args[1], flags: args[2] as i32, mode: args[3] as u16 }
            }
            Call::Close => Syscall::Close { fd: args[0] as u32 },
            Call::Pipe2 => Syscall::Pipe2 { fildes: args[0], flags: args[1] as i32 },
            Call::Read => Syscall::Read { fd: args[0] as u32, buf: args[1], count: args[2] },
            Call::Write => Syscall::Write { fd: args[0] as u32, buf: args[1], count: args[2] },
            Call::Exit => Syscall::Exit { code: args[0] as i32 },
            Call::ExitGroup => Syscall::ExitGroup { code: args[0] as i32 },
            Call::Brk => Syscall::Brk { brk: args[0] },
            Call::Munmap => Syscall::Munmap { addr: args[0], len: args[1] },
            Call::Mmap => Syscall::Mmap {
                addr: args[0],
                len: args[1],
                prot: args[2] as i32,
                flags: args[3] as i32,
                fd: args[4] as i32,
                off: args[5],
            },
            Call::Clone => Syscall::Clone { flags: args[0], newsp: args[1], parent_tid: args[2], tls: args[3], child_tid: args[4] },
            Call::Execve => Syscall::Execve { filename: args[0], argv: args[1], envp: args[2] },
            Call::Wait4 => Syscall::Wait4 { pid: args[0] as i32, wstatus: args[1], options: args[2] as i32, rusage: args[3] },
            Call::SchedSetaffinity => Syscall::SchedSetaffinity { pid: args[0] as i32, len: args[1] as u32, mask: args[2] },
            Call::SchedGetaffinity => Syscall::SchedGetaffinity { pid: args[0] as i32, len: args[1] as u32, mask: args[2] },
            Call::SchedYield => Syscall::SchedYield,
            Call::Kill => Syscall::Kill { pid: args[0] as i32, sig: args[1] as i32 },
            Call::Tkill => Syscall::Tkill { pid: args[0] as i32, sig: args[1] as i32 },
            Call::RtSigaction => {
                Syscall::RtSigaction { sig: args[0] as i32, act: args[1], oact: args[2], size: args[3] }
            }
            Call::RtSigprocmask => {
                Syscall::RtSigprocmask { how: args[0] as i32, nset: args[1], oset: args[2], size: args[3] }
            }
            Call::RtSigsuspend => Syscall::RtSigsuspend { unewset: args[0], size: args[1] },
            Call::RtSigreturn => Syscall::RtSigreturn,
            Call::Reboot => Syscall::Reboot { magic1: args[0] as i32, magic2: args[1] as i32, cmd: args[2] as u32, arg: args[3] },
            Call::Fcntl => Syscall::Fcntl { fd: args[0] as u32, cmd: args[1] as u32, arg: args[2] },
            Call::Ioctl => Syscall::Ioctl { fd: args[0] as u32, cmd: args[1] as u32, arg: args[2] },
            Call::Lseek => Syscall::Lseek { fd: args[0] as u32, offset: args[1] as i64, whence: args[2] as u32 },
            Call::Readv => Syscall::Readv { fd: args[0] as u32, vec: args[1], vlen: args[2] },
            Call::Sendfile => {
                Syscall::Sendfile { out_fd: args[0] as u32, in_fd: args[1] as u32, offset: args[2], count: args[3] }
            }
            Call::Writev => Syscall::Writev { fd: args[0] as u32, vec: args[1], vlen: args[2] },
            Call::Ppoll => {
                Syscall::Ppoll { ufds: args[0], nfds: args[1] as u32, tsp: args[2], sigmask: args[3], size: args[4] }
            }
            Call::Nanosleep => Syscall::Nanosleep { rqtp: args[0], rmtp: args[1] },
            Call::ClockGettime => Syscall::ClockGettime { clock: args[0] as i32, tp: args[1] },
            Call::ClockGetres => Syscall::ClockGetres { clock: args[0] as i32, tp: args[1] },
            Call::ClockNanosleep => {
                Syscall::ClockNanosleep { clock: args[0] as i32, flags: args[1] as i32, rqtp: args[2], rmtp: args[3] }
            }
            Call::RestartSyscall => Syscall::RestartSyscall,
            Call::Gettimeofday => Syscall::Gettimeofday { tv: args[0], tz: args[1] },
            Call::Sync => Syscall::Sync,
            Call::SetTidAddress => Syscall::SetTidAddress { tidptr: args[0] },
            Call::Setpgid => Syscall::Setpgid { pid: args[0] as i32, pgid: args[1] as i32 },
            Call::Getpgid => Syscall::Getpgid { pid: args[0] as i32 },
            Call::Getsid => Syscall::Getsid { pid: args[0] as i32 },
            Call::Setsid => Syscall::Setsid,
            Call::Uname => Syscall::Uname { name: args[0] },
            Call::Sysinfo => Syscall::Sysinfo { info: args[0] },
            Call::Umask => Syscall::Umask { mask: args[0] as i32 },
            Call::Getuid => Syscall::Getuid,
            Call::Getcpu => Syscall::Getcpu { cpu: args[0], node: args[1] },
            Call::Getpid => Syscall::Getpid,
            Call::Getppid => Syscall::Getppid,
        }
    }
}
