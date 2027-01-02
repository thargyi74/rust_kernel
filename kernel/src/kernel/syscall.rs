// SPDX-License-Identifier: GPL-2.0-only
//! The system-call dispatcher. Linux counterpart: `invoke_syscall`
//! (`arch/arm64/kernel/syscall.c:38-55`), its table, and `sys_ni_syscall`
//! (`kernel/sys_ni.c:20-23`) for numbers with no call. A `match` on the
//! decoded call has no empty slots, so it needs no bounds check.

use crate::fs::dcache::sys_getcwd;
use crate::fs::exec::sys_execve;
use crate::fs::fcntl::sys_fcntl;
use crate::fs::file::sys_dup3;
use crate::fs::ioctl::sys_ioctl;
use crate::fs::namei::{sys_mkdirat, sys_unlinkat};
use crate::fs::open::{sys_chdir, sys_close, sys_openat};
use crate::fs::pipe::sys_pipe2;
use crate::fs::read_write::{sys_lseek, sys_read, sys_readv, sys_sendfile, sys_write, sys_writev};
use crate::fs::readdir::sys_getdents64;
use crate::fs::select::sys_ppoll;
use crate::fs::stat::{sys_fstat, sys_newfstatat};
use crate::kernel::exit::{sys_exit, sys_getpid, sys_getppid, sys_wait4};
use crate::kernel::fork::sys_clone;
use crate::kernel::reboot::sys_reboot;
use crate::kernel::sched::core::sys_sched_yield;
use crate::kernel::sched::gate;
use crate::kernel::sched::syscalls::{sys_getcpu, sys_sched_getaffinity, sys_sched_setaffinity};
use crate::kernel::signal::{
    sys_kill, sys_restart_syscall, sys_rt_sigaction, sys_rt_sigprocmask, sys_rt_sigreturn, sys_rt_sigsuspend, sys_tkill,
};
use crate::kernel::sys::{
    sys_getpgid, sys_getsid, sys_getuid, sys_set_tid_address, sys_setpgid, sys_setsid, sys_sync,
    sys_sysinfo, sys_umask, sys_uname,
};
use crate::mm::mmap::{sys_brk, sys_mmap, sys_munmap};
use crate::pr_info;
use crate::time::hrtimer::sys_nanosleep;
use crate::time::posix_timers::{sys_clock_getres, sys_clock_gettime, sys_clock_nanosleep, sys_gettimeofday};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::arch::native::syscall::{decode, syscall_name};
use klib::syscall::Syscall;
use klib::uapi::errno::ENOSYS;

/// A bit for each system-call number that `report_unknown` has named. Plain
/// loads and stores: if two CPUs are here at once, a bit can get lost, and a
/// line is printed twice.
static REPORTED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Prints a line for a system call that we do not have. One that Linux has is
/// named, and only the first time: a program may try it again and again.
fn report_unknown(nr: u64) {
    let word = usize::try_from(nr / 64).ok().and_then(|i| REPORTED.get(i));
    let (Some(name), Some(word)) = (syscall_name(nr), word) else {
        pr_info!("rust_kernel: unknown system call {}", nr);
        return;
    };
    let (seen, bit) = (word.load(Relaxed), 1u64 << (nr % 64));
    if seen & bit == 0 {
        word.store(seen | bit, Relaxed);
        pr_info!("rust_kernel: unknown system call {} ({})", nr, name);
    }
}

/// Runs system call `nr` with the argument registers `args`, and returns
/// what goes to `x0`.
pub fn invoke_syscall(nr: u64, args: [u64; 6]) -> i64 {
    #[cfg(feature = "test-smp-reserve")]
    if nr == crate::mm::reserve_test::NR_RESERVE {
        return crate::mm::reserve_test::sys_reserve(args);
    }
    if cfg!(feature = "test-smp-gate") {
        if nr == gate::NR_GATE {
            return gate::sys_gate(args);
        }
        let result = do_syscall(nr, args);
        gate::after_syscall(nr, &args, result);
        return result;
    }
    do_syscall(nr, args)
}

