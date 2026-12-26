# 06 — Running busybox: signals, the terminal, and the missing system calls (ARM64)

**Linux reference:** v7.3 (`c03c1a14507d`), in `reference/linux`. All line numbers refer to that tree. Links into our Rust code refer to the end of M5.

**What M6 should show.** A static busybox `sh` runs as PID 1. A person (or the test) types `echo`, `ls /` and `cat`, and they work.

**The main idea.** Until now we wrote both sides: the kernel and the programs. Busybox was built by other people, for Linux. It does not know our limits. So this study starts with a measurement: what does a real busybox ask of a real Linux 7.3?

## Files read

| Linux source | What to look for |
|---|---|
| `kernel/signal.c` (roadmap) | Send, block, ignore, take and act on a signal |
| `arch/arm64/kernel/signal.c` (roadmap) | The signal frame on the user stack, `rt_sigreturn`, restarting a system call |
| `drivers/tty/n_tty.c` (roadmap) | The line discipline: echo, line editing, Ctrl-C, reads |
| `include/uapi/asm-generic/errno-base.h` (roadmap) | Errors 1 to 34. `include/linux/errno.h:14-18` has the restart codes, which programs must never see |
| `drivers/tty/tty_io.c`, `drivers/tty/tty_jobctrl.c` | Opening a terminal, `ioctl`, the controlling terminal |
| `drivers/tty/serial/amba-pl011.c`, `drivers/tty/tty_buffer.c` | A byte's way from the UART to the line discipline |
| `kernel/entry/common.c`, `arch/arm64/kernel/fpsimd.c` | Work before the return to user mode; FP registers per task |
| `kernel/fork.c`, `kernel/exit.c`, `kernel/sys.c` | `vfork`, waiting, process groups and sessions |
| `mm/mmap.c`, `mm/vma.c`, `fs/binfmt_elf.c` | `brk`, `mmap`, `munmap`; loading a position-independent program |
| `fs/select.c`, `fs/stat.c`, `fs/readdir.c`, `fs/fcntl.c`, `init/main.c`, `init/initramfs.c` | The smaller calls; `rdinit=`; hard links in the archive |

## The experiment: what busybox really needs

On 2026-12-24 I booted Alpine Linux's kernel 7.3.9 in our QEMU (`virt`, `cortex-a72`, 512 MiB). The root was a small initramfs with Alpine's `busybox-static` 1.38.0-r13 and `strace` 7.2. A script typed the commands. Everything ran in a temporary folder; nothing was added to the project.

### The program file

- 1,116,400 bytes, built with the musl C library, stripped.
- It is a **static PIE**: ELF type `ET_DYN`, first address 0, no interpreter. The kernel chooses where to load it, and the program fixes its own pointers. **Our parser refuses it**: [`parse`](../../klib/src/elf.rs) takes only `ET_EXEC`.
- Two `PT_LOAD` segments, R+X and R+W, with 64 KiB alignment. No W+X, so our W^X rule can stay.
- The program headers are inside the first segment. So `AT_PHDR` will be a real address. A static PIE needs it to find where it was loaded.
- It uses FP/SIMD registers in ordinary code (`stp q0, q0`, `movi`), for example in `memset`. **Today that kills the process**, because we never turn FP on at EL0.
- It has one `dc zva` (zero a cache line). It reads `DCZID_EL0` first, so it also works if the kernel does not allow the instruction.

### The calls it makes

A shell script (`sh -c`) and an interactive shell with `echo`, `ls /`, `cat` made these calls. "We have it" means that the number exists today, not that every flag works.

| Group | Calls | Have it? |
|---|---|---|
| Processes | `clone`, `execve`, `wait4`, `exit_group`, `getpid`, `getppid` | Yes, but see `clone` below |
| Process, small | `set_tid_address`, `getuid`, `geteuid`, `uname` | No |
| Memory | `brk`, `mmap`, `munmap` | No |
| Files | `openat`, `close`, `read`, `write`, `dup3`, `pipe2` | Yes, `O_APPEND` is missing |
| Files | `newfstatat`, `getdents64`, `fcntl`, `writev`, `sendfile`; `chdir` for `cd` | No |
| Signals | `rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn`; `kill`; `rt_sigsuspend` for `wait` | No |
| Terminal | `ioctl` (`TCGETS`, `TCSETS`, `TIOCGWINSZ`, `TIOCGPGRP`), `ppoll`, `nanosleep` | No |
| With a controlling terminal | `setsid`, `getpgid`, `setpgid`, `tkill`, `ioctl` (`TIOCSCTTY`, `TIOCSPGRP`) | No |
| `poweroff -f`, `sync` | `sync`, `reboot` | `reboot` only |

### What breaks without each call

I made one call at a time fail with `-ENOSYS` (`strace -e inject=…`) and ran the same commands.

| Call that failed | What happened |
|---|---|
| `mmap` | `sh: out of memory`. Nothing works |
| `newfstatat` | No command is found |
| `clone` | `can't fork` |
| `openat`, `getdents64` | `cat` and `ls` fail, or `ls` prints nothing |
| `fcntl` | `echo x > file` fails |
| `dup3`, `pipe2` | Pipes and redirection fail |
| `wait4` | Output in the wrong order, wrong exit status |
| `rt_sigreturn` | The shell is lost after its first `SIGCHLD`: it ended in my run, and called `rt_sigreturn` again and again in the review's run |
| `writev` | `ls` output, the prompt and error messages are lost |
| `getuid` | Everything ran, but one write to `/tmp` printed `Permission denied`. The review's run, with another script, did not show this. The reason is not known |
| `ppoll` | Works, but prints `poll: Function not implemented` at each prompt |
| `ioctl` | Works. The shell stops editing lines itself and reads whole lines |
| `brk`, `munmap`, `sendfile`, `uname`, `getpid`, `getppid`, `set_tid_address`, `rt_sigaction`, `rt_sigprocmask`, `nanosleep` + `geteuid` | The commands still work |

