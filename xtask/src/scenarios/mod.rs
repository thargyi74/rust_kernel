// SPDX-License-Identifier: GPL-2.0-only
//! The QEMU boot scenarios that `cargo xtask test` runs. Each one boots the
//! kernel, captures the serial console and checks it. Here are the texts that
//! every architecture prints, and what is typed; the scenarios themselves and
//! the texts of one architecture are in its own file.

mod aarch64;
mod x86_64;

use crate::arch::Arch;
use crate::bootlog::Expect;
use crate::initramfs::Archive;
use crate::script::Step;
use std::time::Duration;

pub struct Scenario {
    pub name: &'static str,
    /// Cargo features of the `vmlinux` package to build with.
    pub features: &'static [&'static str],
    /// The boot archive in the kernel.
    pub archive: Archive,
    /// Value of QEMU's `-machine` option.
    pub machine: &'static str,
    /// Value of QEMU's `-cpu` option, if it is not the usual one.
    pub cpu: Option<&'static str>,
    /// How many CPUs the machine has (QEMU's `-smp`).
    pub cpus: u32,
    /// The kernel's boot command line (QEMU's `-append`); none if empty.
    pub cmdline: &'static str,
    /// What to type, and when. With an empty script stdin is closed.
    pub script: &'static [Step],
    pub expect: Expect,
    /// The system calls that the kernel may report as unknown; `None` if
    /// that is not checked.
    pub allowed_unknown: Option<&'static [&'static str]>,
    /// A run longer than this is a hang, and fails. As a rule it is twice the time
    /// that the scenario takes on the test PC, so a busy PC is no failure.
    pub timeout: Duration,
}

/// The scenarios of `arch`, in the order in which `cargo xtask test` runs them.
pub fn scenarios(arch: Arch) -> &'static [Scenario] {
    match arch {
        Arch::Aarch64 => aarch64::SCENARIOS,
        Arch::X86_64 => x86_64::SCENARIOS,
    }
}

/// What QEMU writes when an x86-64 CPU cannot report a fault and resets
/// (`-d cpu_reset`). A scenario that forbids it gets that option.
pub const TRIPLE_FAULT: &str = "Triple fault";

/// 5,000 letters and a new line: more than the terminal keeps of one line.
/// `ttytest` step 4 knows the rule for the letters.
const LONG_LINE: [u8; 5001] = {
    let mut line = [b'\n'; 5001];
    let mut i = 0;
    while i < 5000 {
        line[i] = b'a' + (i % 26) as u8;
        i += 1;
    }
    line
};

/// Ten lines for `ttytest` step 17: `line NN` with the numbers from `first` on.
const fn ten_lines(first: u8) -> [u8; 80] {
    let mut text = [0; 80];
    let mut i = 0;
    while i < 10 {
        let n = first + i as u8;
        let line = [b'l', b'i', b'n', b'e', b' ', b'0' + n / 10, b'0' + n % 10, b'\r'];
        let mut j = 0;
        while j < 8 {
            text[8 * i + j] = line[j];
            j += 1;
        }
        i += 1;
    }
    text
}
const LINES_0: [u8; 80] = ten_lines(0);
const LINES_10: [u8; 80] = ten_lines(10);
const LINES_20: [u8; 80] = ten_lines(20);
const LINES_30: [u8; 80] = ten_lines(30);

/// The names in the kernel's lines about unknown system calls, in order; for
/// a call that Linux does not have either, its number.
pub fn unknown_calls(output: &str) -> Vec<String> {
    let calls = output.lines().filter_map(|line| line.split_once("rust_kernel: unknown system call "));
    calls
        .map(|(_, call)| match call.split_once('(') {
            Some((_, name)) => name.trim_end().trim_end_matches(')').to_string(),
            None => call.trim_end().to_string(),
        })
        .collect()
}

/// A step that only waits.
const fn wait(wait: &'static str) -> Step {
    Step { wait, send: b"" }
}

/// The calls that busybox makes and our kernel does not have (M6 plan,
/// Decision 15): `uptime` and `poweroff` ask for a `socket`, and go on without
/// it. The kernel names a call only the first time.
const BUSYBOX_UNKNOWN: &[&str] = &["socket"];

