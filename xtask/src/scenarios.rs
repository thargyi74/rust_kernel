// SPDX-License-Identifier: GPL-2.0-only
//! The QEMU boot scenarios that `cargo xtask test` runs. Each one boots the
//! kernel, captures the serial console and checks it.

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

/// The scenario `busybox`. Quotes split a word in each line that is typed, so
/// its echo is never taken for the answer. The prompt is the directory, then
/// ` # `; the shell writes `~` for `/`, because `HOME` is `/`. Enter sends `\r`,
/// as a keyboard does.
const BUSYBOX_SCRIPT: &[Step] = &[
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
    wait("aarch64"),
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

/// The scenario `boot`: one CPU.
const BOOT_PARTS: &[&[&str]] =
    &[BOOT_START, ONE_CPU, BOOT_PROGRAMS, SMPTEST_ONE_CPU, TIMETEST, PROCTEST, SPIN_ONE_CPU, POWER_DOWN];
const BOOT: [&str; total(BOOT_PARTS)] = join(BOOT_PARTS);

/// The scenario `boot-smp`: the same programs on four CPUs.
const BOOT_SMP_PARTS: &[&[&str]] =
    &[BOOT_START, FOUR_CPUS, BOOT_PROGRAMS, SMPTEST, TIMETEST, PROCTEST, SPIN_SMP, POWER_DOWN];
const BOOT_SMP: [&str; total(BOOT_SMP_PARTS)] = join(BOOT_SMP_PARTS);
const BOOT_SMP_ANYWHERE_PARTS: &[&[&str]] = &[BOOT_ANYWHERE, SPIN_SMP_ANYWHERE];
const BOOT_SMP_ANYWHERE: [&str; total(BOOT_SMP_ANYWHERE_PARTS)] = join(BOOT_SMP_ANYWHERE_PARTS);

/// Up to the start of PID 1.
const BOOT_START: &[&str] = &[
    "rust_kernel: booting on aarch64",
    "rust_kernel: CurrentEL = EL1",
    "rust_kernel: dtb at 0x",
    "version 17",
    "psci: probing for conduit method from DT.",
    "Early memory node ranges",
    "  node   0: [mem 0x0000000040000000-0x000000005fffffff]",
    "rust_kernel: MMU on",
    "rust_kernel: ID_AA64MMFR1_EL1: PAN=0 HAFDBS=0",
    "rust_kernel: spinlock self-test OK",
    // K/524288K proves the 512 MiB came from the device tree.
    "Memory: ",
    "K/524288K available",
    "rust_kernel: page allocator self-test OK",
    "rust_kernel: heap self-test OK",
    "rust_kernel: kernel stack self-test OK",
    "rust_kernel: user page table self-test OK",
    "rust_kernel: uaccess self-test OK",
    "rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)",
    // The frequency is not pinned: QEMU picks it.
    "arch_timer: cp15 timer running at ",
    "MHz (virt).",
    // From the clock chip (M7 leftovers plan, Task 1). The minutes are not
    // pinned: a slow machine may need some seconds to get here.
    "rust_kernel: setting system clock to 2026-01-02T03:0",
    "rust_kernel: tick self-test OK (HZ=250, 25 jiffies in ",
    "rust_kernel: context switch self-test OK (4 switches, TLS kept)",
    // `rest_init` prints it before idle first runs.
    "rust_kernel: boot stack: ",
];

/// `kernel_init` starts the other CPUs, and there are none.
const ONE_CPU: &[&str] = &["smp: Brought up 1 node, 1 CPU"];

/// It has started three more.
const FOUR_CPUS: &[&str] = &["smp: Brought up 1 node, 4 CPUs", "rust_kernel: smp self-test OK (4 CPUs answered)"];

/// The kernel's last self-tests, and the programs that `init` runs one after
/// the other. The lines are in this order on any number of CPUs: `init` waits
/// for each program, and the programs wait for the children that print.
const BOOT_PROGRAMS: &[&str] = &[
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
    // A user fault kills only that process (Review Focus 5).
    "fault: reading kernel memory at 0x40080000",
    "]: unhandled exception: DABT (lower EL), ESR 0x",
    "level 3 permission fault",
    "pc : 0000000000400",
    "init: fault[",
    "] killed by signal 11",
    "fault: overflowing the user stack",
    "]: unhandled exception: DABT (lower EL), ESR 0x",
    "translation fault",
    "init: fault[",
    "] killed by signal 11",
    "undef: running an undefined instruction",
    "]: unhandled exception: undefined instruction",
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

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "boot",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &BOOT,
            must_contain_anywhere: BOOT_ANYWHERE,
            once: &[],
            must_not_contain: BOOT_FORBIDDEN,
            must_not_contain_after: None,
        },
        // The debug boot takes about 36 s on the test PC (2026-12-26): 19 s
        // of it is `memtest`, which fills the memory three times, and 14 s
        // the leak self-test.
        allowed_unknown: None,
        timeout: Duration::from_secs(180),
    },
    Scenario {
        // `boot` again, with every program on any of four CPUs.
        name: "boot-smp",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &BOOT_SMP,
            must_contain_anywhere: &BOOT_SMP_ANYWHERE,
            once: &[],
            must_not_contain: BOOT_FORBIDDEN,
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(300),
    },
    Scenario {
        name: "panic",
        features: &["test-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: booting on aarch64",
                "Kernel panic - not syncing: test-panic feature enabled",
                "---[ end Kernel panic - not syncing: test-panic feature enabled ]---",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        name: "el2",
        features: &[],
        archive: Archive::Default,
        machine: "virt,virtualization=on",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: CurrentEL = EL2",
                "psci: probing for conduit method from DT.",
                "Kernel panic - not syncing: rust_kernel requires EL1, booted at EL2",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        name: "fault",
        features: &["test-fault"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Internal error: Oops - BRK: 00000000f2000123 [#1]",
                "pc : 00000000400",
                "Kernel panic - not syncing: Oops - BRK: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The fault report itself faults (the console points at nothing).
        // A clean power-off, not a timeout, shows the re-entry is bounded.
        name: "nested-fault",
        features: &["test-nested-fault"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["psci: probing for conduit method from DT."],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A read of an address no table maps, right after the MMU is on.
        // EC 0x25 (data abort at the current EL) makes ESR start 0x96. It is
        // a level 0 fault: 0xffff_ff00_0000_0000 uses entry 0x1fe of the
        // TTBR1 level-0 table, and only entry 0 (the linear map) and entry
        // 0x180 (the ioremap area) are filled.
        name: "unmapped",
        features: &["test-unmapped"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "Unable to handle kernel paging request at virtual address ffffff0000000000",
                "Mem abort info:",
                "  ESR = 0x0000000096",
                "  EC = 0x25: DABT (current EL), IL = 32 bits",
                "  FSC = 0x04: level 0 translation fault",
                "Internal error: Oops: 0000000096",
                "Kernel panic - not syncing: Oops: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A SpinLock taken with the MMU off must panic: its read-modify-write
        // atomics are unreliable on Device memory (QEMU runs them anyway).
        name: "early-lock",
        features: &["test-early-lock"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: SpinLock used before the MMU is on"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["MMU on"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The panic message itself panics. The guard must stop the second
        // panic, not recurse until the stack overflows.
        name: "recursive-panic",
        features: &["test-recursive-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: ", "rust_kernel: recursive panic, powering off"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // An allocation before the heap exists fails, and Rust's
        // out-of-memory handler panics with its own message.
        name: "oom",
        features: &["test-oom"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: memory allocation of 8 bytes failed"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // Endless recursion right after the MMU is on runs into the guard
        // page below the boot stack. Linux's THREAD_SHIFT check in the vector
        // slot moves to the overflow stack, which reports it.
        name: "stack-overflow",
        features: &["test-stack-overflow"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: MMU on",
                "Insufficient stack space to handle exception!",
                "Task stack:     [0x",
                "IRQ stack:      [0x",
                "Kernel panic - not syncing: kernel stack overflow",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The same overflow on a kernel thread's vmapped stack: the guard
        // is the unmapped THREAD_SIZE below it, in the kernel-stack area.
        name: "kstack-overflow",
        features: &["test-kstack-overflow"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Insufficient stack space to handle exception!",
                "Task stack:     [0xffff8000",
                "Kernel panic - not syncing: kernel stack overflow",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // `/init` exits (with `argv[1] == "exit"`): PID 1 may not end, and
        // the kernel panics with Linux's message (`exit.c:939-940`).
        name: "init-exit",
        features: &["test-init-exit"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["Kernel panic - not syncing: Attempted to kill init! exitcode=0x00000300"],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        // The whole boot runs first, the leak test included.
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // An interrupt handler (safe code, on the shared IRQ stack) calls
        // `switch_to`. Switching there would leave the stopped thread's
        // frames on the IRQ stack for the next interrupt to overwrite, so
        // `switch_to` panics, as Linux's `__schedule_bug` reports it.
        name: "switch-in-irq",
        features: &["test-switch-in-irq"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: context switch self-test OK",
                "Kernel panic - not syncing: BUG: scheduling while atomic",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // A kernel thread calls `schedule()` with a `SpinLock` held. On several
        // CPUs that ends in a deadlock without a word, so it is a panic. The
        // last line of the panic repeats the message, but not at its start.
        name: "sched-locked",
        features: &["test-sched-locked"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &["rust_kernel: spinlock self-test OK"],
            must_contain_anywhere: &[],
            once: &["\nKernel panic - not syncing: BUG: scheduling while atomic: 1 spinlock held"],
            must_not_contain: &["reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // PID 1 starts the other CPUs, tests them, and powers off before any
        // user program runs.
        name: "smp",
        features: &["test-smp"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: Booted secondary processor 0x0000000002 [0x410fd083]",
                "CPU3: Booted secondary processor 0x0000000003 [0x410fd083]",
                "smp: Brought up 1 node, 4 CPUs",
                "rust_kernel: smp self-test OK (4 CPUs answered)",
                "rust_kernel: spinlock contention self-test OK (32 rounds, over the wrap of the tickets)",
                "rust_kernel: wake-up self-test OK (4 pairs, 80000 turns)",
                "rust_kernel: forced wake-up self-test OK (100 during a switch, 100 during a move, 100 with an old CPU number)",
                "rust_kernel: wake-up self-test OK (4 pairs that move, 80000 turns)",
                "rust_kernel: balance self-test OK (8 tasks on 4 CPUs)",
                "rust_kernel: pull self-test OK (from CPU 2, although CPU 1 is fuller)",
                "rust_kernel: mutex self-test OK (4 CPUs, 20000 turns)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["failed to come online", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(60),
    },
    Scenario {
        // As many CPUs as a GICv2 can name.
        name: "smp-8",
        features: &["test-smp"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 8,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: Booted secondary processor 0x0000000002 [0x410fd083]",
                "CPU3: Booted secondary processor 0x0000000003 [0x410fd083]",
                "CPU4: Booted secondary processor 0x0000000004 [0x410fd083]",
                "CPU5: Booted secondary processor 0x0000000005 [0x410fd083]",
                "CPU6: Booted secondary processor 0x0000000006 [0x410fd083]",
                "CPU7: Booted secondary processor 0x0000000007 [0x410fd083]",
                "smp: Brought up 1 node, 8 CPUs",
                "rust_kernel: smp self-test OK (8 CPUs answered)",
                "rust_kernel: spinlock contention self-test OK (32 rounds, over the wrap of the tickets)",
                "rust_kernel: wake-up self-test OK (4 pairs, 80000 turns)",
                "rust_kernel: forced wake-up self-test OK (100 during a switch, 100 during a move, 100 with an old CPU number)",
                "rust_kernel: wake-up self-test OK (4 pairs that move, 80000 turns)",
                "rust_kernel: balance self-test OK (8 tasks on 8 CPUs)",
                "rust_kernel: pull self-test OK (from CPU 2, although CPU 1 is fuller)",
                "rust_kernel: mutex self-test OK (8 CPUs, 40000 turns)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["failed to come online", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(60),
    },
    Scenario {
        // CPU 2 comes five seconds late. CPU 0 gives it up and does not try
        // CPU 3. When CPU 2 does come, it must see that, and stay out.
        name: "smp-late",
        features: &["test-smp-late"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Bringing up secondary CPUs ...",
                "CPU1: Booted secondary processor 0x0000000001 [0x410fd083]",
                "CPU2: failed to come online",
                "smp: Brought up 1 node, 2 CPUs",
                "rust_kernel: smp self-test OK (2 CPUs answered)",
                "rust_kernel: smp late test OK (CPU 2 parked, online: 0-1)",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["CPU2: Booted", "CPU3", "Kernel panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(30),
    },
    Scenario {
        // CPU 2 panics while the others print without a pause. They must stop
        // first, so nothing comes into the report or after it.
        name: "smp-panic",
        features: &["test-smp-panic"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "SMP: stopping secondary CPUs",
                "Kernel panic - not syncing: smp-panic: CPU 2 gives up",
                "---[ end Kernel panic - not syncing: smp-panic: CPU 2 gives up ]---",
            ],
            must_contain_anywhere: &["smp-panic: CPU 0 works", "smp-panic: CPU 1 works", "smp-panic: CPU 3 works"],
            once: &[
                "SMP: stopping secondary CPUs",
                "\nKernel panic - not syncing: ",
                "\n---[ end Kernel panic - not syncing: ",
            ],
            must_not_contain: &["SMP: failed to stop", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works", "recursive"])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPUs 1 and 2 panic at the same time. Only one of them may report.
        name: "smp-panic-two",
        features: &["test-smp-panic-two"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "SMP: stopping secondary CPUs",
                "Kernel panic - not syncing: smp-panic-two: CPU ",
                "---[ end Kernel panic - not syncing: smp-panic-two: CPU ",
            ],
            must_contain_anywhere: &["smp-panic: CPU 0 works", "smp-panic: CPU 3 works"],
            once: &[
                "SMP: stopping secondary CPUs",
                "\nKernel panic - not syncing: ",
                "\n---[ end Kernel panic - not syncing: ",
            ],
            must_not_contain: &["SMP: failed to stop", "recursive", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works"])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPU 1 is inside a message that never ends when CPU 2 panics. The
        // report must not wait for it, and must start on a new line. The dots
        // of CPU 1 may fall into "SMP: stopping secondary CPUs", so that line
        // is not asked for.
        name: "smp-panic-console",
        features: &["test-smp-panic-console"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "smp-panic: CPU 1 never ends this line .",
                "\nKernel panic - not syncing: smp-panic: CPU 2 gives up\n",
                "\n---[ end Kernel panic - not syncing: smp-panic: CPU 2 gives up ]---\n",
            ],
            must_contain_anywhere: &[],
            once: &["Kernel panic - not syncing: smp-panic: CPU 2 gives up\n"],
            must_not_contain: &["SMP: failed to stop", "recursive", "reboot: Power down"],
            must_not_contain_after: Some(("Kernel panic - not syncing: ", &["works", ".."])),
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // CPU 1 panics while CPU 0 powers the machine off. CPU 0 must not cut
        // the report off. CPU 1 has its interrupts masked, so whether CPU 0
        // still says "SMP: failed to stop" depends on the time.
        name: "smp-panic-off",
        features: &["test-smp-panic-off"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "reboot: Power down",
                "Kernel panic - not syncing: smp-panic-off: CPU 1 gives up",
                "---[ end Kernel panic - not syncing: smp-panic-off: CPU 1 gives up ]---",
            ],
            must_contain_anywhere: &[],
            once: &["\nKernel panic - not syncing: ", "\n---[ end Kernel panic - not syncing: "],
            must_not_contain: &["recursive"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(20),
    },
    Scenario {
        // The gate before user programs run on every CPU: `vforksmp`, as
        // PID 1, uses one address space on two CPUs. The kernel checks the
        // place and the order of every step, and counts only the rounds in
        // which the race was there.
        name: "gate",
        features: &["test-smp-gate"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/vforksmp",
        script: &[],
        expect: Expect {
            must_contain: &[
                "smp: Brought up 1 node, 4 CPUs",
                "rust_kernel: leak self-test OK",
                "vforksmp: every case once, not held OK",
                "gate: parent to child: 100 rounds complete (parent on CPU 0, child on CPU 1)",
                "vforksmp: 100 rounds: the parent cannot use a page that the child has unmapped OK",
                "gate: child to parent: 50 rounds complete (child on CPU 1, parent from CPU 0 to CPU 1)",
                "vforksmp: 50 rounds: on the child's CPU, the parent cannot use a page that it has unmapped OK",
                "gate: parent dies first: 20 rounds complete (parent on CPU 0, child on CPU 1)",
                "vforksmp: 20 rounds: the parent is killed, and the child execs OK",
                "gate: leak check OK",
                "vforksmp: all OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[
                "gate: parent to child: ",
                "gate: child to parent: ",
                "gate: parent dies first: ",
                "gate: leak check OK",
            ],
            must_not_contain: &["Kernel panic", "BUG:", "vforksmp: FAIL", "still had page P"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // Two programs fork at the same time, on CPUs 0 and 1. There is room
        // for one copy, and the kernel holds both until each has passed the
        // early check. It watches the free pages after each allocation.
        // 37,000 pages are about 30% of the memory that is free then; the
        // kernel checks that one copy fits and two do not.
        name: "reserve-smp",
        features: &["test-smp-reserve"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/memtest -- reserve 37000",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/memtest -- reserve 37000",
                "smp: Brought up 1 node, 4 CPUs",
                "reserve: both early checks passed: ",
                "reserve: 5 rounds complete (two copies at once, at least one refused, never less than ",
                " pages free), leak check OK",
                "memtest: two forks at once cannot take the kernel's reserve OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &["reserve: 5 rounds complete "],
            must_not_contain: &["Kernel panic", "BUG:", "memtest: FAIL", "Out of memory"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(300),
    },
    Scenario {
        // A read where nothing answers (4 GiB, with the MMU off) takes a
        // synchronous external abort. Linux's `do_sea` dies with the fault
        // name and prints no "Unable to handle kernel" line.
        name: "sea",
        features: &["test-sea"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "",
        script: &[],
        expect: Expect {
            must_contain: &[
                "psci: probing for conduit method from DT.",
                "Internal error: synchronous external abort: 00000000",
                "Kernel panic - not syncing: synchronous external abort: Fatal exception",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Unable to handle kernel", "reboot: Power down"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(10),
    },
    Scenario {
        // The boot command line picks PID 1, its arguments and the memory
        // reserve. `pie` powers the machine off itself.
        name: "rdinit",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/pie user_reserve_pages=8192 nonsense -- one \"two words\"",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/pie user_reserve_pages=8192 nonsense",
                "rust_kernel: user memory reserve: 8192 pages",
                "rust_kernel: ignored boot option: nonsense",
                "pie: loaded at the ET_DYN base OK",
                "pie: args: [one] [two words]",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "pie: FAIL", "Hello from EL0!"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // A machine without a clock chip boots too. `pie` is the shortest
        // program that powers the machine off.
        name: "no-rtc",
        features: &["test-no-rtc"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/pie",
        script: &[],
        expect: Expect {
            must_contain: &[
                "rust_kernel: no clock chip: the time of day starts at 1970-01-01T00:00:00 UTC",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "pie: FAIL", "setting system clock"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // Somebody types: `ttytest`, as PID 1, asks for each answer.
        name: "tty",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/ttytest",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs.
        name: "tty-smp",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/ttytest",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY_SMP,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // And while six other programs never stop (M7 plan, Task 13).
        name: "tty-load",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/ttytest -- load",
        script: TTY_SCRIPT,
        expect: Expect {
            must_contain: &TTY_LOAD,
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // A read of the terminal waits between its check and the taking of the
        // line, and the reader falls behind in that time.
        name: "tty-race",
        features: &["test-tty-race"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/ttytest -- race",
        script: RACE_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/ttytest -- race",
                "smp: Brought up 1 node, 4 CPUs",
                "ttytest: 20 races, no line for the wrong group OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "ttytest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // Eight lanes of test programs at the same time (M7 plan, Task 13).
        // They end in any order.
        name: "load",
        features: &[],
        archive: Archive::Default,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/loadtest",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/loadtest",
                "smp: Brought up 1 node, 4 CPUs",
                // No program was skipped.
                "loadtest: 8 lanes OK (200 programs, 0 skipped, ",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[
                "loadtest: lane 1 OK (10 rounds)",
                "loadtest: lane 2 OK (10 rounds)",
                "loadtest: lane 3 OK (10 rounds)",
                "loadtest: lane 4 OK (10 rounds)",
                "loadtest: lane 5 OK (10 rounds)",
                "loadtest: lane 6 OK (10 rounds)",
                "loadtest: lane 7 OK (10 rounds)",
                "loadtest: lane 8 OK (10 rounds)",
            ],
            once: &["loadtest: 8 lanes OK "],
            must_not_contain: &["FAIL", "Kernel panic", "Out of memory", "user panic"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        // `timetest` takes 15 seconds in each round: it waits for real time.
        timeout: Duration::from_secs(600),
    },
    Scenario {
        // Who has the `umask` 707 may not see PID 1 in `/proc`, not even in
        // files that it has opened before.
        name: "proc-hidden",
        features: &["test-proc-hidden"],
        archive: Archive::Default,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/proctest -- hidden",
        script: &[],
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/proctest -- hidden",
                "proctest: PID 1 is hidden, open files too OK",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "proctest: FAIL"],
            must_not_contain_after: None,
        },
        allowed_unknown: None,
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The M6 exit test: PID 1 is the shell of a real Linux program.
        name: "busybox",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/bin/sh",
        script: BUSYBOX_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/sh",
                // As on Linux: `/dev/console` is no controlling terminal.
                "can't access tty; job control turned off",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "Out of memory", "panicked"],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs.
        name: "busybox-smp",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/bin/sh",
        script: BUSYBOX_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/sh",
                "smp: Brought up 1 node, 4 CPUs",
                // As on Linux: `/dev/console` is no controlling terminal.
                "can't access tty; job control turned off",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &["Kernel panic", "Out of memory", "panicked"],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(240),
    },
    Scenario {
        // The shell leads a session that owns the terminal, so Ctrl-C ends
        // the program that runs, and not the shell.
        name: "busybox-ctrl-c",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpus: 1,
        cmdline: "rdinit=/bin/setsid -- -c /bin/sh",
        script: &CTRL_C_ALL_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/setsid -- -c /bin/sh",
                "half^C",
                "st=130",
                "st=131",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &[
                "job control turned off",
                "Kernel panic",
                "Out of memory",
                "panicked",
            ],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(120),
    },
    Scenario {
        // The same on four CPUs, and before that with a program that never
        // makes a system call. `smptest` proves that a signal reaches another
        // CPU; here it comes from the terminal.
        name: "busybox-ctrl-c-smp",
        features: &[],
        archive: Archive::Busybox,
        machine: "virt",
        cpus: 4,
        cmdline: "rdinit=/bin/setsid -- -c /bin/sh",
        script: &CTRL_C_SMP_SCRIPT,
        expect: Expect {
            must_contain: &[
                "Kernel command line: rdinit=/bin/setsid -- -c /bin/sh",
                "smp: Brought up 1 node, 4 CPUs",
                "spin-ready",
                "^C",
                "st=130",
                "half^C",
                "st=130",
                "st=131",
                "reboot: Power down",
            ],
            must_contain_anywhere: &[],
            once: &[],
            must_not_contain: &[
                "job control turned off",
                "Kernel panic",
                "Out of memory",
                "panicked",
            ],
            must_not_contain_after: Some(NO_FAULT_IN_THE_SHELL),
        },
        allowed_unknown: Some(BUSYBOX_UNKNOWN),
        timeout: Duration::from_secs(240),
    },
];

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
        assert!(BOOT.starts_with(BOOT_START) && BOOT_SMP.starts_with(BOOT_START));
        assert_eq!(BOOT.last(), Some(&"reboot: Power down"));
        assert!(BOOT.contains(&"smp: Brought up 1 node, 1 CPU") && !BOOT.contains(&FOUR_CPUS[0]));
        assert!(BOOT_SMP.contains(&FOUR_CPUS[0]) && SMPTEST.iter().all(|line| BOOT_SMP.contains(line)));
    }

    /// Two scenarios with one name: `cargo xtask scenario` would only find the
    /// first.
    #[test]
    fn names_are_unique() {
        for (i, s) in SCENARIOS.iter().enumerate() {
            assert!(SCENARIOS[..i].iter().all(|other| other.name != s.name), "{}", s.name);
        }
    }

    /// No answer that a step waits for may be in a line that is typed, or
    /// the echo would match it.
    #[test]
    fn busybox_answers_are_not_in_the_typing() {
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
            (BUSYBOX_SCRIPT, &first[..]),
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
