# 07: What M6 left over

**Linux reference:** v7.3 (`c03c1a14507d`), in `reference/linux`

**Scope:** the last work of M7. Four groups: clocks; small file calls (`lseek`, `readv`, `sendfile`, `mkdir`); "stop" with Ctrl-Z and `SIGCONT`, and `/dev/tty`; `/proc`. The CPU work is in [07-smp.md](07-smp.md). M7 is closed after these.

**How this was found out:** by reading Linux, our code at `02c119e`, and the source of busybox 1.38.0 and musl 1.2.5. Nothing was run. Alpine's package has the same busybox version, but we do not know which musl version is in it. So each statement here about what busybox does needs a test on the PC.

## What busybox does without each part

| Missing | What happens today |
|---|---|
| `clock_gettime`, `gettimeofday` | musl tries the first, then the second. If both fail, it still reports success for the time of day, **with a time that nobody has set**. So `date` prints a random date and no error |
| `readv` | musl's `fread` uses it for more than one byte, and has no other way. Such a program reads nothing |
| `lseek` | `fseek` and `rewinddir` fail |
| `sendfile` | Nothing breaks. busybox tries it once, then reads and writes. It is only faster |
| `mkdir`, `rmdir` | They fail. `mkdir -p` and `cp -r` also ask for `umask`, and `cp -r` for `chmod` |
| Stop | Ctrl-Z does nothing |
| `/dev/tty` | The shell uses its own input in its place. `more` prints everything without a pause, as `cat` does |
| `/proc` | `ps`, `top`, `free` and `pidof` do not work |
| `sysinfo` | `free` and `uptime` do not look at its result. They print whatever was in memory |

## Files read

**Clocks**
- `kernel/time/posix-timers.c:187-262`, `:1123-1142`, `:1383-1407`, `:1524-1554`: the calls, and the table of clocks
- `kernel/time/timekeeping.c:480`, `:971`, `:1135`, `:2013-2049`: how the time is computed, and its start at boot
- `drivers/rtc/class.c:58-89`, `drivers/rtc/rtc-pl031.c:28-44`, `:245-249`: the clock chip gives the first time
- `kernel/time/hrtimer.c:2408-2518`: `nanosleep`, and how it goes on after an interruption

**File calls**
- `fs/read_write.c:104-188`, `:387-412`, `:991-1090`, `:1303-1433`; `fs/splice.c:1025-1117`: `lseek`, `readv`, `sendfile`
- `fs/namei.c:3678-3743`, `:5061-5108`, `:5380-5589`, `:5739`; `fs/libfs.c:766-821`: `mkdir`, `rmdir`
- `kernel/sys.c:1960`, `:2934-3007`: `umask`, `sysinfo`

**Stop**
- `include/linux/signal.h:392-436`: the rules in words, and the four stop signals
- `kernel/signal.c:877-942`, `:2356-2412`, `:2627-2728`, `:2876-3073`: sending, telling the parent, stopping
- `kernel/exit.c:351-430`, `:1340-1453`: orphaned groups, and `wait4` for a stopped child
- `drivers/tty/tty_jobctrl.c:33-67`, `drivers/tty/n_tty.c:2090-2101`, `drivers/tty/tty_io.c:1842-1865`: programs in the background, `/dev/tty`

**`/proc`**
- `fs/proc/root.c:377-452`, `fs/proc/base.c:246-406`, `:726-773`, `:3474-3596`: the directory of processes
- `fs/proc/array.c:127-141`, `:466-669`: the line in `/proc/PID/stat`
- `fs/proc/stat.c:47-156`, `meminfo.c:34-110`, `loadavg.c:14-27`; `fs/seq_file.c:172-298`, `:557-590`
- `kernel/sched/cputime.c:688-809`, `kernel/sched/loadavg.c:12-78`: user time, system time, load

## How Linux does it

### Clocks