/// The scenario `busybox`, up to the name of the machine, which `uname` prints.
/// Quotes split a word in each line that is typed, so its echo is never taken
/// for the answer. The prompt is the directory, then
/// ` # `; the shell writes `~` for `/`, because `HOME` is `/`. Enter sends `\r`,
/// as a keyboard does.
const BUSYBOX_TO_UNAME: &[Step] = &[
    Step { wait: "~ # ", send: b"echo he''llo\r" },
    wait("hello"),
    // One name in a line, so sorted from top to bottom. In columns, the order
    // changes with every new program.
    Step { wait: "~ # ", send: b"ls -1 /; echo \"ls=$?\"\r" },
    wait("etc"),
    wait("pipetest"),
    wait("ls=0"),
    Step { wait: "~ # ", send: b"cat /etc/link-a -\r" },
    // Now `cat` runs, so the terminal is in line mode.
    Step { wait: "linked", send: b"typed line\r" },
    // The echo, and then the line from `cat`.
    wait("typed line"),
    Step { wait: "typed line", send: b"\x04" },
    Step { wait: "~ # ", send: b"false; echo \"st=$?\"\r" },
    wait("st=1"),
    Step { wait: "~ # ", send: b"echo \"n=$(ls / | grep et''c | wc -l)\"\r" },
    wait("n=1"),
    Step { wait: "~ # ", send: b"echo da''ta > /tmp/f; echo mo''re >> /tmp/f; cat /tmp/f\r" },
    wait("data"),
    wait("more"),
    // The day at which the machine starts (`RTC_BASE`).
    Step { wait: "~ # ", send: b"date +%Y/%m/%d\r" },
    wait("2026/01/02"),
    Step { wait: "~ # ", send: b"mkdir -p /tmp/x/y && echo ma\"\"de\r" },
    wait("made"),
    Step { wait: "~ # ", send: b"rmdir /tmp/x/y /tmp/x && echo go\"\"ne\r" },
    wait("gone"),
    // The second shell is a child, and a new program.
    Step { wait: "~ # ", send: b"umask; (umask 77; sh -c umask)\r" },
    wait("0022"),
    wait("0077"),
    // What reads `/proc`. A kernel thread has no arguments, so `ps` shows its
    // name in brackets.
    Step { wait: "~ # ", send: b"ps\r" },
    wait("COMMAND"),
    wait("[ttyd]"),
    Step { wait: "~ # ", send: b"top -b -n 1 | head -n 5\r" },
    wait("Mem:"),
    wait("CPU:"),
    wait("Load average:"),
    Step { wait: "~ # ", send: b"free\r" },
    wait("Mem:"),
    wait("Swap:"),
    Step { wait: "~ # ", send: b"uptime\r" },
    wait("load average:"),
    Step { wait: "~ # ", send: b"cd /e''tc; pwd; /bin/busybox uname -m\r" },
    wait("/etc"),
];

/// The rest of the scenario `busybox`, after the name of the machine.
const BUSYBOX_AFTER_UNAME: &[Step] = &[
    Step { wait: "/etc # ", send: b"(sleep 1; echo sl''ept) & wait; echo \"w=$?\"\r" },
    wait("slept"),
    wait("w=0"),
    Step { wait: "/etc # ", send: b"poweroff -f\r" },
];

/// Ctrl-Z and the commands of the shell that go with it (M7 leftovers plan,
/// Task 7). The shell's own words, such as `Stopped`, are those of musl's
/// `strsignal`.
const JOBS_SCRIPT: &[Step] = &[
    // This shell is PID 1. Nobody could continue its jobs, so Ctrl-Z stops
    // nothing, and the sleep takes as long as ever.
    Step { wait: "~ # ", send: b"sh -c 'echo up\"\"1; exec sleep 2'\r" },
    Step { wait: "up1", send: b"\x1a" },
    wait("^Z"),
    Step { wait: "~ # ", send: b"echo \"z=$?\"\r" },
    wait("z=0"),
    // The jobs of a second shell have a parent that can. This job starts no
    // program: a shell uses `vfork` for that, and a Ctrl-Z between the `vfork`
    // and the exec stops only the child. The shell then waits for it and never
    // stops, in Linux too.
    Step { wait: "~ # ", send: b"sh\r" },
    Step { wait: "~ # ", send: b"sh -c 'trap \"echo wo\"\"ken\" CONT; echo up\"\"2; while :; do :; done'\r" },
    Step { wait: "up2", send: b"\x1a" },
    wait("Stopped"),
    Step { wait: "~ # ", send: b"jobs\r" },
    wait("Stopped"),
    // The `sleep` gives the job the time to say it before the next prompt.
    Step { wait: "~ # ", send: b"bg; sleep 1\r" },
    wait("woken"),
    Step { wait: "~ # ", send: b"jobs\r" },
    wait("Running"),
    Step { wait: "~ # ", send: b"fg\r" },
    // Only now it is surely in front.
    Step { wait: "woken", send: b"\x1a" },
    wait("Stopped"),
    Step { wait: "~ # ", send: b"fg\r" },
    Step { wait: "woken", send: b"\x03" },
    Step { wait: "~ # ", send: b"echo \"f=$?\"\r" },
    wait("f=130"),
    // The shell tells of a change once, before its next prompt. The `sleep` in
    // the same line gives `cat` the time to stop before that prompt, and later to
    // die. At a prompt of its own it could come too late: `cat` may stop so early
    // that the shell has told of it already.
    Step { wait: "~ # ", send: b"cat & sleep 1\r" },
    wait("Stopped (tty input)"),
    Step { wait: "~ # ", send: b"kill -9 %1; sleep 1\r" },
    wait("Killed"),
    Step { wait: "~ # ", send: b"jobs; echo no\"\"jobs\r" },
    wait("nojobs"),
    Step { wait: "~ # ", send: b"exit\r" },
];

