// SPDX-License-Identifier: GPL-2.0-only
//! The texts of the files in `/proc`, and its names. Linux counterpart:
//! `do_task_stat` (`fs/proc/array.c:466`), `fs/proc/{stat,meminfo,loadavg}.c`,
//! and `name_to_int` (`fs/proc/util.c:4`).
//!
//! `ps`, `top` and `free` read these texts, so every space counts. The kernel
//! collects the values first, and makes the text when it holds no lock any more.
//! No text has an address in it, neither of the kernel nor of a program.

use crate::mm::addr::PAGE_SIZE;
use crate::process::Pid;
use crate::sched::cputime::CpuTime;
use crate::sched::loadavg::load_parts;
use crate::time::HZ;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Times in `/proc` are in 1/100 s (`USER_HZ`,
/// `include/uapi/asm-generic/param.h:6`), whatever our own tick is.
const USER_HZ: u64 = 100;

/// `ns` nanoseconds in units of [`USER_HZ`] (`nsec_to_clock_t`).
fn clock_t(ns: u64) -> u64 {
    ns / (1_000_000_000 / USER_HZ)
}

/// What `/proc/PID/stat` tells about a process.
#[derive(Debug, Clone, Copy)]
pub struct PidStat<'a> {
    pub pid: Pid,
    pub comm: &'a [u8],
    /// `R` runs or is ready to, `S` sleeps, `T` is stopped, `Z` has ended.
    pub state: u8,
    pub ppid: Pid,
    pub pgid: Pid,
    pub sid: Pid,
    /// The group in front on its terminal, 0 for none; `None`: it has no
    /// terminal.
    pub tty: Option<Pid>,
    pub time: CpuTime,
    /// When it started, in nanoseconds since the boot.
    pub start_ns: u64,
    /// The size of its address space in bytes.
    pub vsize: u64,
    /// How many pages of it are in memory.
    pub rss: u64,
    /// The CPU on which it runs or ran last.
    pub cpu: u32,
}

/// The number of the only terminal, `/dev/console` (5:1), as `new_encode_dev`
/// gives it.
const CONSOLE: u64 = 0x501;

/// The line of `/proc/PID/stat`, with 52 fields (`do_task_stat`,
/// `array.c:466-669`). What we do not count is 0, and so is every address.
/// The name may hold spaces and brackets: a reader must look for the last `)`.
pub fn pid_stat(s: &PidStat<'_>) -> Vec<u8> {
    let (tty_nr, tty_pgrp) = match s.tty {
        Some(front) => (CONSOLE, i64::from(front)),
        None => (0, -1),
    };
    let (utime, stime) = (clock_t(s.time.user_ns), clock_t(s.time.system_ns));
    // Field 35 is an address where the task sleeps in old kernels. Since then it
    // only says whether it does.
    let wchan = u8::from(s.state != b'R');
    let mut text = format!("{} (", s.pid).into_bytes();
    text.extend_from_slice(s.comm);
    text.extend_from_slice(b") ");
    text.push(s.state);
    let ids = format!(" {} {} {} {tty_nr} {tty_pgrp}", s.ppid, s.pgid, s.sid);
    // Flags, four kinds of page faults, the times, and those of its children.
    let times = format!(" 0 0 0 0 0 {utime} {stime} 0 0");
    // Priority, nice value, threads, a timer, the start; the memory and its
    // limit.
    let memory = format!(" 20 0 1 0 {} {} {} {}", clock_t(s.start_ns), s.vsize, s.rss, u64::MAX);
    // Five addresses and four sets of signals. Then swap, the signal at the end
    // (`SIGCHLD`) and the CPU.
    let end = format!(" 0 0 0 0 0 0 0 0 0 {wchan} 0 0 17 {}", s.cpu);
    // Priority and policy, two times, seven addresses, the exit code.
    let rest = " 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
    for part in [ids.as_str(), &times, &memory, &end, rest] {
        text.extend_from_slice(part.as_bytes());
    }
    text
}

/// What `/proc/stat` tells about the machine.
#[derive(Debug, Clone, Copy)]
pub struct Stat<'a> {
    /// Each CPU that runs: its number, and its ticks in user mode, in the
    /// kernel and without work.
    pub cpus: &'a [(usize, [u64; 3])],
    /// How often a CPU has changed its task.
    pub switches: u64,
    /// The time of day at the boot, in seconds since 1970.
    pub boot_time: u64,
    /// How many processes there have been, or a few more.
    pub forks: u64,
    /// How many tasks run or are ready to run.
    pub running: u64,
}

/// The line of one CPU, or of all together: user, nice, system, idle, and six
/// times that we do not count.
fn cpu_line(name: &str, [user, system, idle]: [u64; 3]) -> String {
    let units = |ticks: u64| ticks * USER_HZ / HZ;
    format!("{name} {} 0 {} {} 0 0 0 0 0 0\n", units(user), units(system), units(idle))
}