1. At boot `timekeeping_init()` (`timekeeping.c:2049`) sets the time. A machine without an early clock starts at 1970. Later `rtc_hctosys()` (`class.c:58`) reads the clock chip and sets the real time.
2. `clock_gettime()` (`posix-timers.c:1142`) finds the clock in a table (`:1524`). An unknown clock is `-EINVAL`.
3. `ktime_get_real_ts64()` (`timekeeping.c:971`) takes the seconds at the last tick and adds what the counter has done since then. Monotonic time adds one more offset (`:1135`).
4. These are several numbers, and the tick changes them together. So a reader checks a sequence number before and after, and tries again if it changed.

Most programs never enter the kernel for this. The vDSO, a small library that the kernel maps into each program, reads the counter in user mode (`lib/vdso/gettimeofday.c:170`).

### Small file calls

- **`lseek`** (`read_write.c:412`): a pipe or a terminal gives `-ESPIPE` (`:389`). A position past the end is allowed. `/dev/null` always answers 0 (`drivers/char/mem.c:564`).
- **`readv`** is `read` with several buffers. It stops at the first short piece.
- **`sendfile`** (`read_write.c:1303`) needs an input that can seek (`splice.c:1038`). If the output takes less than was read, the input's position moves only by what was written (`:1113-1114`). With an `offset` argument the file's own position does not move (`read_write.c:1386-1389`).
- **`mkdir`** (`namei.c:5460`): a name that exists gives `-EEXIST`. The mode loses the bits of `umask`. The parent gets one more link (`fs/ramfs/inode.c:126`), because of the child's `..`.
- **`rmdir`** is `unlinkat` with `AT_REMOVEDIR` (`namei.c:5739`). A directory with entries gives `-ENOTEMPTY` (`libfs.c:816`). `.` gives `-EINVAL`, `..` gives `-ENOTEMPTY`, the root `-EBUSY` (`namei.c:5532`).
- **A removed directory can still be in use**, as somebody's working directory. Linux marks it dead (`S_DEAD`, `:5519`). Nothing can be created in it after that (`-ENOENT`).

### Stop and continue

1. Ctrl-Z sends `SIGTSTP` to the front group. The other stop signals are `SIGSTOP`, `SIGTTIN` and `SIGTTOU` (`signal.h:422`).
2. **Sending already does work** (`prepare_signal`, `signal.c:877`). A stop signal removes a waiting `SIGCONT`. `SIGCONT` removes all waiting stop signals and wakes a stopped program. This happens even if the program blocks or ignores `SIGCONT`.
3. The program takes the signal on its way back to user mode (`get_signal`, `:2876`). With the default action it stops: `do_signal_stop()` (`:2627`) sets the state while it holds the signal lock, tells the parent, and calls `schedule()`.
4. **The parent** gets `SIGCHLD`, unless it asked not to (`:2356`). Its `wait4` wakes in any case. With `WUNTRACED` it reports a stop once (status `sig << 8 | 0x7f`), and with `WCONTINUED` a continue (`0xffff`).
5. `SIGKILL` also wakes a stopped program (`:727`).

**An orphaned group** has no parent in the same session that could continue it. Only `SIGSTOP` can stop it; the other three do nothing (`:3041-3073`). A child of PID 1 counts as orphaned (`exit.c:367`). If a group becomes orphaned while a member is stopped, it gets `SIGHUP` and `SIGCONT` (`:407-430`). Without this rule, programs could stay stopped forever.

**A program in the background** that reads the terminal gets `SIGTTIN`. If it blocks or ignores the signal, or its group is orphaned, the read gives `-EIO` (`tty_jobctrl.c:33`). `/dev/console` is an exception: there Linux does not check (`n_tty.c:2096`).

**`nanosleep` must go on after a stop.** Linux stores the end time in the task. The return path then calls `restart_syscall` in place of `nanosleep` (`arch/arm64/kernel/signal.c:1694-1696`). If a handler runs, the result is `-EINTR`, as today.

### `/proc`