/// The end of the scenario `busybox-ctrl-c`. A program that a signal must end has
/// printed something itself before the key is typed. A key that comes earlier
/// reaches the shell, which is still in raw mode. And busybox's shell, also one
/// that runs a script, ignores Ctrl-\ until it starts the program.
const CTRL_C_SCRIPT: &[Step] = &[
    Step { wait: "~ # ", send: b"cat /etc/link-a -\r" },
    Step { wait: "linked", send: b"half\x03" },
    wait("half^C"),
    Step { wait: "~ # ", send: b"echo \"st=$?\"\r" },
    wait("st=130"),
    Step { wait: "~ # ", send: b"cat /etc/link-a -\r" },
    Step { wait: "linked", send: b"\x1c" },
    wait("^\\"),
    Step { wait: "~ # ", send: b"echo \"st=$?\"\r" },
    wait("st=131"),
    Step { wait: "~ # ", send: b"ls / | cat > /dev/null; echo \"p=$?\"\r" },
    wait("p=0"),
    Step { wait: "~ # ", send: b"poweroff -f\r" },
];

/// Ctrl-C ends a program that makes no system call, on whatever CPU it runs.
/// It has said that it runs before the key is typed.
const CTRL_C_BUSY: &[Step] = &[
    Step { wait: "~ # ", send: b"sh -c 'echo spin-re\"\"ady; while :; do :; done'\r" },
    Step { wait: "spin-ready", send: b"\x03" },
    wait("^C"),
    Step { wait: "~ # ", send: b"echo \"st=$?\"\r" },
    wait("st=130"),
];

/// The scenario `busybox-ctrl-c`.
const CTRL_C_PARTS: &[&[Step]] = &[JOBS_SCRIPT, CTRL_C_SCRIPT];
const CTRL_C_ALL_SCRIPT: [Step; total(CTRL_C_PARTS)] = join(CTRL_C_PARTS);

/// The scenario `busybox-ctrl-c-smp`: [`CTRL_C_BUSY`], and then all of
/// `busybox-ctrl-c`.
const CTRL_C_SMP_PARTS: &[&[Step]] = &[CTRL_C_BUSY, JOBS_SCRIPT, CTRL_C_SCRIPT];
const CTRL_C_SMP_SCRIPT: [Step; total(CTRL_C_SMP_PARTS)] = join(CTRL_C_SMP_PARTS);

/// The leak self-test, which runs before the shell, runs programs that fault
/// on purpose. After the last self-test no program may.
const NO_FAULT_IN_THE_SHELL: (&str, &[&str]) = ("rust_kernel: scheduler self-test OK", &["unhandled exception"]);

/// All the texts, or steps, of `parts`, one part after the other. `N` is
/// [`total`].
const fn join<T: Copy, const N: usize>(parts: &[&[T]]) -> [T; N] {
    let mut all = [parts[0][0]; N];
    let (mut n, mut part) = (0, 0);
    while part < parts.len() {
        let mut i = 0;
        while i < parts[part].len() {
            all[n] = parts[part][i];
            n += 1;
            i += 1;
        }
        part += 1;
    }
    assert!(n == N);
    all
}

/// How many entries `parts` have together.
const fn total<T>(parts: &[&[T]]) -> usize {
    let (mut n, mut part) = (0, 0);
    while part < parts.len() {
        n += parts[part].len();
        part += 1;
    }
    n
}

/// `kernel_init` starts the other CPUs, and there are none.
const ONE_CPU: &[&str] = &["smp: Brought up 1 node, 1 CPU"];

/// It has started three more.
const FOUR_CPUS: &[&str] = &["smp: Brought up 1 node, 4 CPUs", "rust_kernel: smp self-test OK (4 CPUs answered)"];