Two details of the flags, from the traces:

- With a controlling terminal, the shell calls `wait4` with `WUNTRACED` (`strace` prints `WSTOPPED`, the same bit), alone or with `WNOHANG` (`include/uapi/linux/wait.h:5-7`). Our [`sys_wait4`](../../kernel/src/kernel/exit.rs) refuses that bit today, and the shell then reports exit status 255 for every command.
- For a redirection the shell calls `fcntl(fd, F_DUPFD_CLOEXEC, 10)`: a copy of the fd, at number 10 or higher. It also uses `F_SETFD`.

### Five results that change the design

1. **Commands start with `vfork`, not `fork`.** The shell calls `clone(CLONE_VM|CLONE_VFORK|SIGCHLD)`. The child uses the parent's memory, and the parent sleeps until the child calls `execve` or exits. In the script trace there were 3 `vfork`s and 2 plain forks (for a pipeline). Our [`sys_clone`](../../kernel/src/kernel/fork.rs) refuses every flag but `SIGCHLD`.
2. **The shell edits its own line.** It turns off `ICANON`, `ECHO` and `ISIG` with `TCSETS`, and echoes each letter itself. So there are two modes to get right: raw at the prompt, and line mode while `cat` runs.
3. **`sh` directly on `/dev/console` has no job control.** Linux prints `can't access tty; job control turned off`. I typed Ctrl-C while `cat` ran: only `^C` appeared, and `cat` went on. Linux never makes `/dev/console` a controlling terminal by itself (`drivers/tty/tty_io.c:2137-2141`).
4. **One boot option gives Ctrl-C.** With `rdinit=/bin/setsid … -- -c /bin/sh`, PID 1 is still the shell, and Ctrl-C ends `cat`.
5. **Ctrl-Z does nothing in that setup, on real Linux.** The children of `init` form an "orphaned" process group, because nobody could continue them. Linux ignores the terminal's stop signals there (`kernel/exit.c:359-376`, `kernel/signal.c:3052-3060`). So for a shell that is PID 1, leaving out "stop" is the correct behavior.

## How Linux does it

### 1. The life of a signal

A signal has two halves. **Sending** only sets a bit and wakes the target. **Taking** happens later, in the target itself, just before it returns to user mode.

**Sending** (`kill(pid, sig)`):

1. `SYSCALL_DEFINE2(kill` → `kill_something_info` chooses the targets: one process, a process group (`pid` 0 or below -1), or everyone but PID 1 and the caller (`pid` -1) (`kernel/signal.c:4028-4031`, `kernel/signal.c:1615-1649`).
2. `check_kill_permission` compares user IDs (`kernel/signal.c:805-839`).
3. `prepare_signal` asks if the signal is ignored. If so, it is dropped now. A blocked signal is never dropped, because its handler may change before it is unblocked (`kernel/signal.c:877-942`, `kernel/signal.c:106-125`).
4. `__send_signal_locked` adds a `sigqueue` entry with the details and sets the bit in `pending`. Signals 1 to 31 are not counted: if the bit is set already, nothing is added (`kernel/signal.c:1061-1180`, `kernel/signal.c:1041-1044`).
5. `complete_signal` → `signal_wake_up_state` sets `TIF_SIGPENDING` and wakes a task in an interruptible sleep (`kernel/signal.c:969-1039`, `kernel/signal.c:727-742`).

**Taking**:

6. `__exit_to_user_mode_loop` runs with interrupts on. It loops while there is work: reschedule, or a pending signal → `arch_do_signal_or_restart` (`kernel/entry/common.c:42-90`).
7. `get_signal` takes the next unblocked signal. Faults (`SIGSEGV` and others) come first, then the lowest number (`kernel/signal.c:2876-3123`, `kernel/signal.c:185-229`). Then:
   - ignored: take the next one;
   - default: ignore, stop, or `do_group_exit(signr)`, which never returns;
   - a handler: return it to the architecture code. With `SA_ONESHOT` the action goes back to default.
8. `handle_signal` → `setup_rt_frame` writes the frame and changes the saved registers. Then `signal_delivered` blocks the signal itself and `sa_mask` while the handler runs (`arch/arm64/kernel/signal.c:1594-1621`, `kernel/signal.c:3135-3153`).

**PID 1 is special.** A signal with the default action is dropped when it is sent to `init`, `SIGKILL` included (`kernel/signal.c:84-104`). A fault is different: `force_sig_info_to_task` removes this protection, so a crash in `init` still ends it, and the kernel panics (`kernel/signal.c:1328-1361`).

### 2. The signal frame

The kernel "calls" a function in user mode. It saves the interrupted state on the **user's** stack:

```text
old sp ─► ┌──────────────────────────────┐
          │ frame record: x29, x30       │  16 bytes
          ├──────────────────────────────┤
          │ siginfo          (128 bytes) │
          │ ucontext: flags, altstack,   │
          │   the old signal mask        │  rt_sigframe:
          │   fault_address, x0–x30,     │  4,688 bytes
          │   sp, pc, pstate             │
          │   4 KiB: FP registers, then  │
          │   an empty record as the end │
new sp ─► └──────────────────────────────┘
```