1. Nothing in `/proc` is stored. A lookup of the name `17` searches for the process 17 (`base.c:3474`). A listing walks through the PIDs (`:3557`).
2. A read makes the text. `seq_file` puts it into a kernel buffer and copies pieces of it to the program (`seq_file.c:172`).
3. `/proc/PID/stat` is one line with 52 fields (`array.c:466`). The name is in brackets and can hold anything, a `)` too. So readers look for the last `)`.
4. `/proc/PID/cmdline` is read from the memory of that process (`base.c:283`). So a process can change what others see.
5. **User and system time:** each tick looks at what it interrupted, and adds one tick there (`cputime.c:688`). The scheduler's exact total then corrects both, so the sum is right (`:739`).

## Key data structures

- `struct timekeeper` (`include/linux/timekeeper_internal.h`): the time at the last tick, and the offsets. One for the system.
- `struct iov_iter` (`include/linux/uio.h:43`): where the bytes of a read or write go. It can be user memory, several pieces, or kernel memory. One read function serves `read`, `readv`, `sendfile` and `/proc`.
- `restart_block`, in each task: which call goes on, and until when.
- `SIGNAL_STOP_STOPPED` and the `SIGNAL_CLD_*` bits, in each process: is it stopped, and what must the parent still hear.
- `struct seq_file` (`fs/seq_file.c`): the text of one open `/proc` file. It belongs to the open file.

## Engineering techniques worth stealing

- **The position in a `/proc` listing is the PID itself** (`base.c:3587`). A process that starts or ends during the listing does not move the others.
- **One read function for all targets** (`iov_iter`).
- **Exact total, sampled parts** (`cputime.c:739`): a program that always sleeps just before the tick can hide its split, but not its total.
- **Clear the whole struct before filling it** (`do_sysinfo`, `sys.c:2940`). Otherwise the gaps show old kernel memory.
- **No kernel address in `/proc`** (`array.c:629-636`): a field that once held one shows only 0 or 1 now.

## Our Rust design and why it differs

| Linux | Ours | Reason |
|---|---|---|
| Several time values and a sequence number | Time = counter × 1e9 / rate, plus **one** 64-bit offset to the time of day | One atomic word cannot be half old and half new. No tick is needed |
| vDSO | A system call | Simple. A vDSO can come later: programs may read the counter already |
| `iov_iter` | `FileOps::read` and `write` get a small enum: user memory or kernel memory | `sendfile` and `/proc` need kernel memory, and `readv` needs a loop. The `unsafe` copy stays in `foundation` |
| `sendfile` through a hidden pipe | A loop with one page of kernel memory | Same results, less code |
| `S_DEAD` | A `dead` flag under the lock of the directory's children | The check and the insert are then one step |
| Stop for all threads of a process, with a count | One new state, `TaskState::Stopped` | Our processes have one thread |
| Drop the signal lock, look at the group, take the lock again, and notice a `SIGCONT` in between | Take the process tree's lock first, then the signal lock, and decide under both | There is no gap to handle. A stop is rare, so the wider lock costs little |
| `restart_block` with a function pointer | An enum: nothing, or `nanosleep` until this time | No other call needs it yet |
| `/proc/PID/cmdline` from the process's memory | A copy that `exec` keeps in the task, at most one page | Nobody can change it, and no read touches another address space |
| `mount -t proc` and a mount table | See question 4 | We have no mounts |

**What already fits:**
- `wake_up_process` wakes only an `Interruptible` task. So a pipe or a timer cannot wake a stopped one by mistake. `SIGCONT` and `SIGKILL` need their own wake-up.
- A program stops on its way back to user mode. There it holds no lock.
- `ProcessTree` in `klib` knows each parent, group and session. So the rule for orphaned groups can be a pure function with host tests.
- `UserPageTable::mapped_pages` gives the memory of a process. The interrupt path knows whether it came from user mode; the tick only has to be told.

**What must change:**
- `SigAction::ignores` treats a stop as "does nothing" (M6, Decision 8).
- `sys_nanosleep` gives `-EINTR` for every signal. After Ctrl-Z and `fg` a `sleep 10` would end too early.
- `exec` keeps neither the arguments nor the path. `Task` has no start time and no user and system time.
- The idle time of each CPU is not counted. `top` needs it.
- The limits for `/tmp` count files, but not directories. `mkdir` in a loop could take all memory.
- `namei.rs` does not tell `.`, `..` and `/` apart, and `rmdir` must.
- The scenarios allow the unknown calls `sendfile`, `clock_gettime` and `gettimeofday`. These three names must go. `socket` stays.