/// The kernel's last self-tests, and the programs that `init` runs one after
/// the other. The lines are in this order on any number of CPUs: `init` waits
/// for each program, and the programs wait for the children that print. The
/// architecture's `FAULTS` come next, and then [`PROGRAMS_AFTER_FAULTS`].
const PROGRAMS_BEFORE_FAULTS: &[&str] = &[
    // Then it unpacks the built-in archive.
    "rust_kernel: rootfs: 30 entries unpacked from the built-in initramfs",
    "rust_kernel: path walk self-test OK",
    // PID 1 is `kernel_init`; its children take PIDs 2-5.
    "rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)",
    // Five runs of each after a warm-up leave every live count as
    // it was.
    "rust_kernel: leak self-test OK (5 runs of forktest, fstest, pipetest, vforktest, vforksmp, memtest, sigtest, \
     proctest and smptest; pages, files, pipes, scratch, tasks, address spaces and sleepers unchanged)",
    "rust_kernel: scheduler self-test OK (sched-a ",
    // PID 1 execs /init, which runs each program as its child.
    // The PIDs are not pinned: the leak test uses a number of
    // them that depends on forktest. The first user program, at
    // EL0 (Review Focus 1-3):
    "Hello from EL0!",
    "hello: argc 1, argv[0] hello",
    "hello: envp[0] HOME=/",
    "rust_kernel: unknown system call 18446744073709551615",
    "hello: unknown system call gives -ENOSYS",
    "hello: write from a kernel address gives -EFAULT",
    "hello: write to fd 3 gives -EBADF",
    "hello: write from an unmapped address gives -EFAULT",
    "hello: write running off a mapped page gives -EFAULT",
    "hello: a zero-length read from the console gives 0",
    "hello: close of fd 3 gives -EBADF",
    "hello: a zero-length write from a kernel address gives -EFAULT",
    "hello: .data and .bss work",
    "init: hello[",
    "] exited with code 0",
];