- `get_sigframe` finds the place, 16-byte aligned (`arch/arm64/kernel/signal.c:1410-1436`). The layouts are `arch/arm64/kernel/signal.c:45-48`, `arch/arm64/include/uapi/asm/ucontext.h:22-31` and `arch/arm64/include/uapi/asm/sigcontext.h:28-37`.
- `setup_return` sets `x0` = signal number, `x1` and `x2` = pointers to `siginfo` and `ucontext` (only with `SA_SIGINFO`), `sp` = the frame, `pc` = the handler and `x30` = the return function (`arch/arm64/kernel/signal.c:1481-1541`).
- The return function comes from the program if it set `SA_RESTORER`. Otherwise it is in the vDSO, a page of kernel code that every program gets. In all my traces musl set `SA_RESTORER`, so **we need no vDSO**.
- If the frame cannot be written (a bad stack), the process gets `SIGSEGV` (`kernel/signal.c:3155-3161`).

**The way back.** The return function calls `rt_sigreturn`. The kernel reads the whole frame back: the mask, all registers, and the FP state (`arch/arm64/kernel/signal.c:1132-1169`, `arch/arm64/kernel/signal.c:1019-1078`).

**It must not lose `x0`.** A signal can arrive just after a call succeeded. In my trace `SIGCHLD` came after a `wait4` that returned PID 357, and `rt_sigreturn` "returned" 357 too. So Linux returns the restored `x0` as the result of `rt_sigreturn`. It also forgets that this was a system call, so an old `x0` that looks like a restart code starts nothing (`arch/arm64/kernel/signal.c:1038-1041`).

**This is the most dangerous call in M6.** The frame is user memory, so the program can write anything in it, `pstate` included. `pstate` says which exception level `eret` returns to. A kernel that trusts it gives EL1 to any program. Linux checks it in `valid_user_regs`: the mode must be EL0, 64-bit, with interrupts not masked (`arch/arm64/kernel/ptrace.c:2548-2564`).

### 3. Restarting a system call

A signal wakes `read` in the middle of its sleep. What should `read` return?

1. The sleeping call returns an internal code: `-ERESTARTSYS` (`read`, `wait4`) or `-ERESTARTNOHAND` (`ppoll`, `rt_sigsuspend`).
2. `arch_do_signal_or_restart` sees it. It puts back the old `x0` and moves `pc` back by 4 bytes, onto the `svc` (`arch/arm64/kernel/signal.c:1632-1701`). This happens before the frame is built, so the frame holds the right values.
3. No handler runs → the call simply runs again. The program sees nothing.
4. A handler runs → `-EINTR`, unless the code was `-ERESTARTSYS` and the handler has `SA_RESTART`.
5. `nanosleep` uses `-ERESTART_RESTARTBLOCK`, because running it again would sleep the full time again. `restart_syscall` continues it (`kernel/time/hrtimer.c:2427-2460`, `kernel/signal.c:3245-3249`). In my traces this happened only after Ctrl-Z and `fg`.

We already save `orig_x0` and `syscallno` in [`PtRegs`](../../foundation/src/arch/aarch64/entry.rs), so step 2 fits our frame.

### 4. `SIGCHLD`, `fork` and `exec`

- **Exit.** `do_notify_parent` sends `SIGCHLD` with the child's PID and status, and wakes the parent's `wait4`. If the parent ignores `SIGCHLD`, the child is reaped at once and never becomes a zombie (`kernel/signal.c:2241-2341`).
- **`fork`** copies the actions and the mask. The child's pending set starts empty (`kernel/fork.c:1699-1722`).
- **`exec`** sets every handler to default, because the handler's code is gone. Ignored signals stay ignored, and the mask is kept (`kernel/signal.c:526-540`, called at `fs/exec.c:1303`).
- **`vfork`.** `copy_mm` shares the memory for `CLONE_VM`. `kernel_clone` sleeps in `wait_for_vfork_done`. The child wakes it from `mm_release`, when it leaves the shared memory by exec or exit (`kernel/fork.c:1568-1604`, `kernel/fork.c:2727-2825`, `kernel/fork.c:1445-1463`, `kernel/fork.c:1478-1509`). The parent sleeps in a *killable* state: only a deadly signal can wake it.

### 5. From a key to `read`

1. The UART raises its interrupt. `pl011_int` reads the raw status and `pl011_fifo_to_tty` empties the FIFO (`drivers/tty/serial/amba-pl011.c:1667-1705`, `drivers/tty/serial/amba-pl011.c:377-424`). `pl011_enable_interrupts` had turned on two sources: "FIFO filled to a level" and "receive timeout", which reports a single key (`drivers/tty/serial/amba-pl011.c:1917-1945`).
2. `tty_flip_buffer_push` queues work and the interrupt ends. Later a **worker thread** runs `flush_to_ldisc` (`drivers/tty/tty_buffer.c:535-541`, `drivers/tty/tty_buffer.c:469-514`). The line discipline can take sleeping locks, so it must not run in the interrupt.
3. `n_tty_receive_buf_standard` looks at each byte. A bitmap of 256 bits says which bytes are special now. `n_tty_set_termios` builds it from the terminal's settings (`drivers/tty/n_tty.c:1547-1584`, `drivers/tty/n_tty.c:1774-1855`).
4. A special byte goes to `n_tty_receive_char_special` (`drivers/tty/n_tty.c:1330-1385`):
   - Ctrl-C, Ctrl-\\, Ctrl-Z (with `ISIG`): `isig` signals the foreground process group and empties the input (`drivers/tty/n_tty.c:1067-1099`);
   - `\r` becomes `\n` (with `ICRNL`): the Enter key sends `\r`;
   - backspace, Ctrl-W, Ctrl-U: `eraser` removes bytes and draws over them (`drivers/tty/n_tty.c:925-1041`);
   - Ctrl-D: ends the line without adding a byte.