**Security, for the long-term objective:**
- `/proc` shows every process to everybody, and command lines sometimes hold passwords. Linux can hide them (`hidepid`, `base.c:726`), but shows them by default. Today all our programs are user 0. So we put the question "may this program see that process?" into one function now. It says yes until users exist. Then hiding should be the default.
- `/proc` is read-only, with no kernel addresses and no `mem` file.
- An open `/proc/17/stat` belongs to that process, not to the number. If 17 ends and the number is used again, a read gives `-ESRCH`.

**How we can test it:**
- `klib`, on the host: calendar and offset arithmetic, `lseek` positions, the signal rules, the orphan rule, the text of each `/proc` file, the load average.
- Our own programs in QEMU: `SIGCONT` that comes just before a stop; `SIGKILL` for a stopped program; `wait4` with each option; a removed working directory; the time never goes back, on four CPUs.
- busybox: `date`, `mkdir -p`, `ps`, `top -b -n 1`, `free`, `uptime`, and Ctrl-Z with `jobs`, `bg` and `fg`.
- **Ctrl-Z needs no new boot setup.** The first shell is PID 1, so its jobs are orphaned and Ctrl-Z must do nothing there. In the scenario `busybox-ctrl-c` we type `sh` first. The jobs of this second shell have a parent in the same session, so they can stop. This follows from the source; it is not tested.

## Open questions

The user answered on 2026-12-27: option A for all five questions, with eight requirements for the plan (see the end of this note).

1. **Where does the time of day come from?**
   - **A (recommended):** read the clock chip (PL031) once at boot. QEMU's device tree has it. Without a chip, start at 1970 and say so in the boot log.
   - B: always start at 1970. Less code, but every date is wrong.
   - C: A, and programs can also set the time (`date -s`). There are no users yet, so every program could change it.
   - **Answer (user, 2026-12-27): A.** Who may set the time is decided in M11, with users and permissions.

2. **How much of "stop" do we build?**
   - **A (recommended):** all of it for one thread per process: the state, `SIGCONT`, `wait4` with `WUNTRACED` and `WCONTINUED`, orphaned groups, `SIGTTIN` and `SIGTTOU`, `/dev/tty`, and a `nanosleep` that goes on.
   - B: only Ctrl-Z, `fg` and `bg`. Less work, but without the orphan rule a program can stay stopped forever.
   - **Answer (user, 2026-12-27): A.**

3. **A program in the background reads `/dev/console`. What happens?** It is our only terminal. Today the read gives `-EIO`.
   - **A (recommended):** it gets `SIGTTIN` and stops, as on every other terminal. This differs from Linux for this one device.
   - B: as Linux: it may read. Then `cat &` takes keys away from the shell.
   - C: as Linux, and a second name for the terminal, `/dev/ttyAMA0`, where the shell runs. This is how a real system does it, but it needs a program that starts the shell there.
   - **Answer (user, 2026-12-27): A.** Look at C again when Oakar has a proper init system.

4. **How much of `/proc`, and how does it get there?**
   - **A (recommended):** what `ps`, `top` and `free` need: `PID/stat`, `PID/cmdline`, `stat`, `meminfo` and `loadavg`. Read-only. The kernel puts it at `/proc` during the boot.
   - B: A, and `self`, `PID/exe` and `mounts`. The first two are symbolic links, which our file system does not have yet.
   - C: A, but a program must call `mount`. This is the Linux way, but it needs a mount table for one entry.
   - **Answer (user, 2026-12-27): A.** All checks of who may see a process are in one place.

