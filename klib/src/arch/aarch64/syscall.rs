// SPDX-License-Identifier: GPL-2.0-only
//! System-call numbers on ARM64, the value user code puts in `x8`, and the
//! call that each one names. Linux counterpart: `scripts/syscall.tbl` (the
//! generic table that arm64 uses), from which
//! `include/uapi/asm-generic/unistd.h` is made, and the table lookup in
//! `invoke_syscall` (`arch/arm64/kernel/syscall.c:38-55`).

pub use super::syscall_names::syscall_name;
use crate::syscall::{Call, Syscall};

/// `getcwd(buf, size)` (`syscall.tbl:29`).
pub const NR_GETCWD: u64 = 17;
/// `dup3(oldfd, newfd, flags)` (`syscall.tbl:36`).
pub const NR_DUP3: u64 = 24;
/// `fcntl(fd, cmd, arg)` (`syscall.tbl:38`).
pub const NR_FCNTL: u64 = 25;
/// `ioctl(fd, cmd, arg)` (`syscall.tbl:42`).
pub const NR_IOCTL: u64 = 29;
/// `mkdirat(dfd, pathname, mode)` (`syscall.tbl:47`).
pub const NR_MKDIRAT: u64 = 34;
/// `unlinkat(dfd, pathname, flag)` (`syscall.tbl:48`).
pub const NR_UNLINKAT: u64 = 35;
/// `chdir(filename)` (`syscall.tbl:67`).
pub const NR_CHDIR: u64 = 49;
/// `openat(dfd, filename, flags, mode)` (`syscall.tbl:74`).
pub const NR_OPENAT: u64 = 56;
/// `close(fd)` (`syscall.tbl:75`).
pub const NR_CLOSE: u64 = 57;
/// `pipe2(fildes, flags)` (`syscall.tbl:77`).
pub const NR_PIPE2: u64 = 59;
/// `getdents64(fd, dirent, count)` (`syscall.tbl:79`).
pub const NR_GETDENTS64: u64 = 61;
/// `lseek(fd, offset, whence)` (`syscall.tbl:81`).
pub const NR_LSEEK: u64 = 62;
/// `read(fd, buf, count)` (`syscall.tbl:82`).
pub const NR_READ: u64 = 63;
/// `write(fd, buf, count)` (`syscall.tbl:83`).
pub const NR_WRITE: u64 = 64;
/// `readv(fd, vec, vlen)` (`syscall.tbl:84`).
pub const NR_READV: u64 = 65;
/// `writev(fd, vec, vlen)` (`syscall.tbl:85`).
pub const NR_WRITEV: u64 = 66;
/// `sendfile(out_fd, in_fd, offset, count)` (`syscall.tbl:91`).
pub const NR_SENDFILE: u64 = 71;
/// `ppoll(ufds, nfds, tsp, sigmask, sigsetsize)` (`syscall.tbl:95`).
pub const NR_PPOLL: u64 = 73;
/// `newfstatat(dfd, filename, statbuf, flag)` (`syscall.tbl:102`).
pub const NR_NEWFSTATAT: u64 = 79;
/// `fstat(fd, statbuf)` (`syscall.tbl:104`).
pub const NR_FSTAT: u64 = 80;
/// `sync()` (`syscall.tbl:105`).
pub const NR_SYNC: u64 = 81;
/// `exit(code)` (`syscall.tbl:120`).
pub const NR_EXIT: u64 = 93;
/// `exit_group(code)` (`syscall.tbl:121`).
pub const NR_EXIT_GROUP: u64 = 94;
/// `set_tid_address(tidptr)` (`syscall.tbl:123`).
pub const NR_SET_TID_ADDRESS: u64 = 96;
/// `nanosleep(rqtp, rmtp)` (`syscall.tbl:130`).
pub const NR_NANOSLEEP: u64 = 101;
/// `clock_gettime(clock, tp)` (`syscall.tbl:146`).
pub const NR_CLOCK_GETTIME: u64 = 113;
/// `clock_getres(clock, tp)` (`syscall.tbl:148`).
pub const NR_CLOCK_GETRES: u64 = 114;
/// `clock_nanosleep(clock, flags, rqtp, rmtp)` (`syscall.tbl:150`).
pub const NR_CLOCK_NANOSLEEP: u64 = 115;
/// `sched_setaffinity(pid, len, mask)` (`syscall.tbl:157`).
pub const NR_SCHED_SETAFFINITY: u64 = 122;
/// `sched_getaffinity(pid, len, mask)` (`syscall.tbl:158`).
pub const NR_SCHED_GETAFFINITY: u64 = 123;
/// `sched_yield()` (`syscall.tbl:159`).
pub const NR_SCHED_YIELD: u64 = 124;
/// `restart_syscall()` (`syscall.tbl:164`).
pub const NR_RESTART_SYSCALL: u64 = 128;
/// `kill(pid, sig)` (`syscall.tbl:165`).
pub const NR_KILL: u64 = 129;
/// `tkill(pid, sig)` (`syscall.tbl:166`).
pub const NR_TKILL: u64 = 130;
/// `rt_sigsuspend(unewset, sigsetsize)` (`syscall.tbl:169`).
pub const NR_RT_SIGSUSPEND: u64 = 133;
/// `rt_sigaction(sig, act, oact, sigsetsize)` (`syscall.tbl:170`).
pub const NR_RT_SIGACTION: u64 = 134;
/// `rt_sigprocmask(how, nset, oset, sigsetsize)` (`syscall.tbl:171`).
pub const NR_RT_SIGPROCMASK: u64 = 135;
/// `rt_sigreturn()` (`syscall.tbl:176`).
pub const NR_RT_SIGRETURN: u64 = 139;
/// `reboot(magic1, magic2, cmd, arg)` (`syscall.tbl:179`).
pub const NR_REBOOT: u64 = 142;
/// `setpgid(pid, pgid)` (`syscall.tbl:191`).
pub const NR_SETPGID: u64 = 154;
/// `getpgid(pid)` (`syscall.tbl:192`).
pub const NR_GETPGID: u64 = 155;
/// `getsid(pid)` (`syscall.tbl:193`).
pub const NR_GETSID: u64 = 156;
/// `setsid()` (`syscall.tbl:194`).
pub const NR_SETSID: u64 = 157;
/// `uname(name)` (`syscall.tbl:197`).
pub const NR_UNAME: u64 = 160;
/// `umask(mask)` (`syscall.tbl:204`).
pub const NR_UMASK: u64 = 166;
/// `getcpu(cpu, node, unused)` (`syscall.tbl:206`).
pub const NR_GETCPU: u64 = 168;
/// `gettimeofday(tv, tz)` (`syscall.tbl:208`).
pub const NR_GETTIMEOFDAY: u64 = 169;
/// `getpid()` (`syscall.tbl:213`).
pub const NR_GETPID: u64 = 172;
/// `getppid()` (`syscall.tbl:214`).
pub const NR_GETPPID: u64 = 173;
/// `getuid()` (`syscall.tbl:215`).
pub const NR_GETUID: u64 = 174;
/// `geteuid()` (`syscall.tbl:216`).
pub const NR_GETEUID: u64 = 175;
/// `getgid()` (`syscall.tbl:217`).
pub const NR_GETGID: u64 = 176;
/// `getegid()` (`syscall.tbl:218`).
pub const NR_GETEGID: u64 = 177;
/// `sysinfo(info)` (`syscall.tbl:220`).
pub const NR_SYSINFO: u64 = 179;
/// `brk(brk)` (`syscall.tbl:258`).
pub const NR_BRK: u64 = 214;
/// `munmap(addr, len)` (`syscall.tbl:259`).
pub const NR_MUNMAP: u64 = 215;
/// `clone(flags, newsp, parent_tid, tls, child_tid)` (`syscall.tbl:264`).
pub const NR_CLONE: u64 = 220;
/// `execve(filename, argv, envp)` (`syscall.tbl:265`).
pub const NR_EXECVE: u64 = 221;
/// `mmap(addr, len, prot, flags, fd, off)` (`syscall.tbl:267`).
pub const NR_MMAP: u64 = 222;
/// `wait4(pid, wstatus, options, rusage)` (`syscall.tbl:309`).
pub const NR_WAIT4: u64 = 260;