5. In line mode (`ICANON`), readers see nothing before the end of the line. `canon_head` moves there and wakes them (`drivers/tty/n_tty.c:1234-1243`). In raw mode every byte counts at once.
6. `n_tty_read` sleeps until there is input. In line mode it returns at most one line. Ctrl-D on an empty line gives 0 bytes, which is EOF (`drivers/tty/n_tty.c:2184-2313`, `drivers/tty/n_tty.c:1991-2046`).
7. Output goes the other way: `do_output_char` turns `\n` into `\r\n` with `OPOST` and `ONLCR` (`drivers/tty/n_tty.c:402-461`). Our [console](../../foundation/src/console.rs) does this always.

The settings live in `struct termios`: four flag words and an array of control characters (`include/uapi/asm-generic/termbits.h:10-17`). The defaults are in `tty_std_termios` (`drivers/tty/tty_io.c:124-134`).

### 6. Sessions, process groups and the controlling terminal

- A **process group** is one job: `ls / | cat` is two processes in one group. A **session** is one login: a shell and all its jobs.
- A session can have one **controlling terminal**, and the terminal has one **foreground group**. Ctrl-C goes to that group, so it ends `cat` and not the shell.
- `setsid` makes a session. It fails with `-EPERM` for a group leader (`kernel/sys.c:1268-1301`). `setpgid` moves a process between groups; a parent may move a child only until the child's exec (`kernel/sys.c:1114-1185`).
- `TIOCSCTTY` takes the terminal, `TIOCSPGRP` sets the foreground group (`drivers/tty/tty_jobctrl.c:365-412`, `drivers/tty/tty_jobctrl.c:493-526`).
- For each command the trace shows: `vfork`; the child calls `setpgid(0, own pid)` and `TIOCSPGRP`; then exec. After `wait4` the shell takes the terminal back with `TIOCSPGRP`.
- A background process that reads the terminal gets `SIGTTIN`. In an orphaned group it gets `-EIO` instead (`drivers/tty/tty_jobctrl.c:33-67`).

### 7. FP/SIMD registers

There are 32 registers of 16 bytes, plus `FPSR` and `FPCR`: 528 bytes in all (`arch/arm64/include/uapi/asm/ptrace.h:95-100`). Linux's kernel code does not use them, so they can stay in the CPU during a system call.

`fpsimd_thread_switch` saves the old task's registers. It does not load the new ones. It sets `TIF_FOREIGN_FPSTATE`, and the load happens just before the return to user mode, if the registers belong to someone else (`arch/arm64/kernel/fpsimd.c:1580-1612`, `arch/arm64/kernel/fpsimd.c:1764-1798`). `exec` clears them, so a new program cannot see the old one's data (`arch/arm64/kernel/fpsimd.c:1649-1692`).

`fork` and `vfork` do **not** clear them. `arch_dup_task_struct` saves the parent's live registers first, so the child starts with a copy (`arch/arm64/kernel/process.c:349-362`).

The signal frame uses another order: `fpsr` and `fpcr` come before the 32 registers there, and after them in the task (`arch/arm64/include/uapi/asm/sigcontext.h:77-82`). A plain copy of the 528 bytes would be wrong.

### 8. Memory calls and the static PIE

- **`mmap`** without a file: check the length and flags, find a free range from the top down, add a VMA. No page is touched until the first fault (`mm/mmap.c:338-579`, `mm/vma.c:3156-3197`).
- **`munmap`** can cut a VMA in two (`mm/vma.c:1710-1733`, `mm/vma.c:544-631`). `MAP_FIXED` first removes what is there.
- **`brk`** moves the end of the heap. On failure it returns the **old** end, not an error (`mm/mmap.c:117-216`).
- musl calls `brk` twice, puts a `PROT_NONE` guard page there with `MAP_FIXED`, then uses `mmap` for the rest.
- **`ET_DYN`**: `load_elf_binary` computes the whole size and the largest alignment, chooses a base, and adds it (the "load bias") to every address. For a file without an interpreter, the base comes from the `mmap` area (`fs/binfmt_elf.c:1073-1175`). `AT_PHDR` and `AT_ENTRY` include the bias.

### 9. Which program is `init`

`rdinit=` replaces `/init` (`init/main.c:590-601`). Words after `--` on the command line become its arguments (`init/main.c:1026-1033`). The path becomes `argv[0]` (`init/main.c:1472-1485`). Busybox looks at `argv[0]` to choose its command: a busybox copy named `/init` would run busybox's own `init`, not `sh`.

Busybox needs one name per command (`/bin/sh`, `/bin/ls`, …). In a cpio archive these can be hard links: entries with the same inode number and `nlink` ≥ 2. `maybe_link` connects them (`init/initramfs.c:355-365`, `init/initramfs.c:94-121`).

## Key data structures