/// The programs after `fault` and `undef`, from the end of `undef` on.
const PROGRAMS_AFTER_FAULTS: &[&str] = &[
    "init: undef[",
    "] killed by signal 4",
    // fork, wait4, getpid and getppid (Review Focus 2-3).
    "forktest: getppid is 1 OK",
    "forktest: clone with CLONE_VM gives -EINVAL OK",
    "forktest: fork, exit 42 and wait OK",
    "forktest: wait4 with no child gives -ECHILD OK",
    "forktest: wait4 WNOHANG OK",
    "forktest: wait4 with unknown options gives -EINVAL OK",
    "forktest: wait4 into read-only text gives -EFAULT, child reaped OK",
    "forktest: orphan adopted by init OK",
    // A failed exec leaves the caller running (Review Focus 1).
    "forktest: execve of a missing file gives -ENOENT OK",
    "forktest: execve of a file that is not ELF gives -ENOEXEC OK",
    "forktest: execve with a bad filename gives -EFAULT, a long one -ENAMETOOLONG OK",
    "forktest: execve with a bad argv string gives -EFAULT, too many gives -E2BIG OK",
    "hello: argv[1] from-exec",
    "hello: envp[0] K=V",
    "forktest: fork+exec+wait OK",
    // A task at EL0 is switched out on the tick (Decision 6).
    "forktest: a spinning child preempted its parent OK",
    "forktest: 1800 short arguments arrive whole OK",
    // The CPUs of a process (M7 plan, Task 10).
    "forktest: sched_setaffinity, sched_getaffinity and getcpu OK",
    "init: forktest[",
    "] exited with code 0",
    // Files (M5): openat, read, close and dup3.
    "fstest: open and read /etc/message OK",
    "fstest: a second open has its own position OK",
    "fstest: read to EOF OK",
    "fstest: read into a bad buffer gives -EFAULT, position kept OK",
    "fstest: path lookup errors OK",
    "fstest: directories and open flags OK",
    "fstest: openat relative to a directory fd OK",
    "fstest: close, and the lowest free fd is reused OK",
    "fstest: dup3 shares a position and replaces the target OK",
    "fstest: 64 fds, then -EMFILE OK",
    // fds across fork and exec.
    "fstest: fork shares the open file, not the table OK",
    "fstest: a failed exec keeps every fd OK",
    "fstest: exec closes close-on-exec fds only OK",
    // Scratch files (M5 plan, Review Focus 1, 2 and 5).
    "fstest: create, write and read back /tmp/a OK",
    "fstest: the boot files cannot be changed OK",
    "fstest: an unlinked file lives while it is open OK",
    "fstest: /tmp limits give -ENOSPC and -EFBIG OK",
    // File information, lists, the working directory (M6 plan, Task 13).
    "fstest: newfstatat tells type, size and mode OK",
    "fstest: fstat OK",
    "fstest: getdents64 lists every name once OK",
    "fstest: removing while listing skips nothing OK",
    "fstest: chdir and getcwd OK",
    "fstest: fcntl OK",
    "fstest: O_APPEND OK",
    "fstest: writev, uname, ids OK",
    "fstest: two names, one file OK",
    "fstest: /dev/null OK",
    // Positions, and several bytes at once (M7 leftovers plan, Task 2).
    "fstest: lseek OK",
    "fstest: readv OK",
    "fstest: sendfile OK",
    "fstest: sendfile in two directions at once OK",
    // Directories (its Task 3).
    "fstest: mkdir and rmdir OK",
    "fstest: a removed directory leads nowhere OK",
    "fstest: getcwd gives at most 4,096 bytes OK",
    "fstest: 64 directories, then -ENOSPC OK",
    "fstest: umask OK",
    "init: fstest[",
    "] exited with code 0",
    // Pipes (Review Focus 2 and 3).
    "pipetest: pipe2 gives a read end and a write end OK",
    "pipetest: read with a bad buffer keeps the data OK",
    "pipetest: nonblocking empty and full OK",
    "pipetest: EOF after the writer closes OK",
    "pipetest: write with no reader gives -EPIPE OK",
    "pipetest: pipe2 with a bad pointer leaks no fd OK",
    "pipetest: pipe2 with one free slot gives -EMFILE OK",
    "pipetest: a blocked reader wakes at EOF OK",
    "pipetest: a blocked writer gets -EPIPE when the reader goes OK",
    // The M5 exit test, and PIPE_BUF.
    "pipetest: cat /etc/message through a pipe: 12288 bytes, then EOF OK",
    "pipetest: two writers' 4096-byte records stay whole OK",
    "pipetest: a small writev is one record OK",
    "pipetest: ppoll on pipes OK",
    "pipetest: a readv is one read, and loses no byte OK",
    "pipetest: sendfile into a pipe goes in whole chunks OK",
    "init: pipetest[",
    "] exited with code 0",
    // FP/SIMD registers per process (M6 plan, Task 6).
    "fptest: a new program starts with zeros OK",
    "fptest: a system call keeps the registers OK",
    "fptest: a fork child starts with the parent's values, and changes stay separate OK",
    "fptest: two processes keep their own values under preemption OK",
    "fptest: a failed exec keeps them; a new program does not see them OK",
    "init: fptest[",
    "] exited with code 0",
    // mmap, munmap, brk and the memory reserve (M6 plan, Task 7).
    "memtest: brk grows, shrinks and gives zeros again OK",
    "memtest: mmap gives zeroed memory OK",
    "memtest: munmap in the middle leaves both sides OK",
    "memtest: a guard page over the heap OK",
    "memtest: bad requests OK",
    "memtest: a read into unmapped memory gives -EFAULT OK",
    "memtest: the area limit gives -ENOMEM OK",
    "Out of memory: Killed process ",
    "memtest: a program that eats all memory dies alone OK",
    "memtest: fork without enough memory gives -ENOMEM OK",
    "memtest: vfork and exec cannot take the kernel's reserve OK",
    "init: memtest[",
    "] exited with code 0",
    // A static PIE relocates itself (M6 plan, Task 8).
    "pie: loaded at the ET_DYN base OK",
    "pie: AT_PHDR and AT_ENTRY hold real addresses OK",
    "pie: a static pointer was relocated OK",
    "pie: args: [from-init]",
    "init: pie[",
    "] exited with code 0",
    // vfork (M6 plan, Task 9).
    "vforktest: the child's write is seen, and the parent did not run early OK",
    "vforktest: exec releases the parent OK",
    "vforktest: a failed exec keeps the parent asleep OK",
    "vforktest: a child killed by a fault wakes the parent OK",
    "vforktest: fds are separate OK",
    "vforktest: other flag words give -EINVAL OK",
    "init: vforktest[",
    "] exited with code 0",
    // Signals (M6 plan, Task 10).
    "sigtest: a default signal kills a child OK",
    "sigtest: kill checks its arguments OK",
    "sigtest: ignored signals do nothing OK",
    "sigtest: a blocked signal waits OK",
    "sigtest: PID 1 survives SIGKILL OK",
    "sigtest: vfork and SIGKILL OK",
    "unhandled exception: User debug trap",
    "sigtest: brk gives SIGTRAP OK",
    // Handlers and rt_sigreturn (Task 11; Review Focus 1).
    "sigtest: a handler runs, and every register comes back OK",
    "sigtest: a forged frame gives SIGSEGV OK",
    "sigtest: flags and masks OK",
    // Interrupted calls (Task 12; Review Focus 2).
    "sigtest: read without SA_RESTART gives -EINTR OK",
    "sigtest: read with SA_RESTART goes on OK",
    "sigtest: wait4, both ways OK",
    "sigtest: a SIGCHLD handler does not change wait4's result OK",
    "sigtest: a write that moved bytes returns their count OK",
    "sigtest: SIGPIPE kills by default OK",
    "sigtest: rt_sigsuspend OK",
    "sigtest: ignored SIGCHLD leaves no zombie OK",
    "sigtest: groups OK",
    "sigtest: setsid and setpgid errors OK",
    "sigtest: SIGKILL ends a process that sleeps OK",
    // Stop and continue (M7 leftovers plan, Task 5; Review Focus 2).
    "sigtest: four signals stop a child, and SIGCONT continues it OK",
    "sigtest: a read goes on after a stop OK",
    "sigtest: SIGCHLD tells of a stop and a continue OK",
    "sigtest: SIGTERM waits for SIGCONT, and SIGKILL does not OK",
    "sigtest: 2,000 times stop and continue, and the child runs OK",
    "sigtest: orphaned groups, and PID 1 OK",
    "init: sigtest[",
    "] exited with code 0",
];