/// The text of `/proc/stat` (`show_stat`, `stat.c:47`), without the line `intr`:
/// we do not count interrupts.
pub fn stat(s: &Stat<'_>) -> Vec<u8> {
    let sum = |i: usize| s.cpus.iter().map(|(_, ticks)| ticks[i]).sum::<u64>();
    // Two spaces after the first `cpu`.
    let mut text = cpu_line("cpu ", [sum(0), sum(1), sum(2)]);
    for (cpu, ticks) in s.cpus {
        text += &cpu_line(&format!("cpu{cpu}"), *ticks);
    }
    // Nobody waits for a disk.
    text += &format!(
        "ctxt {}\nbtime {}\nprocesses {}\nprocs_running {}\nprocs_blocked 0\n",
        s.switches, s.boot_time, s.forks, s.running
    );
    text.into_bytes()
}

/// What `/proc/meminfo` tells, in pages.
#[derive(Debug, Clone, Copy)]
pub struct MemInfo {
    pub total: u64,
    pub free: u64,
    /// So many free pages no program can get.
    pub reserve: u64,
    /// The pages of the kernel's heap.
    pub slab: u64,
}

/// The text of `/proc/meminfo` (`meminfo_proc_show`, `meminfo.c:34`). We have no
/// swap, no buffers and no cache of a disk.
pub fn meminfo(m: &MemInfo) -> Vec<u8> {
    let lines = [
        ("MemTotal:", m.total),
        ("MemFree:", m.free),
        ("MemAvailable:", m.free.saturating_sub(m.reserve)),
        ("Buffers:", 0),
        ("Cached:", 0),
        ("SwapTotal:", 0),
        ("SwapFree:", 0),
        ("Shmem:", 0),
        ("Slab:", m.slab),
        ("SReclaimable:", 0),
    ];
    let line = |(name, pages): (&str, u64)| format!("{name:<16}{:>8} kB\n", pages * (PAGE_SIZE / 1024));
    lines.into_iter().map(line).collect::<String>().into_bytes()
}

/// The text of `/proc/loadavg` (`loadavg.c:14`): the load for 1, 5 and 15
/// minutes, how many tasks run of how many, and the last PID.
pub fn loadavg(load: [u64; 3], running: u64, all: u64, last_pid: Pid) -> Vec<u8> {
    let [one, five, fifteen] = load.map(load_parts).map(|(whole, part)| format!("{whole}.{part:02}"));
    format!("{one} {five} {fifteen} {running}/{all} {last_pid}\n").into_bytes()
}

/// The most bytes that `/proc/PID/cmdline` keeps.
pub const CMDLINE_MAX: usize = 4096;

/// The text of `/proc/PID/cmdline`: the arguments, each with a NUL after it, cut
/// after [`CMDLINE_MAX`] bytes. Linux reads them from the memory of the process,
/// which can change them (`get_mm_cmdline`, `base.c:283`). Our kernel keeps this
/// copy from the `execve`.
pub fn cmdline(argv: &[&[u8]]) -> Vec<u8> {
    let bytes = argv.iter().flat_map(|arg| arg.iter().chain(b"\0"));
    bytes.take(CMDLINE_MAX).copied().collect()
}

/// A name in `/proc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcName {
    Stat,
    MemInfo,
    LoadAvg,
    /// The directory of a process, if there is one with this number.
    Pid(Pid),
}

/// What `name` can be in `/proc`. A PID is written in one way only: digits, and
/// no 0 in front (`name_to_int`).
pub fn root_name(name: &[u8]) -> Option<ProcName> {
    match name {
        b"stat" => Some(ProcName::Stat),
        b"meminfo" => Some(ProcName::MemInfo),
        b"loadavg" => Some(ProcName::LoadAvg),
        [b'1'..=b'9', ..] => {
            let more = |n: Pid, &b: &u8| {
                let digit = b.is_ascii_digit().then(|| Pid::from(b - b'0'))?;
                n.checked_mul(10)?.checked_add(digit)
            };
            name.iter().try_fold(0, more).map(ProcName::Pid)
        }
        _ => None,
    }
}

/// The place of process `n` in the listing of `/proc` is `PID_POS + n`
/// (`FIRST_PROCESS_ENTRY`, `fs/proc/internal.h:162`). So a listing goes on in the
/// right place, whoever has ended meanwhile.
pub const PID_POS: u64 = 256;

#[cfg(test)]
mod tests {
    use super::*;