5. **Which neighbours come along?**
   - **A (recommended):** the small ones that the programs above ask for: `rmdir`, `umask`, `sysinfo`, `clock_getres` and `clock_nanosleep`. Not `rename` (so `mv` still fails), `chmod` (so `cp -r` copies, but complains), symbolic links and file times. They fit better with the first real file system.
   - B: A, and `rename`. It must lock two directories, and must not move a directory into itself.
   - C: only the calls on the list, and `rmdir`. Then `free` and `uptime` print random numbers, and `cp -r` makes directories with the wrong rights.
   - **Answer (user, 2026-12-27): A.** `rename` and `chmod` wait for M10, storage.

## Requirements for the plan (user, 2026-12-27)

1. **Clock:** a test shows that monotonic time never goes back, also when a program moves between four CPUs.
2. **Terminal:** a read that wakes up checks again whether its group is in front. Today `ConsoleFile::read` checks only once, before it sleeps (`tty_io.rs:172`), and so does Linux (`n_tty.c:2200`; the comment at `:2094` says that the check after a sleep is not done yet). If the shell moves another group to the front in the meantime, the old reader still takes the next line. So we are stricter than Linux here.
3. **`/proc`:** one function decides who may see a process. An open file belongs to its process, so a PID that is used again never shows another one. No kernel address appears in any file.
4. **`/tmp`:** the number of directories has a limit, so `mkdir` in a loop cannot take all memory.
5. **Sleep:** the end time stays the same across stop and continue. A stop makes a sleep neither shorter nor longer, unless it lasts past the end time.
6. **`/dev/console`:** the difference from Linux (question 3) is written down, in the code and in "What really happened".
7. **busybox:** its programs are tested on the Windows PC with one CPU and with four, before M7 is closed. Until then, what this note says about busybox is not verified.
8. **Not now:** `rename` and `chmod` come in M10.

The [Grand Plan](../OAKAR-OS-GRAND-PLAN.md) lists a minimal `/proc` under M14. M7 now builds its first part.

## What really happened (built and tested 2026-12-27 to 2026-12-28)

**M7 is done.** The code is in three parts of [the plan](../superpowers/plans/2026-12-27-m7-leftovers.md). The last commit that the test PC ran is `9a43161`: all **37 scenarios** pass, with 476 tests in `klib` and 60 in `xtask`. A full run takes about 19 minutes; the CPU parts of M7 had 34 scenarios and took 9.

- **Full runs:** three in a row on `4be75ee`, and one on `9a43161`. Between the two only tests and documents changed, not the kernel.
- **Repeats on `9a43161`, 125 of 125 good:** `busybox-ctrl-c` and `busybox-ctrl-c-smp` 30 times each, `boot` 20, `boot-smp`, `tty-smp`, `tty-race` and `busybox-smp` 10, `load` 5. `busybox` ran 10 times on `4be75ee`.
- **Experiments:** all 13 [patches](../superpowers/experiments/2026-12-27-m7-leftovers/README.md) were noticed by the test beside them (on `c97d241`). Patch 03 did not compile at first and was corrected.
- **Kernel stack:** at least 35,272 of 65,536 bytes are left, with 1 CPU and with 4. That is 560 less than in the CPU parts.

**What the reviews found.** A fresh Opus reviewer read each part, before the PC compiled it. They found nothing Critical. One finding was about the kernel itself: `getcwd` had no length limit, so a program could choose how much the kernel allocates, and a failed allocation is a panic. Now a path has at most 4,096 bytes. The others were tests that could fail with a right kernel, and a loop that clippy refuses.

**What the PC found: mistakes in tests, none in the kernel.**
1. Two functions in `smptest` had the same name, so it did not compile.
2. `fstest` made an unknown system call on purpose, and the busybox scenarios took it for one of busybox.
3. `boot` needed 117 of its 120 seconds. One step of `proctest` read all of `/proc` too often. It has fewer rounds now, and the limits are about twice the measured time.
4. `sigtest` step 23: the child could end before its parent asked whether it goes on. Then `wait4` reports only the end, as in Linux (`kernel/exit.c:1509-1564`).
5. `busybox-ctrl-c` hung sometimes: once after Ctrl-Z (`4be75ee`), and in 2 of 11 runs after Ctrl-\ (`942862c`). See below.
6. `sigtest` step 13 failed once.