/// Programs on several CPUs at once (M7 plan, Task 12).
const SMPTEST: &[&str] = &[
    "smptest: a read gives no more than a full pipe OK",
    "smptest: two readers of one pipe get every word once OK",
    "smptest: two readers of one open file get every word once OK",
    "smptest: two programs that append never mix their records OK",
    "smptest: 8 busy programs use more than one CPU OK",
    "smptest: a program moves between two busy CPUs OK",
    "smptest: a signal from CPU 0 to a busy CPU 1 OK, after ",
    "smptest: a signal to a group misses no new child OK",
    "smptest: a blocked signal to a group reaches a new child OK",
    "smptest: two sendfiles from one open file send every byte once OK",
    "smptest: a sendfile that waits for room keeps nobody from the file OK",
    "init: smptest[",
    "] exited with code 0",
];
const SMPTEST_ONE_CPU: &[&str] =
    &["smptest: skipped, there is only one CPU", "init: smptest[", "] exited with code 0"];

/// The clocks (M7 leftovers plan, Task 1).
const TIMETEST: &[&str] = &[
    "timetest: the time of day OK",
    "timetest: clock numbers, errors and the CPU time OK",
    "timetest: time does not go back on another CPU OK",
    "timetest: time does not go back in a message OK",
    // Sleeps (Task 6; Review Focus 4).
    "timetest: clock_nanosleep OK",
    "timetest: a sleep ends on time after a stop OK",
    "timetest: a long stop, and a handler for SIGCONT OK",
    "init: timetest[",
    "] exited with code 0",
];

/// What the kernel tells about itself and the programs (M7 leftovers plan,
/// Tasks 8 and 10).
const PROCTEST: &[&str] = &[
    "proctest: sysinfo OK",
    "proctest: the list of /proc, and nobody can change it OK",
    "proctest: the times of a program, and the states R, S, T and Z OK",
    "proctest: every file, while processes come and go OK",
    "proctest: an open file belongs to its process OK",
    "proctest: the arguments OK",
    "proctest: no kernel address OK",
    "proctest: small pieces, and the working directory OK",
    "init: proctest[",
    "] exited with code 0",
];

const SPIN_ONE_CPU: &[&str] = &[
    // Two spinning processes interleave under preemption, each
    // keeping x19-x28 and TPIDR_EL0 (Q8 A). Each pin needs the
    // other process to have made progress since the one before.
    "spin 1: round 2 OK",
    "spin 2: round 4 OK",
    "spin 1: round 6 OK",
    "spin 2: round 8 OK",
    // spin 2 ends after its last round, and init reaps it after.
    "spin 2: done",
    "init: spin[",
    "] exited with code 0",
];

/// The two spinning processes, each on a CPU of its own. Which one is ahead
/// depends on the CPUs, so their lines are in [`SPIN_SMP_ANYWHERE`].
const SPIN_SMP: &[&str] = &["init: spin[", "] exited with code 0", "init: spin[", "] exited with code 0"];
const SPIN_SMP_ANYWHERE: &[&str] = &["spin 1: round 8 OK", "spin 2: round 8 OK", "spin 2: done"];

/// `init` powers off (`kernel_power_off`, `reboot.c:721`).
const POWER_DOWN: &[&str] = &["reboot: Power down"];

/// `forktest`'s orphan is reaped by `init` whenever it exits: before or after
/// `forktest` itself. `spin 1` started first, so it may end (and be reaped)
/// before or after `spin 2`'s last round. The kernel prints one line for each
/// forged frame of `sigtest`. It names an unknown call only once, though the
/// loud `fstest` makes it twice.
const BOOT_ANYWHERE: &[&str] = &[
    "init: reaped orphan [",
    "spin 1: done",
    "]: bad frame in rt_sigreturn: pc=",
    "rust_kernel: unknown system call 283 (membarrier)",
];