| Structure | What it holds; who owns it |
|---|---|
| `struct sighand_struct` (`include/linux/sched/signal.h:21-26`) | The 64 actions and their lock. Shared by threads; each process has its own |
| `struct sigpending` (`include/linux/signal_types.h:32-35`) | A 64-bit set and a list with the details. One per task, one per process |
| `task->blocked` | The mask. Only the task itself changes it |
| `struct ksignal` (`include/linux/signal_types.h:67-71`) | One taken signal, on its way to the frame |
| `struct n_tty_data` (`drivers/tty/n_tty.c:84-125`) | The 4096-byte input ring, the line ends, the echo ring, the special-byte bitmap. Owned by the terminal |
| `struct tty_struct` (`include/linux/tty.h:189`) | One terminal: its settings, driver, session and foreground group |

## Engineering techniques worth stealing

- **Two halves.** Sending a signal touches only a bit and a wake-up. All the hard work happens in the target, at one known place, with no lock held by someone else.
- **One exit loop.** Reschedule, signals and FP state are all "work before user mode". Linux checks again after each round, with interrupts masked.
- **Internal error codes.** A sleeping call does not need to know about handlers. It says "interrupted", and one place decides.
- **A table for the common byte.** One bit per byte value tells the line discipline if it can take the fast path.
- **Short interrupts.** The UART handler moves bytes and leaves.
- **Counters that never wrap in practice.** `read_head` and `read_tail` only grow; a mask gives the ring index. "Full" and "empty" cannot be confused.

## Our Rust design and why it differs

| Linux way | Our way | Reason |
|---|---|---|
| Signal sets, queues, per-thread and per-process | Pure code in `klib`: `SigSet(u64)`, 64 actions, one pending set with one `siginfo` per number. Real-time signals are not queued | One thread per process. Everything can be tested on the Mac |
| `exit_to_user_mode_loop` | The `exit_to_user` hook grows: reschedule, then signals, then check again. `ret_from_fork` goes through it too | This closes the M4 minor about `ret_from_fork` |
| `setup_rt_frame` changes `pt_regs` | The bytes of the frame are built and parsed in `klib`. `foundation` offers a safe way to read and replace the user registers. **It forces `pstate` to EL0 itself** and never trusts its caller | A mistake in safe code must not be able to reach EL1 |
| Read the frame, change state step by step | Copy the whole frame in, check it, then change the state all at once | Simpler to reason about; a bad frame changes nothing |
| vDSO return function | The program must give `SA_RESTORER`. If it sets a handler without it, `rt_sigaction` returns `-EINVAL` | No vDSO. A clear error at once |
| A fault kills (our M4 way) | A fault sends a forced signal. The default still prints our report and kills. EL0 `brk` gives `SIGTRAP` | Programs can catch `SIGSEGV`; the M4 list asked for this |
| FP state loaded late | At a switch between tasks: save the old, load the new, for user tasks only. A child of `fork` or `vfork` gets its own copy of the parent's live registers. Only a successful `exec` starts with zeros | 528 bytes is cheap on one CPU. The late load can come with M7, after measuring |
| `rt_sigreturn` returns the restored `x0` | The same: the hook returns the restored `x0`, because [`el0_svc`](../../foundation/src/arch/aarch64/traps.rs) always writes the result there. The saved call number is cleared, so nothing restarts | Returning 0 would lose the result of the interrupted call |
| `wait4` reports stopped children with `WUNTRACED` | Accept the flag, but report only exits: no child can stop yet. Other unknown flags still give `-EINVAL` | The shell always passes it with a terminal (question 1) |
| `CPACR_EL1` | Turn FP on for EL0. The kernel stays soft-float; only the save and load code in `foundation` uses the registers | A small test shows that `global_asm!` with `.arch_extension simd` builds for our soft-float target |
| `mm_struct` with a reference count | `Task.mm` becomes a shared pointer to a locked `AddressSpace`. A `vfork` child holds a second reference. The parent is woken once, by a **successful** `exec` or by the child's exit, a kill included. A failed `exec` wakes nobody | `vfork` is the normal way to start a command. No page is copied |
| VMA tree with split and merge | `VmaSet` learns to remove a range, cutting areas in two. The table gets `unmap`, with a TLB flush. `PROT_NONE` areas can exist | Needed by `munmap` and `MAP_FIXED`. The set logic is pure |
| `mmap` | Only private memory without a file. W+X gives `-EACCES`; Linux allows it | It keeps our W^X rule |
| `brk` | A real one, though busybox can live without it | It is small, and other C libraries need it |
| Load bias | `parse` accepts `ET_DYN` without an interpreter. The caller gives the base | Pure and testable. A random base later is then one changed number |
| PL011 driver + flip buffer + worker | The handler puts bytes in a fixed ring in `foundation`. A kernel thread runs the line discipline | Sending a signal takes the process-tree lock, which must stay out of interrupts |
| `n_tty` | A pure state machine in `klib`: one byte in; out come echo bytes, a signal, "line ready". Line mode and raw mode, echo, erase, `ISIG`, `VMIN`/`VTIME` 1/0 only | Terminal bugs are hard to see in QEMU and easy to test on the Mac |
| All of `termios` | Accept the default flags and the ones the shell changes. Store the others, but do nothing | The shell writes back what it read |
| `poll_wait` on each file | `FileOps` gets `poll` with a wait queue. `ppoll` puts the task on all queues, plus a timeout | We have wait queues from M5. The timeout and `nanosleep` need a list of sleepers that the 250 Hz tick checks |
| 64 KiB fixed stack area (ours) | 8 MiB, as Linux's default limit. Pages still come on demand. The limit for arguments stays 32 KiB: it must no longer follow the stack size | Each signal frame takes 4.7 KB |
| Unknown calls | Print the name from `syscall.tbl`, once per number | Busybox repeats `sendfile`; the log must not fill the screen |
| `sendfile` | Not now | `cat` falls back to `read` and `write` |