    const PROCESS: PidStat<'static> = PidStat {
        pid: 17,
        comm: b"a) R 1 (b",
        state: b'S',
        ppid: 1,
        pgid: 17,
        sid: 17,
        tty: Some(17),
        time: CpuTime { user_ns: 50_000_000, system_ns: 20_000_000 },
        start_ns: 12_340_000_000,
        vsize: 8 << 20,
        rss: 3,
        cpu: 2,
    };

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn pid_stat_line() {
        assert_eq!(
            text(pid_stat(&PROCESS)),
            "17 (a) R 1 (b) S 1 17 17 1281 17 0 0 0 0 0 5 2 0 0 20 0 1 0 1234 8388608 3 18446744073709551615 \
             0 0 0 0 0 0 0 0 0 1 0 0 17 2 0 0 0 0 0 0 0 0 0 0 0 0 0\n"
        );
    }

    #[test]
    fn pid_stat_without_a_terminal() {
        let line = text(pid_stat(&PidStat { state: b'R', tty: None, ..PROCESS }));
        let (_, rest) = line.strip_suffix('\n').unwrap().rsplit_once(") ").unwrap();
        // The PID and the name come before: `rest[0]` is field 3.
        let rest: Vec<&str> = rest.split(' ').collect();
        assert_eq!(rest.len(), 50);
        assert_eq!((rest[0], rest[7 - 3], rest[8 - 3], rest[35 - 3]), ("R", "0", "-1", "0"));
    }

    #[test]
    fn pid_stat_with_a_name_that_is_no_text() {
        let line = pid_stat(&PidStat { comm: b"\xff\xfe", ..PROCESS });
        assert!(line.starts_with(b"17 (\xff\xfe) S 1 "));
    }

    #[test]
    fn stat_text() {
        let s = Stat {
            cpus: &[(0, [250, 500, 2500]), (1, [0, 0, 250])],
            switches: 9,
            boot_time: 1_767_323_045,
            forks: 40,
            running: 2,
        };
        assert_eq!(
            text(stat(&s)),
            "cpu  100 0 200 1100 0 0 0 0 0 0\ncpu0 100 0 200 1000 0 0 0 0 0 0\ncpu1 0 0 0 100 0 0 0 0 0 0\n\
             ctxt 9\nbtime 1767323045\nprocesses 40\nprocs_running 2\nprocs_blocked 0\n"
        );
    }

    #[test]
    fn meminfo_text() {
        let info = text(meminfo(&MemInfo { total: 131_072, free: 100, reserve: 40, slab: 7 }));
        let lines: Vec<&str> = info.lines().collect();
        assert_eq!(
            lines,
            [
                "MemTotal:         524288 kB",
                "MemFree:             400 kB",
                "MemAvailable:        240 kB",
                "Buffers:               0 kB",
                "Cached:                0 kB",
                "SwapTotal:             0 kB",
                "SwapFree:              0 kB",
                "Shmem:                 0 kB",
                "Slab:                 28 kB",
                "SReclaimable:          0 kB",
            ]
        );
        assert!(info.ends_with(" kB\n"));
        let info = text(meminfo(&MemInfo { total: 131_072, free: 40, reserve: 100, slab: 0 }));
        assert!(info.contains("MemAvailable:          0 kB\n"));
    }

    #[test]
    fn loadavg_text() {
        assert_eq!(text(loadavg([1299, 378, 132], 1, 12, 40)), "0.63 0.18 0.06 1/12 40\n");
        assert_eq!(text(loadavg([2048, 4096, 0], 0, 3, 7)), "1.00 2.00 0.00 0/3 7\n");
    }

    #[test]
    fn cmdline_text() {
        assert_eq!(cmdline(&[b"ps", b"", b"-o x"]), b"ps\0\0-o x\0");
        assert_eq!(cmdline(&[]), b"");
        let long = [b'a'; 5000];
        let cut = cmdline(&[b"x", &long, b"y"]);
        assert_eq!((cut.len(), &cut[..3], cut[CMDLINE_MAX - 1]), (CMDLINE_MAX, &b"x\0a"[..], b'a'));
        // The last NUL still fits, or just does not.
        assert_eq!(cmdline(&[&long[..CMDLINE_MAX - 1]]).last(), Some(&0));
        assert_eq!(cmdline(&[&long[..CMDLINE_MAX]]).last(), Some(&b'a'));
    }

    #[test]
    fn names() {
        assert_eq!(root_name(b"17"), Some(ProcName::Pid(17)));
        assert_eq!(root_name(b"4294967295"), Some(ProcName::Pid(u32::MAX)));
        for name in ["017", "0", "+1", "-1", "1x", "1 ", "", "4294967296", "99999999999999999999", "self"] {
            assert_eq!(root_name(name.as_bytes()), None, "{name}");
        }
        assert_eq!(root_name(b"stat"), Some(ProcName::Stat));
        assert_eq!(root_name(b"meminfo"), Some(ProcName::MemInfo));
        assert_eq!(root_name(b"loadavg"), Some(ProcName::LoadAvg));
        assert_eq!(root_name(b"statx"), None);
    }
}