const BOOT_FORBIDDEN: &[&str] = &[
    "Kernel panic",
    "wrong address",
    "Internal error",
    "Unhandled",
    "Unable to handle kernel",
    "hello: FAIL",
    "forktest: FAIL",
    "fstest: FAIL",
    "cat: FAIL",
    "pipetest: FAIL",
    "fptest: FAIL",
    "memtest: FAIL",
    "pie: FAIL",
    "vforktest: FAIL",
    "vforksmp: FAIL",
    "sigtest: FAIL",
    "smptest: FAIL",
    "timetest: FAIL",
    "proctest: FAIL",
    "user panic",
    "init: FAIL",
    "spin 1: FAIL",
    "spin 2: FAIL",
];

/// What somebody types in the scenarios `tty` and `tty-smp`. `ttytest` asks for
/// each answer.
const TTY_SCRIPT: &[Step] = &[
    Step { wait: "ttytest: ready 1", send: b"abc\r" },
    Step { wait: "ttytest: ready 2", send: b"abX\x7fc\r" },
    Step { wait: "ttytest: ready 3", send: b"xy\x04" },
    Step { wait: "ttytest: ready 3b", send: b"\x04" },
    Step { wait: "ttytest: ready 4", send: &LONG_LINE },
    Step { wait: "ttytest: ready 4b", send: b"ok\r" },
    Step { wait: "ttytest: ready 5", send: b"q" },
    Step { wait: "ttytest: ready 5b", send: b"\x03" },
    Step { wait: "ttytest: ready 6", send: b"half" },
    Step { wait: "ttytest: ready 9", send: b"k" },
    Step { wait: "ttytest: ready 11", send: b"\x03" },
    Step { wait: "ttytest: ready 12", send: b"job 12\r" },
    Step { wait: "ttytest: ready 13", send: b"shell 13\r" },
    Step { wait: "ttytest: ready 13b", send: b"job 13\r" },
    Step { wait: "ttytest: ready 16", send: b"\x1a" },
    Step { wait: "ttytest: ready 17", send: &LINES_0 },
    Step { wait: "ttytest: ready 17b", send: &LINES_10 },
    Step { wait: "ttytest: ready 17c", send: &LINES_20 },
    Step { wait: "ttytest: ready 17d", send: &LINES_30 },
];

/// What somebody types in the scenario `tty-race`: the line that `ttytest` asks
/// for in each round.
macro_rules! race_script {
    ($($round:literal)*) => {
        &[$(Step { wait: concat!("ttytest: ready L", $round), send: concat!("L", $round, "\r").as_bytes() }),*]
    };
}
const RACE_SCRIPT: &[Step] = race_script!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20);

