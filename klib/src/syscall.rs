// SPDX-License-Identifier: GPL-2.0-only
//! A system call's number and registers, unpacked into a typed call.
//! Linux counterpart: the `SYSCALL_DEFINEx` wrappers
//! (`arch/arm64/include/asm/syscall_wrapper.h:49-70`), which cast each
//! 64-bit register to the C type of its argument, and the table lookup in
//! `invoke_syscall` (`arch/arm64/kernel/syscall.c:38-55`).

use crate::uapi::unistd::{
    NR_BRK, NR_CHDIR, NR_CLOCK_GETRES, NR_CLOCK_GETTIME, NR_CLOCK_NANOSLEEP, NR_CLONE, NR_CLOSE, NR_DUP3, NR_EXECVE,
    NR_EXIT, NR_EXIT_GROUP, NR_FCNTL, NR_FSTAT, NR_GETCPU, NR_GETCWD, NR_GETDENTS64, NR_GETEGID, NR_GETEUID, NR_GETGID,
    NR_GETPGID, NR_GETPID, NR_GETPPID, NR_GETSID, NR_GETTIMEOFDAY, NR_GETUID, NR_IOCTL, NR_KILL, NR_LSEEK, NR_MKDIRAT,
    NR_MMAP, NR_MUNMAP, NR_NANOSLEEP, NR_NEWFSTATAT, NR_OPENAT, NR_PIPE2, NR_PPOLL, NR_READ, NR_READV, NR_REBOOT,
    NR_RESTART_SYSCALL, NR_RT_SIGACTION, NR_RT_SIGPROCMASK, NR_RT_SIGRETURN, NR_RT_SIGSUSPEND, NR_SCHED_GETAFFINITY,
    NR_SCHED_SETAFFINITY, NR_SCHED_YIELD, NR_SENDFILE, NR_SETPGID, NR_SETSID, NR_SET_TID_ADDRESS, NR_SYNC,
    NR_SYSINFO, NR_TKILL, NR_UMASK, NR_UNAME, NR_UNLINKAT, NR_WAIT4, NR_WRITE, NR_WRITEV,
};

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