**Two new places where a lock order matters.** The signal state of a task is a leaf lock: `kill` takes it under the process tree. The terminal lock is never held while sending a signal: find the group first, unlock, then send.

### Security in this milestone

The project's long-term goal is to stop known kinds of attacks. M6 opens three doors, and one stays closed:

- **`rt_sigreturn`**: a forged frame. Force `pstate`; check `sp`, sizes and record types. Take only the condition flags from the user's `pstate`. Refuse a record that appears twice, or no end record. Remove `SIGKILL` and `SIGSTOP` from the restored mask (`kernel/signal.c:3275-3279`). A bad frame changes nothing and gives `SIGSEGV`. Test it with a program that writes a bad frame and must not get EL1.
- **Data leaks**: the frame and `struct stat` have padding. Build them from zeroed buffers. Clear the FP registers on `exec`.
- **`kill`**: everyone is user 0 today, so every process can signal every other. PID 1 is protected by Linux's rule. Kernel threads must never be a target.
- **`TIOCSTI`** (closed): it pushes fake keys into a terminal. Linux's own help text calls it "a malicious privilege escalation mechanism" (`drivers/tty/Kconfig:147-166`). We never add it.

More checks for the plan:

- **`TIOCSPGRP`**: the new foreground group must belong to the terminal's session.
- **Limits.** Bound the counts given to `ppoll` and `writev`, and the number of mappings. Running out of memory must fail the call, not stop the kernel.
- **`munmap`**: flush the TLB before a freed page is used again.
- **`exec` arguments.** [`copy_string`](../../kernel/src/fs/exec.rs) zeroes the whole remaining budget for each string. With 1,800 one-byte arguments that is 29.8 MB of zeroing. Reuse one small buffer.
- **`AT_RANDOM` is not secure.** [`load_elf_binary`](../../kernel/src/fs/binfmt_elf.rs) fills it from the timer and a test generator. musl uses these bytes for its stack protection, so that protection is weak for now. It needs a real random source before random load addresses.

### What would demonstrate the design

- **Host tests.** Signal sets and default actions; frame build and parse, with bad sizes, bad types and bad `pstate`; the line discipline with real key sequences (erase, Ctrl-D in the middle of a line, a line longer than 4095 bytes); VMA cuts at the start, middle and end; an `ET_DYN` file at two bases.
- **Our own test programs in QEMU.** A handler runs and returns with all registers unchanged, FP included. `read` and `wait4` are interrupted with and without `SA_RESTART`. `SIGPIPE` ends a writer. `vfork`: a write by the child is seen by the parent, and the parent does not run early. A `vfork` child whose `exec` fails still blocks its parent. A `fork` child starts with the parent's FP values, and later changes stay separate. A `SIGCHLD` handler does not change the result of `wait4`. Two processes keep different FP values under preemption.
- **The exit test.** `xtask` starts QEMU, waits for the prompt, types a line, waits for the answer, and so on, with a time limit. Today [`run_with_timeout`](../../xtask/src/qemu.rs) closes the input, so this part is new. The last line typed is `poweroff -f`. Check the output **and** the exit status (`echo $?`): without `getdents64`, `ls` prints nothing.
- **Old tests that must change.** `hello` expects a console read to give `-EIO` at once; with a real terminal it would wait forever. `pipetest` expects a writer to survive a broken pipe; it must ignore `SIGPIPE` there, and a new test checks that `SIGPIPE` kills by default. The archive parser refuses every hard link; it must accept correct ones and refuse links that do not match.
- **The leak test** also counts signal and terminal objects, and runs a `vfork` program.

### Decisions carried from earlier milestones

| Item | Recommendation for M6 |
|---|---|
| Copy-on-write `fork` | Not now. `vfork` removes the common case (question 3) |
| `brk`, `mmap`, `munmap`, FP/SIMD state | Do them; busybox needs them |
| `SIGCHLD`, `SIGPIPE`, `-ERESTARTSYS`, `SIGTRAP` for `brk` | Do them |
| Credentials, `CAP_SYS_BOOT` for `reboot` | Everyone is user 0 (question 5). The review suggested that only PID 1 may power off. Not now: `poweroff -f` typed in the shell runs as a child |
| Wake-up preemption | Not now. A key may wait for the next tick (4 ms). Measure the echo delay first |
| ASIDs, lazy TLB, kernel image in the high half | Not now. Look again before M7 |
| `lseek`, `O_APPEND`, `mkdir`/`rmdir`, `chdir`/`getcwd` | Do `O_APPEND`, `chdir` and `getcwd`. The others are not in the exit test |
| `HOME=/` and the read-only root | The shell tries to write `/.ash_history` and goes on if it cannot. No change |

## What the review changed

The user brought a review of this note on 2026-12-24. Each point was checked against Linux and our code before it went in. It corrected one mistake (a new process **copies** the FP registers) and added two missing facts (`WUNTRACED`, and the `x0` of `rt_sigreturn`). It also gave the list of old tests to change and the extra security checks above.

The review's speed measurements were not repeated here, so this note does not use them. One idea to check later: each `exec` of busybox copies about 1.06 MiB (272 pages) from the archive, because we load a program's pages at once.

## Open questions

The user answered on 2026-12-24: option A for all five questions.