/// What `ttytest` prints. The order is the same on several CPUs: the terminal
/// writes the echo before it lets anybody read the line.
const TTYTEST: &[&str] = &[
    // The echo, on its own line, and then the answer.
    "ttytest: ready 1\nabc\nttytest: a line OK",
    "ttytest: ready 2\nabX\x08 \x08c\nttytest: erase OK",
    // A Ctrl-D is not shown.
    "ttytest: ready 3\nxyttytest: ready 3b\nttytest: Ctrl-D OK",
    "ttytest: 5,000 letters OK",
    // No echo in raw mode.
    "ttytest: ready 5\nttytest: ready 5b\nttytest: raw mode OK",
    "ttytest: keys typed early OK",
    "ttytest: ioctl errors OK",
    "ttytest: a nonblocking read gives -EAGAIN OK",
    "ttytest: ppoll on the terminal OK",
    "ttytest: nanosleep OK",
    "ttytest: ready 11\n^C",
    "ttytest: job control OK",
    // Programs behind (M7 leftovers plan, Task 7).
    "ttytest: ready 12\njob 12\nttytest: a read from behind stops the program OK",
    "ttytest: ready 13\nshell 13\nttytest: ready 13b\njob 13\n\
     ttytest: no line for a program that fell behind in its sleep OK",
    "ttytest: changes from behind OK",
    "ttytest: a line from behind",
    "ttytest: stopped by TOSTOP\nttytest: a line from behind\nttytest: writes from behind OK",
    "ttytest: /dev/tty OK",
    "ttytest: ready 16\n^Z",
    "ttytest: Ctrl-Z stops the program in front OK",
    "ttytest: 40 lines for three readers, each one whole and once OK",
];
const TTY_PARTS: &[&[&str]] = &[&["Kernel command line: rdinit=/ttytest"], ONE_CPU, TTYTEST, POWER_DOWN];
const TTY: [&str; total(TTY_PARTS)] = join(TTY_PARTS);
const TTY_SMP_PARTS: &[&[&str]] = &[&["Kernel command line: rdinit=/ttytest"], FOUR_CPUS, TTYTEST, POWER_DOWN];
const TTY_SMP: [&str; total(TTY_SMP_PARTS)] = join(TTY_SMP_PARTS);
const TTY_LOAD_PARTS: &[&[&str]] = &[
    &["Kernel command line: rdinit=/ttytest -- load"],
    FOUR_CPUS,
    TTYTEST,
    &["ttytest: 6 other programs were busy all the time OK"],
    POWER_DOWN,
];
const TTY_LOAD: [&str; total(TTY_LOAD_PARTS)] = join(TTY_LOAD_PARTS);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_calls_are_named() {
        let output = "hello\r\nrust_kernel: unknown system call 71 (sendfile)\r\n\
                      / # rust_kernel: unknown system call 9999\r\n\
                      an unknown system call\r\nrust_kernel: unknown system call 113 (clock_gettime)";
        assert_eq!(unknown_calls(output), ["sendfile", "9999", "clock_gettime"]);
        assert!(unknown_calls("").is_empty());
    }

    /// The rule that `ttytest` step 17 knows.
    #[test]
    fn numbered_lines() {
        assert!(LINES_0.starts_with(b"line 00\rline 01\r") && LINES_30.ends_with(b"line 39\r"));
        let last = RACE_SCRIPT[19];
        assert_eq!((RACE_SCRIPT.len(), last.wait, last.send), (20, "ttytest: ready L20", &b"L20\r"[..]));
    }

    /// A list for four CPUs differs from the one for one CPU only where it says
    /// so.
    #[test]
    fn lists_are_joined_in_order() {
        const PARTS: &[&[u8]] = &[&[1, 2], &[], &[3]];
        const ALL: [u8; total(PARTS)] = join(PARTS);
        assert_eq!(ALL, [1, 2, 3]);
        for arch in Arch::ALL {
            let texts = |name: &str| scenarios(arch).iter().find(|s| s.name == name).map(|s| s.expect.must_contain);
            let (Some(boot), Some(boot_smp)) = (texts("boot"), texts("boot-smp")) else { continue };
            // What comes before the number of CPUs is the same.
            let start = boot.iter().position(|line| *line == ONE_CPU[0]).unwrap();
            assert!(start > 0 && boot_smp[..start] == boot[..start]);
            assert_eq!(boot.last(), Some(&"reboot: Power down"));
            assert!(!boot.contains(&FOUR_CPUS[0]) && boot_smp[start] == FOUR_CPUS[0]);
            assert!(SMPTEST.iter().all(|line| boot_smp.contains(line)));
        }
    }

    /// Two scenarios with one name: `cargo xtask scenario` would only find the
    /// first.
    #[test]
    fn each_name_once() {
        for arch in Arch::ALL {
            let all = scenarios(arch);
            for (i, s) in all.iter().enumerate() {
                assert!(all[..i].iter().all(|other| other.name != s.name), "{}: {}", arch.name(), s.name);
            }
        }
    }

    #[test]
    fn aarch64_has_37_scenarios() {
        assert_eq!(scenarios(Arch::Aarch64).len(), 37);
    }

    /// A kernel that resets the machine ends QEMU like one that powers it off.
    /// So each scenario must wait for a line that comes at the end.
    #[test]
    fn x86_64_has_9_scenarios() {
        let all = scenarios(Arch::X86_64);
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|s| s.machine == "q35" && !s.expect.must_contain.is_empty()));
    }

    /// No answer that a step waits for may be in a line that is typed, or
    /// the echo would match it.
    #[test]
    fn busybox_answers_are_not_in_the_typing() {
        let busybox = scenarios(Arch::Aarch64).iter().find(|s| s.name == "busybox").unwrap();
        let first = [
            "hello", "ls=0", "linked", "st=1", "n=1", "data", "more", "2026/01/02", "made", "gone", "0022", "0077",
            "COMMAND", "[ttyd]", "Mem:", "CPU:", "Load average:", "Swap:", "load average:", "aarch64", "slept", "w=0",
        ];
        let second = ["linked", "half^C", "st=130", "^\\", "st=131", "p=0"];
        let busy = ["spin-ready", "^C", "st=130"];
        let jobs = [
            "up1", "^Z", "z=0", "up2", "Stopped", "woken", "Running", "f=130", "Stopped (tty input)", "Killed",
            "nojobs",
        ];
        let scripts = [
            (busybox.script, &first[..]),
            (JOBS_SCRIPT, &jobs[..]),
            (CTRL_C_SCRIPT, &second[..]),
            (CTRL_C_BUSY, &busy[..]),
        ];
        for (script, answers) in scripts {
            let typed: Vec<&str> = script.iter().map(|s| std::str::from_utf8(s.send).unwrap()).collect();
            for answer in answers {
                assert!(script.iter().any(|s| s.wait == *answer), "{answer}");
                assert!(typed.iter().all(|line| !line.contains(answer)), "{answer}");
            }
        }
    }
}