/// The call that `nr` (from `x8`) names, with its arguments (from
/// `x0`–`x5`).
pub fn decode(nr: u64, args: [u64; 6]) -> Syscall {
    let call = match nr {
        NR_GETCWD => Call::Getcwd,
        NR_CHDIR => Call::Chdir,
        NR_GETDENTS64 => Call::Getdents64,
        NR_NEWFSTATAT => Call::Newfstatat,
        NR_FSTAT => Call::Fstat,
        NR_DUP3 => Call::Dup3,
        NR_MKDIRAT => Call::Mkdirat,
        NR_UNLINKAT => Call::Unlinkat,
        NR_OPENAT => Call::Openat,
        NR_CLOSE => Call::Close,
        NR_PIPE2 => Call::Pipe2,
        NR_READ => Call::Read,
        NR_WRITE => Call::Write,
        NR_EXIT => Call::Exit,
        NR_EXIT_GROUP => Call::ExitGroup,
        NR_BRK => Call::Brk,
        NR_MUNMAP => Call::Munmap,
        NR_MMAP => Call::Mmap,
        NR_CLONE => Call::Clone,
        NR_EXECVE => Call::Execve,
        NR_WAIT4 => Call::Wait4,
        NR_SCHED_SETAFFINITY => Call::SchedSetaffinity,
        NR_SCHED_GETAFFINITY => Call::SchedGetaffinity,
        NR_SCHED_YIELD => Call::SchedYield,
        NR_KILL => Call::Kill,
        NR_TKILL => Call::Tkill,
        NR_RT_SIGACTION => Call::RtSigaction,
        NR_RT_SIGPROCMASK => Call::RtSigprocmask,
        NR_RT_SIGSUSPEND => Call::RtSigsuspend,
        NR_RT_SIGRETURN => Call::RtSigreturn,
        NR_REBOOT => Call::Reboot,
        NR_FCNTL => Call::Fcntl,
        NR_IOCTL => Call::Ioctl,
        NR_LSEEK => Call::Lseek,
        NR_READV => Call::Readv,
        NR_SENDFILE => Call::Sendfile,
        NR_WRITEV => Call::Writev,
        NR_PPOLL => Call::Ppoll,
        NR_NANOSLEEP => Call::Nanosleep,
        NR_CLOCK_GETTIME => Call::ClockGettime,
        NR_CLOCK_GETRES => Call::ClockGetres,
        NR_CLOCK_NANOSLEEP => Call::ClockNanosleep,
        NR_RESTART_SYSCALL => Call::RestartSyscall,
        NR_GETTIMEOFDAY => Call::Gettimeofday,
        NR_SYNC => Call::Sync,
        NR_SET_TID_ADDRESS => Call::SetTidAddress,
        NR_SETPGID => Call::Setpgid,
        NR_GETPGID => Call::Getpgid,
        NR_GETSID => Call::Getsid,
        NR_SETSID => Call::Setsid,
        NR_UNAME => Call::Uname,
        NR_SYSINFO => Call::Sysinfo,
        NR_UMASK => Call::Umask,
        NR_GETUID | NR_GETEUID | NR_GETGID | NR_GETEGID => Call::Getuid,
        NR_GETCPU => Call::Getcpu,
        NR_GETPID => Call::Getpid,
        NR_GETPPID => Call::Getppid,
        nr => return Syscall::Unknown { nr },
    };
    call.with_args(args)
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