1. **How much terminal control should M6 have?**
   - **A (recommended).** Sessions, process groups, a controlling terminal, Ctrl-C and Ctrl-\\. No "stop" (Ctrl-Z, `fg`, `bg`). For a shell that is PID 1, real Linux ignores Ctrl-Z too. This is the last part of the plan, after the exit test passes.
   - **B.** Only what the exit test needs. The shell says "job control turned off", and Ctrl-C does nothing. Smaller, but a running `cat` can end only with Ctrl-D.
   - **C.** Everything in A, plus stop and continue. It adds a new task state, `SIGCONT`, and more `wait4` rules, and we can see it only in a second shell.
   - **Answer (user, 2026-12-24): A.**

2. **Where does the busybox file come from?**
   - **A (recommended).** A new command, `cargo xtask fetch-busybox`. It downloads Alpine's `busybox-static` with the Mac's `curl`, checks a SHA-256 written in our code, and keeps the file in a git-ignored folder. It also accepts a file you already have, because Alpine removes old versions.
   - **B.** Build busybox from source in Docker. We control every option, but it is slow and needs Docker running.
   - **C.** Commit the 1.1 MB binary. Easy, but the repository is public, and the GPL then asks us to offer its source too.
   - **Answer (user, 2026-12-24): A.**

3. **How should processes share memory?**
   - **A (recommended).** Real `vfork`: the child borrows the parent's memory, and the parent sleeps. Plain `fork` still copies every page.
   - **B.** A, plus copy-on-write for plain `fork`. It is interesting, but it needs a count for every page and careful TLB work: about one more plan part.
   - **C.** Treat `vfork` as a plain `fork`. Least work, but each command copies the shell's pages, and a program that needs the sharing would break.
   - **Answer (user, 2026-12-24): A.**

4. **How does the kernel choose the shell?**
   - **A (recommended).** Read `rdinit=` and the words after `--` from the boot command line, as Linux does. Our own `/init` stays the default, so all old tests stay the same. The commands are hard links to one busybox file.
   - **B.** A second kernel build whose `/init` starts the shell. No command-line parser, but one more build, and it is less like Linux.
   - **Answer (user, 2026-12-24): A.**

5. **Which protections belong in M6?**
   - **A (recommended).** The ones for the new calls: the checked signal frame, no W+X memory, no `TIOCSTI`, cleared registers. Everyone stays user 0, and programs load at a fixed address. Users, permissions and random addresses then get their own security milestone.
   - **B.** A, plus random load addresses now. The random seed can come from the device tree, as in Linux (`drivers/of/fdt.c:1111-1121`). Failures would be harder to repeat.
   - **C.** A, plus users and permissions now. This touches files, signals and `reboot`, and makes M6 much bigger.
   - **Answer (user, 2026-12-24): A.**

## What really happened (M6 built and tested 2026-12-24 to 2026-12-26)

**The exit test passes.** Alpine's busybox 1.38.0, unchanged, runs its shell as PID 1. This is from the scenario `busybox` on the test PC (QEMU 10.2.1 `virt`, `cortex-a72`, 512 MiB, debug build, rustc 1.101.0), without the terminal's colour codes and with some lines left out:

```
Memory: 509188K/524288K available (776K kernel code, 84K rwdata, 11576K rodata, 15100K reserved)
rust_kernel: rootfs: 24 entries unpacked from the built-in initramfs
/bin/sh: can't access tty; job control turned off
~ # ls /; echo "ls=$?"
rust_kernel: unknown system call 113 (clock_gettime)
rust_kernel: unknown system call 169 (gettimeofday)
bin        etc        fptest     init       pie        spin       undef
cat        fault      fstest     junk       pipetest   tmp        vforktest
dev        forktest   hello      memtest    sigtest    ttytest
ls=0
~ # echo "n=$(ls / | grep et''c | wc -l)"
n=1
~ # echo da''ta > /tmp/f; echo mo''re >> /tmp/f; cat /tmp/f
data
more
/etc # (sleep 1; echo sl''ept) & wait; echo "w=$?"
slept
w=0
/etc # poweroff -f
rust_kernel: unknown system call 198 (socket)
reboot: Power down
```

(The `Memory:` and `rootfs:` lines are from the normal boot; the busybox image is bigger.) In `busybox-ctrl-c` the shell leads a session with a controlling terminal: Ctrl-C and Ctrl-\ end the program in front (status 130 and 131), and the shell goes on.

**The numbers:**
- **18 scenarios**, 404 tests in `klib` and 51 in `xtask`. A full run takes about two minutes.
- **`boot` takes 36 s.** `memtest` takes 19 s of it, because it fills the memory three times. The leak self-test takes 14 s.
- **Kernel stack:** at least 35,608 of 65,536 bytes are left, although a `Task` is about 5 KiB now and is built on the stack.
- **Unknown calls:** busybox asks for `sendfile`, `clock_gettime`, `gettimeofday` and `socket`, and works without them.

**How it was built.** Six parts, 23 tasks. The user chose to write Parts 2 to 6 on the Mac first and to test them on the PC afterwards. So 18 tasks were written and reviewed without one compile. A fresh Opus reviewer read each part:
- Part 1 (the pure parts in `klib`): two test gaps in the line discipline.
- Part 2 (FP registers, `mmap`, static PIE, `vfork`): `vfork` did not check the memory reserve.
- Part 3 (signals): a handler could run before a deadly signal and block it. One host test would not compile.
- Part 4 (files, terminal, `ppoll`): two lines that clippy would probably refuse.
- Part 5 (busybox): three problems that would each have stopped the exit test. `fstest` did not know `/bin`, the script waited for the wrong prompt, and three more unknown calls.
- Part 6 (sessions, Ctrl-C, leak test): no test showed that Ctrl-C reaches only the front group.