**The hangs of `busybox-ctrl-c`.** Reading our code gave no cause for the second one. So a patch that changes nothing and only watches (15) ran, and its first run hung. It showed that the key had reached the right program, and that this program ignored `SIGQUIT`. It was still busybox's shell, which ignores this signal until just before it starts a program. Linux drops an ignored signal, too. So the script was wrong: it typed the key too early. **What we learned:** a patch that prints the state at the moment of a hang says more than many repeats.

**Not proven:**
- **The first hang, after Ctrl-Z.** From the source: busybox starts a program with `vfork`, and a child that stops before its exec keeps its parent waiting, in Linux too. This fits, but no run has shown it. The script has no `vfork` at that place any more.
- **Step 13 of `sigtest`.** If Windows stops QEMU for more than 20 ms, the signal comes before the call that it should interrupt. The test now waits until `/proc` says that the other process sleeps. After that, 20 runs of `boot` were good, and each runs `sigtest` many times. If the step fails again, look for a kernel bug first.

**What this note said about busybox** (requirement 7), with one CPU and with four:

| Statement | Result |
|---|---|
| `date`, `mkdir -p`, `rmdir`, `umask`, `ps`, `top`, `free` and `uptime` need the new calls and `/proc`, and nothing else | Right. They work |
| `socket` stays the only unknown call | Right, but `uptime` asks for it too, not only `poweroff` |
| The jobs of the first shell are orphaned, so Ctrl-Z does nothing there; in a second shell it works | Right, with `jobs`, `bg` and `fg` |
| A background program that reads the terminal stops | Right: `cat &` gives `Stopped (tty input)` |
| What `date`, `free` and `uptime` print **without** the calls; `more` and `/dev/tty`; `fseek`; `cp -r` | Not tested with busybox |

`ps` shows the time 0:00 for every program, because none runs long enough. That the kernel counts the time correctly is shown by `timetest` and `proctest`.

**Where we changed this note's design:** `readv` is one read with a list of pieces, not a loop (the plan's Decision 1). With a loop, a pipe that holds exactly the first piece would make the second read wait, although there are bytes to return.

**Where we differ from Linux on purpose:**
- **`/dev/console`** (requirement 6) is a terminal like any other for us: a program in the background that reads it gets `SIGTTIN` and stops. Linux lets everybody read it (`drivers/tty/n_tty.c:2096`). Look at this again when Oakar has an init system that gives the shell its own terminal.
- **A read of the terminal** checks after each sleep whether its group is in front, in one step with taking the line (requirement 2). Linux checks only before the first sleep.
- **The position in `sendfile`:** we copy at most 4 KiB in one step, and move the position in the same step, under the locks of both files. So two programs that share an open file never copy a byte twice. Linux writes the new position only at the end of the whole call (`fs/read_write.c:1380-1389`). In both, the position moves by what was written. While our `sendfile` waits for a full pipe, it holds no lock.
- `sendfile` with a count above `i64::MAX` is cut, where Linux gives `-EINVAL`. From `/dev/null` it gives `-EINVAL`.
- The sender of `SIGCONT` reports the continue, not the program that goes on.
- No sleep on clock 2 (the CPU time of the process).
- `/proc/PID/stat` shows no address at all, and `cmdline` is a copy from the exec, at most 4,096 bytes.
- `tcsetattr` and `tcsetpgrp` look at the address first and at the front group second.

**Small issues that we did not fix (minors):**
- Patches 01 and 06 apply only with fuzz, and patch 09 leaves an unused import.
- With one CPU, `proctest` step 4 has 50 rounds and not 200. A rare race there would show later.
- clippy does not see the code behind the test features.
- A few long or badly wrapped comment lines (`fstest.rs`, `fork.rs`, `ramfs.rs`).

**For later milestones:**
- **M10 (storage):** `rename` and `chmod`. Until then `mv` fails.
- **M11 (users):** who may set the time. `may_see` in `kernel/src/fs/proc/mod.rs` decides who may see a process. It says yes to everybody today; with users, hiding should be the default.
- **M14 (sessions):** its minimal `/proc` has its first part now.
