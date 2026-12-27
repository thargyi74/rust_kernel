// SPDX-License-Identifier: GPL-2.0-only
//! System-call numbers, the value user code puts in `x8`. Linux
//! counterpart: `scripts/syscall.tbl` (the generic table that arm64 uses),
//! from which `include/uapi/asm-generic/unistd.h` is made.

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