/// The call that `nr` (from `x8`) names, with its arguments (from
/// `x0`–`x5`) cast as `SYSCALL_DEFINEx` casts them: `unsigned int` → `u32`
/// and `int` → `i32` keep the low 32 bits, `umode_t` → `u16` the low 16,
/// and `size_t` and pointers stay 64-bit.
pub fn decode(nr: u64, args: [u64; 6]) -> Syscall {
    match nr {
        NR_GETCWD => Syscall::Getcwd { buf: args[0], size: args[1] },
        NR_CHDIR => Syscall::Chdir { filename: args[0] },
        NR_GETDENTS64 => Syscall::Getdents64 { fd: args[0] as u32, dirent: args[1], count: args[2] as u32 },
        NR_NEWFSTATAT => {
            Syscall::Newfstatat { dfd: args[0] as i32, filename: args[1], statbuf: args[2], flag: args[3] as i32 }
        }
        NR_FSTAT => Syscall::Fstat { fd: args[0] as u32, statbuf: args[1] },
        NR_DUP3 => Syscall::Dup3 { oldfd: args[0] as u32, newfd: args[1] as u32, flags: args[2] as i32 },
        NR_MKDIRAT => Syscall::Mkdirat { dfd: args[0] as i32, pathname: args[1], mode: args[2] as u16 },
        NR_UNLINKAT => Syscall::Unlinkat { dfd: args[0] as i32, pathname: args[1], flag: args[2] as i32 },
        NR_OPENAT => {
            Syscall::Openat { dfd: args[0] as i32, filename: args[1], flags: args[2] as i32, mode: args[3] as u16 }
        }
        NR_CLOSE => Syscall::Close { fd: args[0] as u32 },
        NR_PIPE2 => Syscall::Pipe2 { fildes: args[0], flags: args[1] as i32 },
        NR_READ => Syscall::Read { fd: args[0] as u32, buf: args[1], count: args[2] },
        NR_WRITE => Syscall::Write { fd: args[0] as u32, buf: args[1], count: args[2] },
        NR_EXIT => Syscall::Exit { code: args[0] as i32 },
        NR_EXIT_GROUP => Syscall::ExitGroup { code: args[0] as i32 },
        NR_BRK => Syscall::Brk { brk: args[0] },
        NR_MUNMAP => Syscall::Munmap { addr: args[0], len: args[1] },
        NR_MMAP => Syscall::Mmap {
            addr: args[0],
            len: args[1],
            prot: args[2] as i32,
            flags: args[3] as i32,
            fd: args[4] as i32,
            off: args[5],
        },
        NR_CLONE => Syscall::Clone { flags: args[0], newsp: args[1], parent_tid: args[2], tls: args[3], child_tid: args[4] },
        NR_EXECVE => Syscall::Execve { filename: args[0], argv: args[1], envp: args[2] },
        NR_WAIT4 => Syscall::Wait4 { pid: args[0] as i32, wstatus: args[1], options: args[2] as i32, rusage: args[3] },
        NR_SCHED_SETAFFINITY => Syscall::SchedSetaffinity { pid: args[0] as i32, len: args[1] as u32, mask: args[2] },
        NR_SCHED_GETAFFINITY => Syscall::SchedGetaffinity { pid: args[0] as i32, len: args[1] as u32, mask: args[2] },
        NR_SCHED_YIELD => Syscall::SchedYield,
        NR_KILL => Syscall::Kill { pid: args[0] as i32, sig: args[1] as i32 },
        NR_TKILL => Syscall::Tkill { pid: args[0] as i32, sig: args[1] as i32 },
        NR_RT_SIGACTION => {
            Syscall::RtSigaction { sig: args[0] as i32, act: args[1], oact: args[2], size: args[3] }
        }
        NR_RT_SIGPROCMASK => {
            Syscall::RtSigprocmask { how: args[0] as i32, nset: args[1], oset: args[2], size: args[3] }
        }
        NR_RT_SIGSUSPEND => Syscall::RtSigsuspend { unewset: args[0], size: args[1] },
        NR_RT_SIGRETURN => Syscall::RtSigreturn,
        NR_REBOOT => Syscall::Reboot { magic1: args[0] as i32, magic2: args[1] as i32, cmd: args[2] as u32, arg: args[3] },
        NR_FCNTL => Syscall::Fcntl { fd: args[0] as u32, cmd: args[1] as u32, arg: args[2] },
        NR_IOCTL => Syscall::Ioctl { fd: args[0] as u32, cmd: args[1] as u32, arg: args[2] },
        NR_LSEEK => Syscall::Lseek { fd: args[0] as u32, offset: args[1] as i64, whence: args[2] as u32 },
        NR_READV => Syscall::Readv { fd: args[0] as u32, vec: args[1], vlen: args[2] },
        NR_SENDFILE => {
            Syscall::Sendfile { out_fd: args[0] as u32, in_fd: args[1] as u32, offset: args[2], count: args[3] }
        }
        NR_WRITEV => Syscall::Writev { fd: args[0] as u32, vec: args[1], vlen: args[2] },
        NR_PPOLL => {
            Syscall::Ppoll { ufds: args[0], nfds: args[1] as u32, tsp: args[2], sigmask: args[3], size: args[4] }
        }
        NR_NANOSLEEP => Syscall::Nanosleep { rqtp: args[0], rmtp: args[1] },
        NR_CLOCK_GETTIME => Syscall::ClockGettime { clock: args[0] as i32, tp: args[1] },
        NR_CLOCK_GETRES => Syscall::ClockGetres { clock: args[0] as i32, tp: args[1] },
        NR_CLOCK_NANOSLEEP => {
            Syscall::ClockNanosleep { clock: args[0] as i32, flags: args[1] as i32, rqtp: args[2], rmtp: args[3] }
        }
        NR_RESTART_SYSCALL => Syscall::RestartSyscall,
        NR_GETTIMEOFDAY => Syscall::Gettimeofday { tv: args[0], tz: args[1] },
        NR_SYNC => Syscall::Sync,
        NR_SET_TID_ADDRESS => Syscall::SetTidAddress { tidptr: args[0] },
        NR_SETPGID => Syscall::Setpgid { pid: args[0] as i32, pgid: args[1] as i32 },
        NR_GETPGID => Syscall::Getpgid { pid: args[0] as i32 },
        NR_GETSID => Syscall::Getsid { pid: args[0] as i32 },
        NR_SETSID => Syscall::Setsid,
        NR_UNAME => Syscall::Uname { name: args[0] },
        NR_SYSINFO => Syscall::Sysinfo { info: args[0] },
        NR_UMASK => Syscall::Umask { mask: args[0] as i32 },
        NR_GETUID | NR_GETEUID | NR_GETGID | NR_GETEGID => Syscall::Getuid,
        NR_GETCPU => Syscall::Getcpu { cpu: args[0], node: args[1] },
        NR_GETPID => Syscall::Getpid,
        NR_GETPPID => Syscall::Getppid,
        nr => Syscall::Unknown { nr },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_unknown_numbers() {
        assert_eq!(decode(u64::MAX, [0; 6]), Syscall::Unknown { nr: u64::MAX });
        assert_eq!(decode(283, [0; 6]), Syscall::Unknown { nr: 283 }); // membarrier
    }

    #[test]
    fn decode_file_calls() {
        // Garbage in the high half of every register; the low half counts
        // for an `int`, and only 16 bits for a `umode_t`.
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(
            decode(63, [HIGH | 3, 0x7f_0000_1000, HIGH | 5, 9, 9, 9]),
            Syscall::Read { fd: 3, buf: 0x7f_0000_1000, count: HIGH | 5 }
        );
        assert_eq!(
            decode(56, [u64::MAX - 99, 0x7f_0000_1000, HIGH | 0x8_0041, 0x1_01ed, 9, 9]),
            Syscall::Openat { dfd: -100, filename: 0x7f_0000_1000, flags: 0x8_0041, mode: 0o755 }
        );
        assert_eq!(decode(57, [HIGH | 3, 9, 9, 9, 9, 9]), Syscall::Close { fd: 3 });
        assert_eq!(
            decode(24, [HIGH | 3, HIGH | 0xffff_ffff, HIGH | 0x8_0000, 9, 9, 9]),
            Syscall::Dup3 { oldfd: 3, newfd: u32::MAX, flags: 0x8_0000 }
        );
        assert_eq!(
            decode(59, [0x7f_0000_1000, HIGH | 0x800, 9, 9, 9, 9]),
            Syscall::Pipe2 { fildes: 0x7f_0000_1000, flags: 0x800 }
        );
        assert_eq!(
            decode(35, [HIGH | 0xffff_ff9c, 0x7f_0000_1000, HIGH | 0x200, 9, 9, 9]),
            Syscall::Unlinkat { dfd: -100, pathname: 0x7f_0000_1000, flag: 0x200 }
        );
        assert_eq!(
            decode(34, [HIGH | 0xffff_ff9c, 0x7f_0000_1000, HIGH | 0x1_01ff, 9, 9, 9]),
            Syscall::Mkdirat { dfd: -100, pathname: 0x7f_0000_1000, mode: 0o777 }
        );
    }

    #[test]
    fn decode_directory_and_stat_calls() {
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(
            decode(17, [0x7f_0000_1000, HIGH | 3, 9, 9, 9, 9]),
            Syscall::Getcwd { buf: 0x7f_0000_1000, size: HIGH | 3 }
        );
        assert_eq!(decode(49, [0x7f_0000_1000, 9, 9, 9, 9, 9]), Syscall::Chdir { filename: 0x7f_0000_1000 });
        assert_eq!(
            decode(61, [HIGH | 3, 0x7f_0000_1000, HIGH | 100, 9, 9, 9]),
            Syscall::Getdents64 { fd: 3, dirent: 0x7f_0000_1000, count: 100 }
        );
        assert_eq!(
            decode(79, [HIGH | 0xffff_ff9c, 0x7f_0000_1000, 0x7f_0000_2000, HIGH | 0x1000, 9, 9]),
            Syscall::Newfstatat { dfd: -100, filename: 0x7f_0000_1000, statbuf: 0x7f_0000_2000, flag: 0x1000 }
        );
        assert_eq!(
            decode(80, [HIGH | 3, 0x7f_0000_1000, 9, 9, 9, 9]),
            Syscall::Fstat { fd: 3, statbuf: 0x7f_0000_1000 }
        );
    }

    #[test]
    fn decode_seek_and_copies() {
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(decode(62, [HIGH | 3, u64::MAX, HIGH | 1, 9, 9, 9]), Syscall::Lseek { fd: 3, offset: -1, whence: 1 });
        assert_eq!(
            decode(65, [HIGH | 3, 0x7f_0000_1000, HIGH | 2, 9, 9, 9]),
            Syscall::Readv { fd: 3, vec: 0x7f_0000_1000, vlen: HIGH | 2 }
        );
        assert_eq!(
            decode(71, [HIGH | 4, HIGH | 3, 0x7f_0000_1000, HIGH | 2, 9, 9]),
            Syscall::Sendfile { out_fd: 4, in_fd: 3, offset: 0x7f_0000_1000, count: HIGH | 2 }
        );
    }

    #[test]
    fn decode_small_calls() {
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(
            decode(25, [HIGH | 3, HIGH | 1030, HIGH | 10, 9, 9, 9]),
            Syscall::Fcntl { fd: 3, cmd: 1030, arg: HIGH | 10 }
        );
        assert_eq!(
            decode(66, [HIGH | 3, 0x7f_0000_1000, HIGH | 2, 9, 9, 9]),
            Syscall::Writev { fd: 3, vec: 0x7f_0000_1000, vlen: HIGH | 2 }
        );
        assert_eq!(decode(81, [5; 6]), Syscall::Sync);
        assert_eq!(decode(96, [0x7f_0000_1000; 6]), Syscall::SetTidAddress { tidptr: 0x7f_0000_1000 });
        assert_eq!(decode(160, [0x7f_0000_1000; 6]), Syscall::Uname { name: 0x7f_0000_1000 });
        assert_eq!(decode(166, [HIGH | 0o22; 6]), Syscall::Umask { mask: 0o22 });
        assert_eq!(decode(179, [0x7f_0000_1000; 6]), Syscall::Sysinfo { info: 0x7f_0000_1000 });
        for nr in 174..=177 {
            assert_eq!(decode(nr, [5; 6]), Syscall::Getuid, "{nr}");
        }
    }

    #[test]
    fn decode_unpacks_like_c() {
        assert_eq!(decode(64, [1, 0x40_0100, 5, 0, 0, 0]), Syscall::Write { fd: 1, buf: 0x40_0100, count: 5 });
        assert_eq!(decode(64, [0x1_0000_0001, 0, 0, 0, 0, 0]), Syscall::Write { fd: 1, buf: 0, count: 0 });
        assert_eq!(decode(93, [0x12a, 0, 0, 0, 0, 0]), Syscall::Exit { code: 0x12a });
        assert_eq!(decode(93, [u64::MAX, 0, 0, 0, 0, 0]), Syscall::Exit { code: -1 });
        assert_eq!(decode(94, [3, 0, 0, 0, 0, 0]), Syscall::ExitGroup { code: 3 });
    }

    #[test]
    fn decode_memory_calls() {
        assert_eq!(decode(214, [0x1_0000_0001, 9, 9, 9, 9, 9]), Syscall::Brk { brk: 0x1_0000_0001 });
        assert_eq!(
            decode(215, [0x1000_0000, 0x1_0000_1000, 9, 9, 9, 9]),
            Syscall::Munmap { addr: 0x1000_0000, len: 0x1_0000_1000 }
        );
        // `-1` as an `int`: the high half may be zeros.
        assert_eq!(
            decode(222, [0x1000_0000, 0x1_0000_1000, 0x7_0000_0003, 0x22, 0xffff_ffff, 0x1_0000_0000]),
            Syscall::Mmap { addr: 0x1000_0000, len: 0x1_0000_1000, prot: 3, flags: 0x22, fd: -1, off: 0x1_0000_0000 }
        );
    }

    #[test]
    fn decode_clone_backwards_order() {
        // arm64 has CLONE_BACKWARDS: (flags, newsp, parent_tid, tls, child_tid).
        assert_eq!(
            decode(220, [17, 0x7000, 0x10, 0x20, 0x30, 99]),
            Syscall::Clone { flags: 17, newsp: 0x7000, parent_tid: 0x10, tls: 0x20, child_tid: 0x30 }
        );
    }

    #[test]
    fn decode_wait4_casts() {
        assert_eq!(
            decode(260, [u64::MAX, 0x3fff_fff0, 1, 0, 7, 7]),
            Syscall::Wait4 { pid: -1, wstatus: 0x3fff_fff0, options: 1, rusage: 0 }
        );
        // `pid_t` and `int` keep the low 32 bits.
        assert_eq!(
            decode(260, [0x1_0000_000a, 0, 0x1_4000_0000, 0x10, 0, 0]),
            Syscall::Wait4 { pid: 10, wstatus: 0, options: 0x4000_0000, rusage: 0x10 }
        );
        assert_eq!(decode(260, [0x8000_0000, 0, 0, 0, 0, 0]), Syscall::Wait4 { pid: i32::MIN, wstatus: 0, options: 0, rusage: 0 });
    }

    #[test]
    fn decode_execve() {
        assert_eq!(
            decode(221, [0x40_1000, 0x3fff_ff00, 0, 9, 9, 9]),
            Syscall::Execve { filename: 0x40_1000, argv: 0x3fff_ff00, envp: 0 }
        );
    }

    #[test]
    fn decode_sched_yield() {
        assert_eq!(decode(124, [7; 6]), Syscall::SchedYield);
    }

    #[test]
    fn decode_affinity_calls() {
        // `pid_t` and `unsigned int` keep the low 32 bits; the pointers stay.
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(
            decode(122, [HIGH | 5, HIGH | 8, 0x7f_0000_1000, 9, 9, 9]),
            Syscall::SchedSetaffinity { pid: 5, len: 8, mask: 0x7f_0000_1000 }
        );
        assert_eq!(
            decode(123, [0xffff_ffff, HIGH | 128, 0x7f_0000_1000, 9, 9, 9]),
            Syscall::SchedGetaffinity { pid: -1, len: 128, mask: 0x7f_0000_1000 }
        );
        assert_eq!(
            decode(168, [0x7f_0000_1000, 0x7f_0000_2000, 9, 9, 9, 9]),
            Syscall::Getcpu { cpu: 0x7f_0000_1000, node: 0x7f_0000_2000 }
        );
    }

    #[test]
    fn decode_signal_calls() {
        // `pid_t` and `int` keep the low 32 bits: 0x1_0000_0109 is 265, not 9.
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(decode(129, [HIGH | 5, HIGH | 265, 9, 9, 9, 9]), Syscall::Kill { pid: 5, sig: 265 });
        assert_eq!(decode(129, [u64::MAX, 0xffff_ffff, 9, 9, 9, 9]), Syscall::Kill { pid: -1, sig: -1 });
        assert_eq!(decode(130, [HIGH | 5, 15, 9, 9, 9, 9]), Syscall::Tkill { pid: 5, sig: 15 });
        assert_eq!(
            decode(134, [HIGH | 17, 0x7f_0000_1000, 0x7f_0000_2000, HIGH | 8, 9, 9]),
            Syscall::RtSigaction { sig: 17, act: 0x7f_0000_1000, oact: 0x7f_0000_2000, size: HIGH | 8 }
        );
        assert_eq!(
            decode(135, [HIGH | 2, 0x7f_0000_1000, 0, 8, 9, 9]),
            Syscall::RtSigprocmask { how: 2, nset: 0x7f_0000_1000, oset: 0, size: 8 }
        );
        assert_eq!(decode(139, [5; 6]), Syscall::RtSigreturn);
        assert_eq!(
            decode(133, [0x7f_0000_1000, HIGH | 8, 9, 9, 9, 9]),
            Syscall::RtSigsuspend { unewset: 0x7f_0000_1000, size: HIGH | 8 }
        );
    }

    #[test]
    fn decode_ioctl() {
        // musl passes the request as an `int`: the high half says nothing.
        assert_eq!(
            decode(29, [0x1_0000_0000, 0xffff_ffff_0000_5401, 0x7f_0000_1000, 9, 9, 9]),
            Syscall::Ioctl { fd: 0, cmd: 0x5401, arg: 0x7f_0000_1000 }
        );
    }

    #[test]
    fn decode_groups_and_sessions() {
        let junk = 0xdead_beef_0000_0000;
        assert_eq!(decode(154, [junk | 7, junk | 0xffff_ffff, 9, 9, 9, 9]), Syscall::Setpgid { pid: 7, pgid: -1 });
        assert_eq!(decode(155, [junk | 7, 9, 9, 9, 9, 9]), Syscall::Getpgid { pid: 7 });
        assert_eq!(decode(156, [junk | 0xffff_ffff, 9, 9, 9, 9, 9]), Syscall::Getsid { pid: -1 });
        assert_eq!(decode(157, [9; 6]), Syscall::Setsid);
    }

    #[test]
    fn decode_waiting_calls() {
        assert_eq!(
            decode(73, [0x7f_0000_1000, 0x1_0000_0002, 0x7f_0000_2000, 0x7f_0000_3000, 0x1_0000_0008, 9]),
            Syscall::Ppoll {
                ufds: 0x7f_0000_1000,
                nfds: 2,
                tsp: 0x7f_0000_2000,
                sigmask: 0x7f_0000_3000,
                size: 0x1_0000_0008
            }
        );
        assert_eq!(
            decode(101, [0x7f_0000_1000, 0x7f_0000_2000, 9, 9, 9, 9]),
            Syscall::Nanosleep { rqtp: 0x7f_0000_1000, rmtp: 0x7f_0000_2000 }
        );
    }

    #[test]
    fn decode_clock_calls() {
        const HIGH: u64 = 0x1_0000_0000;
        assert_eq!(
            decode(113, [HIGH | 1, 0x7f_0000_1000, 9, 9, 9, 9]),
            Syscall::ClockGettime { clock: 1, tp: 0x7f_0000_1000 }
        );
        assert_eq!(decode(114, [HIGH | 0xffff_ffff, 0, 9, 9, 9, 9]), Syscall::ClockGetres { clock: -1, tp: 0 });
        assert_eq!(
            decode(169, [0x7f_0000_1000, HIGH, 9, 9, 9, 9]),
            Syscall::Gettimeofday { tv: 0x7f_0000_1000, tz: HIGH }
        );
        assert_eq!(
            decode(115, [HIGH, HIGH | 1, 0x7f_0000_1000, HIGH, 9, 9]),
            Syscall::ClockNanosleep { clock: 0, flags: 1, rqtp: 0x7f_0000_1000, rmtp: HIGH }
        );
        assert_eq!(decode(128, [9; 6]), Syscall::RestartSyscall);
    }

    #[test]
    fn decode_reboot() {
        // `reboot(LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, CMD_POWER_OFF, 0)`:
        // 0xfee1dead does not fit an `int`, so `magic1` is negative.
        assert_eq!(
            decode(142, [0xfee1_dead, 672_274_793, 0x4321_fedc, 0, 9, 9]),
            Syscall::Reboot { magic1: 0xfee1_dead_u32 as i32, magic2: 672_274_793, cmd: 0x4321_fedc, arg: 0 }
        );
        // `int` and `unsigned int` keep the low 32 bits; the pointer stays 64-bit.
        assert_eq!(
            decode(142, [0xffff_ffff_fee1_dead, 0x1_0000_0005, 0x7_0000_0001, 0x1_0000_0000, 0, 0]),
            Syscall::Reboot { magic1: 0xfee1_dead_u32 as i32, magic2: 5, cmd: 1, arg: 0x1_0000_0000 }
        );
    }

    #[test]
    fn decode_getpid_getppid() {
        assert_eq!(decode(172, [5; 6]), Syscall::Getpid);
        assert_eq!(decode(173, [5; 6]), Syscall::Getppid);
    }
}