fn do_syscall(nr: u64, args: [u64; 6]) -> i64 {
    match decode(nr, args) {
        Syscall::Read { fd, buf, count } => sys_read(fd, buf, count),
        Syscall::Openat { dfd, filename, flags, mode } => sys_openat(dfd, filename, flags, mode),
        Syscall::Dup3 { oldfd, newfd, flags } => sys_dup3(oldfd, newfd, flags),
        Syscall::Mkdirat { dfd, pathname, mode } => sys_mkdirat(dfd, pathname, mode),
        Syscall::Unlinkat { dfd, pathname, flag } => sys_unlinkat(dfd, pathname, flag),
        Syscall::Close { fd } => sys_close(fd),
        Syscall::Newfstatat { dfd, filename, statbuf, flag } => sys_newfstatat(dfd, filename, statbuf, flag),
        Syscall::Fstat { fd, statbuf } => sys_fstat(fd, statbuf),
        Syscall::Getdents64 { fd, dirent, count } => sys_getdents64(fd, dirent, count),
        Syscall::Chdir { filename } => sys_chdir(filename),
        Syscall::Getcwd { buf, size } => sys_getcwd(buf, size),
        Syscall::Pipe2 { fildes, flags } => sys_pipe2(fildes, flags),
        Syscall::Write { fd, buf, count } => sys_write(fd, buf, count),
        Syscall::Exit { code } | Syscall::ExitGroup { code } => sys_exit(code),
        Syscall::Brk { brk } => sys_brk(brk),
        Syscall::Munmap { addr, len } => sys_munmap(addr, len),
        Syscall::Mmap { addr, len, prot, flags, fd, off } => sys_mmap(addr, len, prot, flags, fd, off),
        Syscall::Clone { flags, newsp, .. } => sys_clone(flags, newsp),
        Syscall::Wait4 { pid, wstatus, options, rusage } => sys_wait4(pid, wstatus, options, rusage),
        Syscall::Execve { filename, argv, envp } => sys_execve(filename, argv, envp),
        Syscall::Kill { pid, sig } => sys_kill(pid, sig),
        Syscall::Tkill { pid, sig } => sys_tkill(pid, sig),
        Syscall::RtSigaction { sig, act, oact, size } => sys_rt_sigaction(sig, act, oact, size),
        Syscall::RtSigprocmask { how, nset, oset, size } => sys_rt_sigprocmask(how, nset, oset, size),
        Syscall::RtSigsuspend { unewset, size } => sys_rt_sigsuspend(unewset, size),
        Syscall::RtSigreturn => sys_rt_sigreturn(),
        Syscall::SchedSetaffinity { pid, len, mask } => sys_sched_setaffinity(pid, len, mask),
        Syscall::SchedGetaffinity { pid, len, mask } => sys_sched_getaffinity(pid, len, mask),
        Syscall::SchedYield => sys_sched_yield(),
        Syscall::Reboot { magic1, magic2, cmd, arg } => sys_reboot(magic1, magic2, cmd, arg),
        Syscall::Fcntl { fd, cmd, arg } => sys_fcntl(fd, cmd, arg),
        Syscall::Ioctl { fd, cmd, arg } => sys_ioctl(fd, cmd, arg),
        Syscall::Lseek { fd, offset, whence } => sys_lseek(fd, offset, whence),
        Syscall::Readv { fd, vec, vlen } => sys_readv(fd, vec, vlen),
        Syscall::Sendfile { out_fd, in_fd, offset, count } => sys_sendfile(out_fd, in_fd, offset, count),
        Syscall::Writev { fd, vec, vlen } => sys_writev(fd, vec, vlen),
        Syscall::Ppoll { ufds, nfds, tsp, sigmask, size } => sys_ppoll(ufds, nfds, tsp, sigmask, size),
        Syscall::Nanosleep { rqtp, rmtp } => sys_nanosleep(rqtp, rmtp),
        Syscall::ClockGettime { clock, tp } => sys_clock_gettime(clock, tp),
        Syscall::ClockGetres { clock, tp } => sys_clock_getres(clock, tp),
        Syscall::ClockNanosleep { clock, flags, rqtp, rmtp } => sys_clock_nanosleep(clock, flags, rqtp, rmtp),
        Syscall::RestartSyscall => sys_restart_syscall(),
        Syscall::Gettimeofday { tv, tz } => sys_gettimeofday(tv, tz),
        Syscall::Setpgid { pid, pgid } => sys_setpgid(pid, pgid),
        Syscall::Getpgid { pid } => sys_getpgid(pid),
        Syscall::Getsid { pid } => sys_getsid(pid),
        Syscall::Setsid => sys_setsid(),
        Syscall::Uname { name } => sys_uname(name),
        Syscall::Sysinfo { info } => sys_sysinfo(info),
        Syscall::Umask { mask } => sys_umask(mask),
        Syscall::Sync => sys_sync(),
        Syscall::SetTidAddress { tidptr } => sys_set_tid_address(tidptr),
        Syscall::Getuid => sys_getuid(),
        Syscall::Getcpu { cpu, node } => sys_getcpu(cpu, node),
        Syscall::Getpid => sys_getpid(),
        Syscall::Getppid => sys_getppid(),
        Syscall::Unknown { nr } => {
            report_unknown(nr);
            -ENOSYS
        }
    }
}