**What the first runs on the PC found.** Six rounds, and no bug in the kernel's behaviour:
1. Two places passed `&call()?` where a `&File` is expected, which does not compile. One host test expected the old order of `SignalState::take`, from before the Part 3 fix. Clippy wanted C string literals.
2. Clippy: two branches of an `if` with the same body in `mmap`.
3. A policy check did not know `Arc`: rustc 1.101 calls it `alloc::rcs::arc::Arc`, and 1.100 called it `alloc::sync::Arc`.
4. The leak self-test ended one free page short. It was no leak: at a busier moment the 96-byte slab class took a second page and kept it. The test now adds back the pages that the slabs and the kernel's tables keep, and compares the number of heap objects of each size class. So a lost object of 8 bytes fails it now; before, it took a whole page of them.
5. The busybox scenarios forbade "unhandled exception" in the whole log, but the self-tests before the shell fault on purpose. The rule now starts after the last self-test.
6. All 18 scenarios pass.

**What we learned from writing without a compiler:** the compiler and clippy found five small things in 18 tasks, and the reviews had found the real bugs before. But two of the three test-tool mistakes (4 and 5) could only be seen by running the kernel.

**Experiments that break the kernel on purpose.** Eleven [patches](../superpowers/experiments/2026-12-24-m6/README.md), each in a throwaway copy on the PC, at `36af444`. Nine break one thing, and each time the right test failed: the TLB flush in `munmap`, the wake-up of a `vfork` parent, the memory reserve, the `pstate` check in `rt_sigreturn`, Ctrl-C to the whole session, and four kinds of leak (an address space, a reader, a sleeper, 8 bytes). With a receive ring of 16 bytes instead of 1,024, all 18 scenarios still pass.

**The echo delay**, from a key's interrupt to its echo, 20 keys each, one run in QEMU:

| | Smallest | Middle | Largest |
|---|---|---|---|
| Nothing else runs | 197 µs | 315 µs | 1,843 µs (the first key; then 497 µs) |
| Beside a program that never sleeps | 307 µs | 370 µs | 560 µs |

A person does not feel half a millisecond, so wake-up preemption can wait.

**Changes made while building** (the full list, with what each costs if wrong, is in the plan's ledger, `.superpowers/sdd/2026-12-24-m6-busybox/progress.md`, which git ignores):
- **Unknown calls.** The plan expected only `sendfile`. `ls` also asks for the time, and `poweroff` for a socket. The user decided that clocks wait for M7.
- **A full receive ring loses nothing in QEMU:** the interrupts are held back, and the bytes wait in the UART.
- **No memory for a timer entry:** `sleep_until` lets others run and tries again, because `schedule()` must not fail.
- **`writev` checks every entry first**, as Linux does. The plan checked them on the way.
- **`TIOCSPGRP` accepts the PID of a process that leads no group**, as Linux does. The plan refused it.
- **`exec` marks the process before it closes files.** Linux does it after. A parent that sees a close-on-exec pipe close can then rely on the mark.
- **`sigtest` step 21** is new: `SIGKILL` ends a process that sleeps in `read`, `nanosleep` or `wait4`.

**Where we differ from Linux on purpose:**
- There is no "stop": no Ctrl-Z, and `SIGSTOP` does nothing.
- A background read of `/dev/console` gives `-EIO`. Linux allows it for this one device.
- Real-time signals are not queued. Each signal is pending at most once.
- `mmap` refuses flags that it does not know; Linux ignores some of them.

**Before later milestones:**
- **M7, several CPUs:** the FP registers of a program that moves to another CPU, the TLB flush on every CPU, `NEED_RESCHED` and the softirq flags per CPU, the receive ring's memory order, and the [`vfork` gate](07-smp.md).
- **M7, its last parts (the user's choice):** clocks, Ctrl-Z, `readv`, `sendfile`, `lseek`, `mkdir`, `/dev/tty` and `/proc`.
- **Before real hardware:** a demand-zero page that a program executes needs an I-cache flush. QEMU has no caches, so no test sees this.
- **A security milestone:** users and permissions, random load addresses, and a real random source for `AT_RANDOM`.

**Small issues that we did not fix (minors):**
- Signals:
  - A `SIGCHLD` that is both ignored and blocked stays pending; Linux sends nothing.
  - `sigtest` step 1 probably kills its child before the child's first instruction.
  - The sleeper experiment was the narrowest catch: `sigtest` step 21 sleeps for 5 s, and an entry that is left behind goes away by itself after that. On a much slower machine the leak test could miss it. A longer sleep fixes this; do it before M7's load tests.
- Terminal:
  - `TCSETSF` empties the line discipline, but not the receive ring.
  - A 0 byte that is the last unread one is lost when raw mode changes to line mode. Linux does the same.
  - No test moves a group of another session to the front (`-EPERM`).
  - `disassociate_ctty` also sends `SIGCONT` to the front group. Linux sends it only to the session's leader.
  - `ttytest` step 10 allows 100 ms for a sleep of 30 ms, which a very busy PC could exceed.
- Tools:
  - `fetch-busybox` fails if `CARGO_TARGET_DIR` is on another file system.
  - `run_script` can report a last step as stuck if its text came just before QEMU ended.
  - No host test compares `fstest`'s list of `/` with the busybox archive.
- **Not done:** the plan's try by hand (`cargo xtask run --busybox`, Task 22 step 5). The scenario types the same kind of commands.
