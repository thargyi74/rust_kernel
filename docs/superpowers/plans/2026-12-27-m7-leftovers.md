# M7 — What M6 Left Over: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** busybox's `date`, `mkdir -p`, `ps`, `top`, `free`, `uptime` and Ctrl-Z with `jobs`, `bg` and `fg` work on one CPU and on four. Then M7 is closed.

**Architecture:**
- `klib` holds the rules as pure, host-tested functions: clocks and dates, `lseek`, stop and continue, orphaned groups, the text of each `/proc` file.
- `foundation` gets the clock chip (PL031), "where do the bytes go" (`Dest`, `Source`), and tells the tick what it interrupted. No new kind of `unsafe`.
- `kernel` gets the system calls, `TaskState::Stopped`, the time that each task used, and a `/proc` tree that is computed on each access.

**Tech Stack:** as M7's CPU plan: Rust `stable` (tested with 1.101.0), `core` + `alloc`, `aarch64-unknown-none-softfloat`, QEMU `virt` (10.2.1 on the test PC), `cortex-a72`, 512 MiB.

**Spec:** [the study note](../../study/07-leftovers.md) with the user's five answers (option A for all) and eight requirements. Executors read both.

**The long-term objective** (`CLAUDE.md`) here:
- **Prevent known attacks.** `/proc` shows no kernel address, and an open file never shows another process. `mkdir` in a loop cannot take all memory.
- **Limit the damage.** One function decides who may see a process. It says yes today; M11 can change it in one place.
- **Stay fast.** The time comes from the counter and one atomic word, without a lock.

## Where each requirement is met

| Requirement of the user | Task | Shown by |
|---|---|---|
| 1. Time never goes back, on four CPUs | 1 | `timetest` steps 3 and 4, in `boot` and `boot-smp`; patch 01 |
| 2. A read that wakes up checks the front group again | 7 | `ttytest` steps 13 and 17, scenario `tty-race`; patches 10 and 11 |
| 3. `/proc`: one function, an open file belongs to its process, no kernel address | 9, 10 | `proctest`, scenario `proc-hidden`, host test `a_reused_pid_is_another_process`; patches 12 and 13 |
| 4. A limit for directories | 3 | `fstest` step 31; patch 05 |
| 5. A sleep keeps its end time | 6 | `timetest` steps 6 and 7; patch 09 |
| 6. The difference of `/dev/console` is written down | 7, closing | comment at `ConsoleFile::read`; "What really happened" |
| 7. busybox on one CPU and on four | 1, 3, 7, 11 | `busybox`, `busybox-smp`, `busybox-ctrl-c`, `busybox-ctrl-c-smp` |
| 8. No `rename` and `chmod` | — | not in this plan |

## Decisions

**Made by the user**
- 2026-12-27: the five answers and the eight requirements in the study note.
- 2026-12-27, review of this plan: all 14 decisions below are accepted, with ten corrections (next table). The three parts stay. Sonnet builds Parts 1 and 3, Opus builds Part 2 and does every review.
- 2026-12-27: **all builds and tests run on the Windows PC only. No SSH. Nothing is pushed without the user's explicit yes.** So the PC gets a local snapshot as a zip file.
- Everything in the earlier plans' Decisions still holds, except M6's Decision 8 (stops are ignored), which ends here.

| Correction from the review | Task | Shown by |
|---|---|---|
| 1. `sendfile`: a race-free rule for positions | 2 | `smptest` steps 10 and 11, `fstest` step 29; patches 03 and 04 |
| 2. `readv`: a later buffer faults | 2 | `fstest` step 29, `pipetest` step 14 |
| 3. `fstest` step 15: `AT_REMOVEDIR` on a file | 3 | the changed line |
| 4. `sendfile` and `PIPE_BUF` | 2 | `pipetest` step 15 |
| 5. CPU-time tests under load | 1, 10 | `timetest` step 2, `proctest` step 3 |
| 6. Terminal: group, front and input under one rule | 7 | `ttytest` step 17, scenario `tty-race`; patch 10 |
| 7. Inherited `SIGTTOU` settings | 7 | `ttytest` step 12 checks them first |
| 8. `proc-hidden` against the leak self-test | 10 | `proc-hidden` runs the leak self-test and passes it |
| 9. Permission taken away from an open `/proc` file | 10 | scenario `proc-hidden`; patch 13 |
| 10. Counting fields and reserved bytes | 8, 9, 10 | host tests, `proctest` steps 1 and 3 |

**Proposed by Claude, accepted by the user on 2026-12-27**
1. **`readv` is one read with a list of pieces, not a loop.** This changes one row of the note's design table. With a loop, a pipe that holds exactly the first piece makes the second read wait, although there are bytes to return. musl's `fread` uses two pieces, so such a program would hang. So `Dest` gets a third form, `Pieces`.
2. **Clocks 0 to 7 can be read** (real, monotonic, the two CPU-time clocks, raw, the two coarse ones, boot time). Clocks 8, 9 and 11, negative numbers and all others give `-EINVAL`. A coarse clock gives the exact time. Only 0, 1 and 7 can be slept on; 2 to 6 give `-EOPNOTSUPP` (Linux can also sleep on clock 2).
3. **Scenarios start at a fixed date.** QEMU gets `-rtc base=2026-01-02T03:04:05`, so a test knows the right date. `cargo xtask run` keeps the real time.
4. **At most 64 directories below `/tmp`.** A removed directory counts until nobody uses it. The next `mkdir` gives `-ENOSPC`.
5. **A new process starts with umask `022`,** as in Linux. So a new file in `/tmp` is `0644`, not `0666`.
6. **Stop signals, `SIGCONT` and `SIGKILL` are sent only with `TASKLIST` held.** All senders do so today. It becomes a rule, because the stop is decided under the same lock: a `SIGCONT` comes either before or after a stop, never in the middle.
7. **The sender of `SIGCONT` reports the continue,** not the continued program as in Linux. A parent that calls `wait4` right after `kill` gets a definite answer.
8. **If the front group changes, sleeping readers are not woken.** They check when the next key wakes them. The caller's group, the front group and the taking of the line are looked at under `TASKLIST` and `TTY` together, so no `setpgid` or `tcsetpgrp` can come in between.
9. **`TOSTOP` works** (`stty tostop`): then a write from the background also stops the program. Off by default, as in Linux.
10. **A `/proc` value that we do not count:** a field in `PID/stat` is 0, and a line in `stat` or `meminfo` is left out. This covers page faults, the children's times and the interrupt counts.
11. **`PID/stat` shows no address at all.** Linux shows the user addresses (stack, code) to those who may debug the process. We print 0 for everybody.
12. **A test build says "no".** In the scenario `proc-hidden` the one function hides PID 1 from a program whose umask is `0707`. No other program sets that, so the leak self-test sees PID 1 as usual. And a program can switch its own view while it has files open. PID 1 must disappear from the listing, from lookups and from open files, also when the text exists already.
13. **Two new programs,** `timetest` and `proctest`. Tests for stopping go into `sigtest` and `ttytest`, for files into `fstest`, `pipetest` and `smptest`.
14. **Seven new names for busybox:** `date`, `free`, `mkdir`, `ps`, `rmdir`, `top`, `uptime`. Not `pidof` (it also reads the link `PID/exe`), `cp` and `more`.

## Execution in 3 parts

Each part runs Native (superpowers:executing-plans) in its **own fresh session** on the Mac.

| Part | Tasks | Built by | Done when the PC shows |
|---|---|---|---|
| 1 | 1–3: clocks; `readv`, `lseek`, `sendfile`; directories | Sonnet | 35 scenarios pass (new: `no-rtc`); `date` is right in `busybox` |
| 2 | 4–7: stop and continue; sleeps that go on; the terminal | Opus | 36 scenarios (new: `tty-race`); Ctrl-Z, `jobs`, `bg`, `fg` in both `busybox-ctrl-c` scenarios |
| 3 | 8–11: time used, load, `/proc`, busybox; then close M7 | Sonnet | 37 scenarios (new: `proc-hidden`), three full runs in a row |

**Rules for every part.** These override executing-plans where they differ.
- **Machines.** The Mac is for reading, writing and commits. Never run `cargo` or QEMU there. The PC only tests; never edit source there.
- **Nothing is pushed** without the user's explicit yes for that push, and SSH is not used. The PC gets a snapshot of one local commit as a zip file, so the user's other local changes are never in it:

```sh
mkdir -p "$HOME/oakar-snapshots" &&
  git archive --format=zip --prefix=oakar/ -o "$HOME/oakar-snapshots/oakar-source-<commit>.zip" <commit>
```

- **The user copies the file** to `C:\Oakar\oakar-source.zip` on the PC. There it is unpacked into a fresh directory (`README.md`, "Get the source"). A Claude session on the PC runs the commands and reports, as in M7, or the user runs them.
- **On the PC, in that new directory:** `. "$HOME/.cargo/env"`, `set -o pipefail`, `cargo xtask fetch-busybox --file <the kept package>` (`README.md`, "Busybox"), then the commands with `tee` into a log. Write down the commit, the versions, the exit code and the result.
- **Never write the PC's address or user name into the repository;** it is public.
- **One PC round for each part, at its end,** because every round needs a copy by hand. Each task is written, read through again and committed; its steps "Test on the PC" and "Patches" stay open until the round. The round begins with `cargo test`, then runs the tasks' scenarios in the order of the tasks, then `cargo xtask test` (exit code 0 and `xtask: all checks passed`), then the patches. Each fix gives a new commit and a new zip file.
- **The next part does not start before the round has passed.** Until then every result is "not compiled, not tested", and Status says so.
- **If the PC is not available,** write down the open checks and stop.
- **Commit each task** with its `docs/`. Leave the user's other local changes out of the commit.
- **The part's review:** one fresh reviewer, `model: "opus"`, for the part's commits, then one fix pass, then the PC round. Only then ask the user whether to push.
- **Patches** break the kernel on purpose. They are in the snapshot already. On the PC, unpack the zip file once more into a throwaway directory for each patch, and run `patch -p1` there. Never patch the repository, and change nothing else on the PC. The 13 patches in this plan are approved together with it; any other one needs the user's yes. A build error or another failure than the expected one does not count.
- **A failure on several CPUs is never repeated away.** Find the cause (superpowers:systematic-debugging).
- **The record** is `.superpowers/sdd/2026-12-27-m7-leftovers/progress.md` (git-ignored; keep it until Part 3's review).
- **Stop after the part.** Finish with the rulings, the deferred minors and the text that starts the next part.

**Start text:**

```
Run Part 1 of docs/superpowers/plans/2026-12-27-m7-leftovers.md (Tasks 1–3), following its "Execution in 3 parts" section. Write and review it on the Mac, then make the zip snapshot for the PC round. No SSH. Do not push.
```

## Cost estimate

A guess, scaled from the M7 plan's own guesses; nobody recorded real counts since M1 (about 22M cached re-reads, 0.30M new input, 0.15M output).

| Part | Cached re-reads | New input | Output | Why |
|---|---|---|---|---|
| 1 | 12–18M | 0.28M | 0.13M | Many small changes in the file code; `sendfile` is delicate |
| 2 | 16–24M | 0.32M | 0.16M | Delicate: signals, wake-ups and the terminal together |
| 3 | 12–20M | 0.30M | 0.15M | Much new code, but simple rules |
| **Total** | **40–62M** | **0.90M** | **0.44M** | |

## Global Constraints

Every Global Constraint of the earlier plans still applies.

- **System-call numbers** (`scripts/syscall.tbl`): `mkdirat` 34, `lseek` 62, `readv` 65, `sendfile` 71, `clock_gettime` 113, `clock_getres` 114, `clock_nanosleep` 115, `restart_syscall` 128, `umask` 166, `gettimeofday` 169, `sysinfo` 179.
- **Errors to add to `errno.rs`:** `ESPIPE` 29, `ENOTEMPTY` 39, `EOPNOTSUPP` 95; `ERESTART_RESTARTBLOCK` 516 in `signal.rs`.
- **Other numbers:** `TIMER_ABSTIME` 1; `SEEK_SET/CUR/END/DATA/HOLE` 0 to 4; `AT_REMOVEDIR` 0x200; `WCONTINUED` 8; `CLD_STOPPED` 5, `CLD_CONTINUED` 6; `TOSTOP` 0x100; `/dev/tty` is 5:0.
- **Wait status:** stopped is `sig << 8 | 0x7f`, continued is `0xffff`.
- **Times in `/proc`** are in 1/100 s (`USER_HZ`), our tick is 1/250 s.
- **Locks.** `TASKLIST` → one run queue; `TASKLIST` → a task's own locks; `TASKLIST` → `TTY`; a `Mutex` before any spinlock. New: `Tty::pgrp` and `Tty::session` change only with `TASKLIST` and `TTY` held; two position locks in the order of the files' addresses, the same file once; no position lock is held while a call waits for a pipe; the children of a directory before those of its subdirectory. Drop an `Arc<Inode>` or `Arc<Task>` only after the guard.
- **Interrupt handlers** take no lock, allocate nothing and wake nobody. The tick only adds to atomic counters.
- **A new entry in the boot archive** (program or device) also changes: `user/Cargo.toml`, `USER_PROGRAMS` in `xtask/src/main.rs`, the tests in `xtask/src/initramfs.rs`, `ROOT_NAMES` and `BIN` in `fstest`, and the exact count in `xtask/src/scenarios.rs` (27 today).
- **`README.md`** lists the scenarios and follows each change.

## Review Focus

1. **`fread` from a pipe or the keyboard** whose bytes fill exactly the first piece. The call returns them and does not wait. → Task 2, `pipetest` step 14.
2. **A stop in the middle of a call.** A program that is stopped while it waits for a pipe goes on waiting after `SIGCONT`, loses no byte and sees no `-EINTR`. → Task 5, `sigtest` step 23.
3. **A shell inside a removed directory,** whose parent is gone too. `pwd`, `..` and new files give `-ENOENT`; it never looks like `/`. → Task 3, `fstest` step 30.
4. **Extreme numbers:** a position of `i64::MAX`, then a write; a sleep until `i64::MAX` seconds. An error or a long sleep, never a panic. → Task 2, `fstest` step 28, and Task 6, `timetest` step 5.
5. **Processes that end while `ps` lists them,** and a program whose name contains `) R 1 (`. No stuck or broken listing. → Tasks 9 and 10, a host test and `proctest` step 4; `loadtest` runs it beside busy lanes.

---

## File Structure

New and changed files only. `↔` names the Linux counterpart.

```
klib/src/time/clock.rs                  clock numbers, dates                   ↔ kernel/time/posix-timers.c, time/timeconv.c
klib/src/drivers/rtc/{mod,pl031}.rs     find the clock chip                    ↔ drivers/rtc/rtc-pl031.c
klib/src/fs/seek.rs                     the lseek rules                        ↔ fs/read_write.c
klib/src/drivers/tty/jobctrl.rs         the background rule                    ↔ drivers/tty/tty_jobctrl.c
klib/src/sched/{cputime,loadavg}.rs     user/system split, load average        ↔ kernel/sched/{cputime,loadavg}.c
klib/src/fs/proc.rs                     the text of each /proc file            ↔ fs/proc/{array,stat,meminfo,loadavg}.c
klib/src/uapi/sysinfo.rs                struct sysinfo                         ↔ include/uapi/linux/sysinfo.h
klib/src/{signal,process,syscall,initramfs}.rs, fs/path.rs, uapi/{errno,wait,unistd,…}.rs
foundation/src/rtc.rs, drivers/pl031.rs the clock chip                         ↔ drivers/rtc/rtc-pl031.c
foundation/src/{uaccess,irq}.rs, mm/mod.rs
kernel/src/time/timekeeping.rs          the time of day                        ↔ kernel/time/timekeeping.c
kernel/src/time/posix_timers.rs         clock_* and gettimeofday               ↔ kernel/time/{posix-timers,time}.c
kernel/src/kernel/sys.rs                umask, sysinfo                         ↔ kernel/sys.c
kernel/src/kernel/sched/{cputime,loadavg}.rs                                   ↔ the same names
kernel/src/fs/proc/{mod,files}.rs       the tree; collecting the values        ↔ fs/proc/{root,base,array}.c
kernel/src/fs/{file_table,read_write,ramfs,readdir,namei,dcache,char_dev,inode,exec,pipe}.rs
kernel/src/kernel/{signal,exit,fork,task,syscall}.rs, sched/{core,selftest}.rs
kernel/src/time/{hrtimer,timer,tick_common}.rs, drivers/tty/{tty_io,tty_ioctl,tty_jobctrl}.rs, init/{main,initramfs}.rs
user/src/bin/{timetest,proctest}.rs     new; and sys.rs, init, fstest, pipetest, smptest, sigtest, ttytest, loadtest
xtask/src/{main,busybox,initramfs,scenarios}.rs
docs/superpowers/experiments/2026-12-27-m7-leftovers/   the patches, with a README like M7's
```

---

## Part 1 — Clocks and small file calls

### Task 1: Clocks

**Files:**
- Create: `klib/src/time/clock.rs`, `klib/src/drivers/rtc/{mod.rs, pl031.rs}`, `foundation/src/rtc.rs`, `foundation/src/drivers/pl031.rs`, `kernel/src/time/{timekeeping.rs, posix_timers.rs}`, `user/src/bin/timetest.rs`
- Modify: `klib/src/{syscall.rs, uapi/*}`, `foundation/src/mm/mod.rs`, `kernel/src/{init/main.rs, kernel/syscall.rs}`, `user/src/{sys.rs, bin/init.rs, bin/fstest.rs}`, `xtask/src/{main.rs, busybox.rs, initramfs.rs, scenarios.rs}`, the `Cargo.toml` files for `test-no-rtc`

**Interfaces — Produces:**

```rust
// klib::time::clock
pub enum Clock { Realtime, Monotonic, ProcessCpu }
pub fn clock(id: i32) -> Result<Clock, i64>;            // Decision 2; clocks 2 and 3 are the same with one thread
pub fn sleep_clock(id: i32) -> Result<Clock, i64>;
pub fn resolution(id: i32) -> Result<i64, i64>;         // ns: 1, and 4_000_000 for the coarse clocks 5 and 6
pub fn split_ns(ns: u64) -> (i64, i64);                 // seconds, nanoseconds
pub struct DateTime { pub year: u32, pub month: u32, pub day: u32, pub hour: u32, pub minute: u32, pub second: u32 }
pub fn date_time(seconds: u64) -> DateTime;             // UTC; Display: "2026-01-02T03:04:05"
pub fn find_pl031(fdt: &Fdt<'_>) -> Option<u64>;        // klib::drivers::rtc::pl031: the base of the first "arm,pl031"
// foundation::rtc
pub fn probe(fdt: &BootFdt);                            // before paging_init, which maps the page as a device
pub fn read_time() -> Option<u32>;                      // RTC_DR at offset 0; None without a chip
// kernel::time::timekeeping
pub fn timekeeping_init();
pub fn ktime_get() -> u64;                              // ns, monotonic: sched_clock()
pub fn ktime_get_real() -> u64;                         // ns since 1970: ktime_get() + REALTIME_OFFSET
```

**Rules:**
- `REALTIME_OFFSET: AtomicU64` is written once, in `timekeeping_init`, right after `time_init`: the chip's seconds plus half a second (`class.c:58-89`) minus `ktime_get()`. Without a chip it stays 0.
- Boot log: `rust_kernel: setting system clock to 2026-01-02T03:04:05 UTC (1767323045)`, or `rust_kernel: no clock chip: the time of day starts at 1970-01-01T00:00:00 UTC`.
- `clock_gettime(id, tp)`; `clock_getres(id, tp)` with NULL `tp` only checks the clock; `gettimeofday(tv, tz)`: either may be NULL, and `tz` gets two zeros (8 bytes). A bad address is `-EFAULT`.
- The CPU-time clocks give `current_runtime_ns()`.

- [ ] **Step 1: Write the host tests**

```rust
#[test] fn dates() // 0 → 1970-01-01T00:00:00; 951_782_400 → 2000-02-29T00:00:00; 1_767_323_045 → 2026-01-02T03:04:05;
                   // 4_107_542_400 → 2100-03-01T00:00:00; u32::MAX → 2106-02-07T06:28:15
#[test] fn clock_numbers() // 0, 5 → Realtime; 1, 4, 6, 7 → Monotonic; 2, 3 → ProcessCpu; 8, 9, 10, 11, 12, -1, i32::MIN → -EINVAL
#[test] fn clocks_to_sleep_on() // 0, 1, 7 → Ok; 2..=6 → -EOPNOTSUPP; 8, -1 → -EINVAL
#[test] fn resolutions() // 1 → 1; 5, 6 → 4_000_000; 12 → -EINVAL
#[test] fn splits_ns() // 1_500_000_001 → (1, 500_000_001); u64::MAX does not panic
#[test] fn finds_the_chip_of_qemu() // testdata/qemu-virt-512m.dtb → Some(0x0901_0000); a tree without the node → None
```

- [ ] **Step 2: Write `timetest`.** It prints `timetest: <what> OK`, or `timetest: FAIL step N`, like the other programs.
  1. The real time is at least 1,767,323,045 s, `gettimeofday` differs from it by less than 1 s, and `time_since_boot = real - monotonic` is the same twice within 10 ms.
  2. Results and errors: the table of Decision 2 for each clock from -1 to 12; a bad pointer `-EFAULT`; `clock_getres` with NULL gives 0. The CPU-time clocks: the program spins until clock 2 has risen by 50 ms, however long that takes (the limit is `patience(5_000)`). Over that time clock 1 has risen by at least as much, less 1 ms. Over a `nanosleep` of 200 ms clock 2 rises by less than 100 ms. Nothing here expects a share of the CPU, so it also holds under load.
  3. **Moving:** 40,000 reads of clock 1, each at least as large as the one before. After every 100 the program moves to the next CPU (`sched_setaffinity`; on one CPU it stays).
  4. **Two CPUs:** two processes on CPUs 0 and 1 (or both on 0) pass their last time through two pipes, 2,000 rounds. A time read after a message is never smaller than the time in it.
- [ ] **Step 3: Implement.** `init` runs `timetest` after `smptest`; the archive has 28 entries. Leave `clock_gettime` and `gettimeofday` out of `BUSYBOX_UNKNOWN`. Add the seven names of Decision 14 to `APPLETS`.
- [ ] **Step 4: xtask.** `qemu_command` gets `rtc: Option<&str>`: scenarios pass Decision 3's date, `run` passes `None`. All `boot` scenarios must contain `setting system clock to 2026-01-02T03:0`. New scenario `no-rtc`: feature `test-no-rtc` (`probe` finds nothing), `cmdline: "rdinit=/pie"`, must contain the 1970 line and `reboot: Power down`. In `BUSYBOX_SCRIPT`: `date +%Y/%m/%d` answers `2026/01/02`.
- [ ] **Step 5: Test on the PC:** `cargo test`; scenarios `boot`, `boot-smp`, `no-rtc`, `busybox`, `busybox-smp`. Expected: all `ok`.
- [ ] **Step 6: Patch `01-clock-skew`:** `ktime_get` adds 1 ms × (7 − this CPU). `boot-smp` must fail with `timetest: FAIL step 3`; `boot` must pass.
- [ ] **Step 7: Commit** `feat: the time of day and clock_gettime`

### Task 2: `readv`, `lseek` and `sendfile`

**Files:**
- Create: `klib/src/fs/seek.rs`
- Modify: `foundation/src/uaccess.rs`, `kernel/src/fs/{file_table.rs, read_write.rs, inode.rs, ramfs.rs, readdir.rs, pipe.rs, char_dev.rs}`, `kernel/src/drivers/tty/tty_io.rs`, `kernel/src/mm/selftest.rs` (`uaccess_selftest`), `klib/src/syscall.rs`, `user/src/{sys.rs, bin/fstest.rs, bin/pipetest.rs, bin/smptest.rs}`, `xtask/src/scenarios.rs`

**Interfaces — Produces:**

```rust
// foundation::uaccess (safe: built from copy_to_user and copy_from_user)
pub enum Dest<'a> { User(UserPtr), Pieces(&'a [(UserPtr, usize)]), Kernel(&'a mut [u8]) }
impl Dest<'_> { pub fn put(&mut self, at: usize, bytes: &[u8]) -> usize; }   // `at`: from the start of the whole; returns how many bytes arrived
pub enum Source<'a> { User(UserPtr), Kernel(&'a [u8]) }
impl Source<'_> { pub fn get(&self, at: usize, bytes: &mut [u8]) -> Result<(), BadAddress>; }
// Outside the pieces or the slice is a bad address, and an address never wraps. A piece that faults counts as 0 bytes; the pieces before it count.

// klib::fs::seek
pub enum Seek { No, Null, Listing, Bytes { size: u64 } }  // pipe or terminal; /dev/null; directory or /proc; file
pub fn seek(kind: Seek, pos: u64, offset: i64, whence: u32) -> Result<u64, i64>;

// trait FileOps: `read` and `write` change, four methods are new
fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64>;
fn write(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64>;
fn read_at(&self, pos: u64, to: &mut Dest<'_>, count: usize) -> Option<Result<usize, i64>> { None }  // None: no positions
fn seek(&self) -> Seek { Seek::No }
fn write_now(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> { self.write(file, from, count) }
//   as `write`, but -EAGAIN in place of waiting for room; only the pipe has its own
fn wait_room(&self, count: usize) -> Result<(), i64> { Ok(()) }
//   sleeps until `count` bytes fit or the last reader has gone; -ERESTARTSYS for a signal; only the pipe has its own

// kernel::fs::file_table
pub fn lock_two<'a>(a: &'a Arc<File>, b: &'a Arc<File>) -> (Option<MutexGuard<'a>>, Option<MutexGuard<'a>>);
```

**Rules:**
- `seek`: the check of `whence` comes first (above 4: `-EINVAL`), then `No` gives `-ESPIPE` and `Null` gives 0. `Listing` knows only `SEEK_SET` and `SEEK_CUR`. A negative or too large result is `-EINVAL`. `SEEK_DATA` and `SEEK_HOLE` outside `0..size` are `-ENXIO`, else `offset` and `size`.
- `lseek` holds `lock_pos` like `read`. A position past the end is fine. `write_at` in `ramfs.rs` already fills a gap with zeros, counts it, and gives `-EFBIG` from `SCRATCH_MAX_FILE` on; until now no program could get there.
- `readv`: at most `UIO_MAXIOV` pieces, checked with `access_ok` before anything is read, then **one** `read` with `Dest::Pieces`. The list is a `Vec` made with `try_reserve` (`-ENOMEM`).
- **A bad address in a later piece:** a read returns what arrived before it, or `-EFAULT` if nothing did. Only the bytes that arrived leave a pipe or move a position. The terminal loses the rest, as today. A piece outside user memory is `-EFAULT` before anything is read.
- `sendfile(out, in, offset, count)`: `-EBADF` for the wrong modes; an input without `read_at` is `-ESPIPE` with an `offset` pointer and `-EINVAL` without; output with `O_APPEND` and a negative `offset` are `-EINVAL`. An error counts only if nothing was written.
- **`sendfile` works in chunks of at most `PIPE_BUF` (4,096) bytes. One chunk is one step under the position locks:**
  1. Take the position lock of the input (not if there is an `offset`: then the file's own position plays no part) and of the output, with `lock_two`: the lower address first, the same open file once. Then `lock_write` of the output.
  2. `read_at` the position into one page of kernel memory, then `write_now`.
  3. **Set** the input's position (or the local `offset`) to the old one plus what was **written**. Then drop all locks.
  4. After `-EAGAIN` from a pipe: with `O_NONBLOCK` stop. Else call `wait_room` for this chunk **with no lock held**, and go to 1. (Not `poll`: it asks for 4,096 free bytes, so a small chunk could wait too long.) A signal ends the wait: the bytes so far, or `-ERESTARTSYS`.
- What follows from this:
  - Two programs that share an open file never copy the same byte twice and lose none. Their chunks may alternate, as with two `read`s. Linux promises less: it takes no position lock here.
  - Opposite transfers cannot wait for each other, because both take the two locks in the same order.
  - A full pipe never keeps another program from its file. This keeps the promise in `mutex.rs`, "no holder waits for another program".
  - The same open file on both sides writes the same bytes to the same place, and the position moves once.
  - A chunk goes into a pipe whole or not at all, so a transfer into a pipe stops only at the end of a chunk.

- [ ] **Step 1: Write the host tests**

```rust
#[test] fn seek_in_a_file() // size 10, pos 4: (3, SET)→3; (-1, CUR)→3; (2, END)→12; (-11, END), (-5, CUR)→-EINVAL; (i64::MAX, SET)→ok; (i64::MAX, CUR)→-EINVAL
#[test] fn seek_data_and_hole() // size 10: (3, DATA)→3; (3, HOLE)→10; (10, DATA), (-1, HOLE)→-ENXIO
#[test] fn seek_elsewhere() // No→-ESPIPE; No with whence 5→-EINVAL; Null (7, SET)→0; Listing: (2, SET)→2, (0, END)→-EINVAL
```

- [ ] **Step 2: Extend `uaccess_selftest`:** `put` across the border of two `Pieces`; `put` with a bad second piece returns the length of the first; `put` past the last piece; `get` past the end of a `Kernel` slice.
- [ ] **Step 3: Write the program tests.**
  - `fstest` step 28: `lseek` on `/etc/message`, a directory (listing it twice), `/dev/null`, a pipe. A gap in a `/tmp` file reads as zeros. After `lseek(i64::MAX)` a write gives `-EFBIG` and a read 0, and the file is unchanged.
  - `fstest` step 29, `readv`: three pieces, one of them empty. A good piece of 5 bytes and then an unmapped one: 5, and the position is 5. The bad one first: `-EFAULT`, and the position stays. A piece at a kernel address: `-EFAULT`, nothing read.
  - `fstest` step 29, `sendfile`: from `/etc/message` to `/tmp` with and without `offset`; each error above; `sendfile(f, f)` for 100 bytes leaves the file as it is and moves the position by 100, once; two opens of one file copy its start to its end. **Opposite directions:** two children, on CPUs 0 and 1 if they exist, share the open files A and B. 2,000 times each sets both positions to 0 and copies up to 4,096 bytes, one from A to B, the other from B to A. Both end within the usual patience, and each result is between 0 and 4,096.
  - `pipetest` step 14: a pipe holds 3 bytes, `readv` with pieces of 3 and 10 bytes returns 3 at once. With 10 bytes in the pipe, a good piece of 5 and an unmapped one give 5, and the next `read` gives the other 5.
  - `pipetest` step 15, `sendfile` of `/etc/message` (12,288 bytes) into a nonblocking pipe of 8,192 bytes that holds 3,000 already: 5,192 are free, but only one whole chunk goes in: 4,096, and the position is 4,096. After the pipe is empty: 8,192, and the position is 12,288. With 100 bytes free: a count of 200 gives `-EAGAIN` and the position stays; a count of 100 gives 100. With no reader: `-EPIPE` and `SIGPIPE`.
  - `smptest` step 10: two processes on two CPUs share one open `/etc/message`. Each calls `sendfile` for 100 bytes at a time into a pipe of its own until it gets 0. The two results have 12,288 bytes together, and each letter as often as the file has it.
  - `smptest` step 11: a process waits in `sendfile` on a full pipe. Another one that shares the input file calls `lseek(0, SEEK_CUR)`: it gets an answer at once, and the answer is what has gone into the pipe. Then the pipe is emptied, and `sendfile` returns the whole count. The same with a count of 100: it goes on as soon as 100 bytes are free.
  - `fstest` step 25 uses call 71 as "unknown" today. It uses 283 (`membarrier`) from now on, and so does the line that the scenarios expect.
- [ ] **Step 4: Implement.** Take `sendfile` out of `BUSYBOX_UNKNOWN`; only `socket` is left.
- [ ] **Step 5: Test on the PC:** `cargo test`; `boot`, `boot-smp`, `tty`, `load`, `busybox`. Expected: all `ok`.
- [ ] **Step 6: Patches.** `02-readv-in-a-loop` (one `read` for each piece) → `boot` fails: `pipetest` never gets past step 14. `03-sendfile-without-a-position-lock` → `boot-smp` fails, `smptest: FAIL step 10`. `04-sendfile-locks-as-given` (input first, then output) → `boot-smp` fails: `fstest` never gets past step 29.
- [ ] **Step 7: Commit** `feat: readv, lseek and sendfile`

### Task 3: `mkdir`, `rmdir` and `umask`

**Files:** Modify `klib/src/{fs/path.rs, syscall.rs}`, `kernel/src/fs/{ramfs.rs, namei.rs, open.rs, dcache.rs, readdir.rs, inode.rs}`, `kernel/src/kernel/{sys.rs, task.rs, fork.rs, syscall.rs, sched/selftest.rs}`, `user/src/{sys.rs, bin/fstest.rs}`, `xtask/src/scenarios.rs`

**Interfaces — Produces:**

```rust
pub enum Last<'a> { Name { name: &'a [u8], trailing_slash: bool }, Root, Dot, DotDot }   // klib::fs::path; replaces NotNormal
pub const SCRATCH_MAX_DIRS: usize = 64;                                                  // kernel::fs::ramfs
pub fn mkdir(dir: &Arc<Inode>, name: &[u8], perm: u32) -> Result<(), i64>;
pub fn rmdir(dir: &Arc<Inode>, name: &[u8]) -> Result<(), i64>;
pub struct ScratchUse { pub files: usize, pub bytes: usize, pub dirs: usize }            // what scratch_usage() returns now
// Task: umask: AtomicU32, 0o022 at first, copied by fork, kept by exec
```

**Rules:**
- `mkdirat`: an existing name, `.`, `..` and `/` give `-EEXIST`; a trailing slash is fine; the rights are `mode & 0o1777 & !umask`. Outside `/tmp`: `-EACCES`.
- `unlinkat` with `AT_REMOVEDIR`: `.` `-EINVAL`, `..` `-ENOTEMPTY`, `/` `-EBUSY`, a file `-ENOTDIR`, entries inside `-ENOTEMPTY`. Any other flag stays `-EINVAL`.
- `rmdir` takes the parent's children, then the child's. Under both it checks "empty", sets `dead` and removes the name.
- In a dead directory: a new name, `getdents64` and `getcwd` give `-ENOENT`; `fstat` shows 0 links. `..` leads to the parent if it still exists, else `-ENOENT`. `Directory::parent()` must not say "none" for it, because that means "I am the root".
- The count of directories goes down when the inode is freed, as for scratch files.
- `umask(mask)` stores `mask & 0o777` and returns the old one. `openat` with `O_CREAT` uses it too.

- [ ] **Step 1: Write the host test** `walk_parent_tells_the_last_name`: `/tmp/.` → `Dot`, `/tmp/..` → `DotDot`, `/` and `//` → `Root`, `/tmp/a/` → `Name` with `trailing_slash`.
- [ ] **Step 2: Write the program tests.** `fstest` step 19 expects mode `0o100_644` now (a new file still gets no execute bits). Step 15 calls `unlinkat` with `AT_REMOVEDIR` on the regular file `/tmp/a`: it expects `-ENOTDIR` now, not `-EINVAL` (`fstest.rs:320`).
  - Step 30: make `/tmp/d` and `/tmp/d/e`; link counts and modes; every error above. A child process goes into `/tmp/d/e`; the parent removes both; in the child `getcwd`, `openat("x", O_CREAT)`, `getdents64` of an open fd, `mkdir("y")` and `..` give `-ENOENT`.
  - Step 31: `mkdir` works exactly 64 times, then `-ENOSPC`. After removing all of them it works again.
  - Step 32: `umask(0o077)` returns `0o022`; a new file is `0600`, a new directory `0700`; a child inherits the mask.
- [ ] **Step 3: Implement.** `Live` in the leak self-test also compares `dirs`.
- [ ] **Step 4: `BUSYBOX_SCRIPT`:** `mkdir -p /tmp/x/y && echo ma""de` → `made`; `rmdir /tmp/x/y /tmp/x && echo go""ne` → `gone`; `umask` → `0022`.
- [ ] **Step 5: Test on the PC:** `cargo test`; `boot`, `boot-smp`, `busybox`, `busybox-smp`.
- [ ] **Step 6: Patches.** `05-no-directory-limit` → `boot` fails, `fstest: FAIL step 31`. `06-dead-directory-in-use` (nobody looks at `dead`) → `boot` fails, `fstest: FAIL step 30`.
- [ ] **Step 7: Commit** `feat: mkdir, rmdir and umask`, then the review of Part 1, the fix pass, a full `cargo xtask test` (35 scenarios), Status, stop.

---

## Part 2 — Stop and continue

### Task 4: The rules, on the host

**Files:** Modify `klib/src/{signal.rs, process.rs, uapi/wait.rs}`, `klib/src/drivers/tty/mod.rs`; create `klib/src/drivers/tty/jobctrl.rs`

**Interfaces — Produces:**

```rust
// klib::signal
pub enum Wake { No, Sleeper, Killed, Continued }        // what `send` and `send_to_group` return, in place of bool
pub enum Taken { None, Kill(SigInfo), Stop, Handle(SigInfo, SigAction) }   // Stop: the signal still waits
impl SignalState {
    pub fn take_stop(&mut self, orphaned: bool) -> Option<u8>;   // the caller holds the process tree's lock
    pub fn stopped(&self) -> Option<u8>;
}
pub enum Restart { No, Again, Stored, Interrupted }     // Stored: call restart_syscall
// klib::process
pub enum Report { Stopped(u8), Continued }
pub struct Also { pub stopped: bool, pub continued: bool }
pub enum Waited<T> { Ended(Reaped<T>), Changed(Pid, u32) }
impl<T> ProcessTree<T> {
    pub fn set_report(&mut self, pid: Pid, report: Option<Report>);
    pub fn wait(&mut self, parent: Pid, which: WaitFor, also: Also) -> Result<Option<Waited<T>>, WaitError>;  // replaces reap
    pub fn is_orphaned(&self, pgid: Pid) -> bool;
}
pub struct ExitNotice { /* as today */ pub orphaned: Vec<Pid> }   // groups that this exit has orphaned
// klib::drivers::tty::jobctrl
pub enum Access { Allowed, Refused, Signal }
pub fn background_access(sig: u8, blocked_or_ignored: bool, orphaned: bool) -> Access;
```

**Rules:**
- `send`: a stop signal first removes a waiting `SIGCONT`. `SIGCONT` first removes the four stop signals; if the process was stopped, it clears that and returns `Continued`, even when `SIGCONT` itself is blocked or ignored. `SIGKILL` clears it too and returns `Killed`. The group set for `fork` follows the same two rules (`signal.c:1162-1175`).
- A stop is no longer "ignored" (`SigAction::ignores`) and is not deadly (`fatal`). PID 1 still drops it.
- `take` keeps its order and gives `Stop` when the next signal is a stop with the default action. `take_stop` looks again: if the next signal is not such a stop any more, `None`. Else it removes the signal. For an orphaned group only `SIGSTOP` stops.
- Other signals to a stopped process wait; `send` returns `Sleeper`, which wakes nobody who is stopped.
- `restart(-ERESTART_RESTARTBLOCK, None)` is `Stored`; with a handler it is `Interrupted`.
- `wait` looks at each child once, in order: ended, then a report that `also` asks for. A report is given once. An ended child has none.
- `is_orphaned`: no living member has a parent that is not PID 1, is in another group and in the same session. `exit` compares before and after for its own group and its children's groups.
- `background_access`: blocked or ignored → `SIGTTIN` `Refused`, `SIGTTOU` `Allowed`; else orphaned → `Refused`; else `Signal`.

- [ ] **Step 1: Write the tests**

```rust
#[test] fn a_stop_and_a_continue_cancel_each_other() // send TSTP, CONT → nothing pending; CONT (with handler), TSTP → only TSTP pending
#[test] fn continue_works_when_blocked_or_ignored() // stopped by take_stop; CONT blocked → Continued and pending; default → Continued, not pending; again → No
#[test] fn kill_reaches_a_stopped_process() // KILL → Killed, stopped() None; TERM → Sleeper, stopped() still Some(19)
#[test] fn take_stop_looks_again() // TSTP → take() == Stop; then CONT → take_stop(false) None; TSTP and TERM → Kill first
#[test] fn an_orphan_stops_only_for_sigstop() // take_stop(true): 20 → None and removed; 19 → Some(19)
#[test] fn pid_1_never_stops() // new(true): STOP and TSTP → No, not pending
#[test] fn a_handler_for_sigtstp_runs() // Handle, not Stop
#[test] fn wait_reports_once() // Stopped(20): also none → None; stopped → Changed(pid, 0x147f), again → None; Continued → 0xffff only with continued
#[test] fn an_ended_child_has_no_report() // Stopped, then exit → Ended
#[test] fn orphaned_groups() // child of PID 1 → true; group with a parent in the shell's group → false; that parent a zombie → true; other session → true
#[test] fn exit_names_the_groups_it_orphans() // shell exits → its job's group; a group that was orphaned before is not named
#[test] fn background_table() // the six cases of the rule
#[test] fn restart_codes() // -516: None → Stored, any handler flags → Interrupted
```

- [ ] **Step 2: Implement.** The kernel's callers of `send` and `reap` change in the same commit, so that it builds. Until Task 5 it takes a stop signal off with `take_stop(true)` and goes on, so nothing stops yet.
- [ ] **Step 3: Test on the PC:** `cargo test`; `boot`. **Commit** `feat(klib): stop, continue and orphaned groups`

### Task 5: Stopping in the kernel

**Files:** Modify `kernel/src/kernel/{task.rs, signal.rs, exit.rs, fork.rs, sched/core.rs}`, `user/src/{sys.rs, bin/sigtest.rs}`

**Interfaces:**
- Consumes: Task 4.
- Produces:

```rust
pub enum TaskState { Running, Interruptible, Stopped, Dead }
pub fn wake_up_stopped(t: &Arc<Task>) -> bool;           // sched::core: from Interruptible or Stopped
pub fn send_in_tree(tree: &mut ProcessTree<Arc<Task>>, pid: Pid, info: SigInfo, to_group: bool);   // signal.rs
pub fn kill_pgrp_in(tree: &mut ProcessTree<Arc<Task>>, pgrp: Pid, info: SigInfo) -> i64;   // kill_pgrp for a caller that holds TASKLIST
fn do_signal_stop(me: &Arc<Task>);
fn notify_parent_stop(tree: &ProcessTree<Arc<Task>>, pid: Pid, report: Report);
```

**Rules:**
- `kill`, `tkill` and `kill_pgrp` go through `send_in_tree`. `send_signal` stays for `SIGPIPE` and `SIGCHLD`; it panics for a stop signal, `SIGCONT` and `SIGKILL` (Decision 6).
- `send_in_tree` on `Killed`: `set_report(None)`, `wake_up_stopped`. On `Continued`: `set_report(Continued)`, `wake_up_stopped`, `notify_parent_stop`.
- `do_signal_stop`, called for `Taken::Stop`: lock `TASKLIST`; `take_stop(is_orphaned(own group))` under the signal lock; on `Some`: `set_report`, `notify_parent_stop`, `set_current_state(Stopped)`; drop the guard; `schedule()`. The state is stored after the signal lock is free, because it takes the run queue's lock. `TASKLIST` keeps every `SIGCONT` out until then.
- `notify_parent_stop`: `SIGCHLD` with `CLD_STOPPED` or `CLD_CONTINUED` and the signal (18 for a continue), unless the parent ignores `SIGCHLD` or has `SA_NOCLDSTOP`. It wakes the parent in any case.
- After a stop the exit loop looks again for signals, and finishes an interrupted call as today.
- `exit_notify`: for each group in `notice.orphaned` with a stopped member, `SIGHUP` and then `SIGCONT` to the group.
- `wait4` accepts `WNOHANG | WUNTRACED | WCONTINUED`.
- A `vfork` parent waits for as long as its child is stopped, as in Linux.

- [ ] **Step 1: Write the tests in `sigtest`.** The children get a group of their own, so their parent can continue them. Today's step that sends itself `SIGTSTP` still passes, because `sigtest`'s own group is orphaned; say so there.
  - 22: for each of the four signals: status `sig << 8 | 0x7f` once with `WUNTRACED`, and 0 with only `WNOHANG`. The stopped child does nothing for 50 ms. After `SIGCONT`: `0xffff` once with `WCONTINUED`, and the child goes on.
  - 23: a child waits in `read` on a pipe. Stop, continue, then write: it gets all bytes and no `-EINTR`. The same with the bytes written while it is stopped.
  - 24: a `SIGCHLD` handler sees code 5 with the stop signal, and 6 with 18. With `SA_NOCLDSTOP` it does not run, but `wait4` returns.
  - 25: `SIGTERM` to a stopped child does nothing until `SIGCONT`; `SIGKILL` ends it at once.
  - 26: **the race.** 2,000 times `SIGTSTP` and right after it `SIGCONT` to a child that spins (on another CPU if there is one). After that the child answers through a pipe within the usual patience.
  - 27: a child whose parent ends while it is stopped gets `SIGHUP` and `SIGCONT` (its handlers write one byte each). In an orphaned group `SIGTSTP` does nothing and `SIGSTOP` stops. `kill(1, SIGSTOP)` changes nothing.
- [ ] **Step 2: Implement.**
- [ ] **Step 3: Test on the PC:** `cargo test`; `boot`, `boot-smp --times 10`, `load`, `gate`.
- [ ] **Step 4: Patches.** `07-continue-leaves-the-stop` (`SIGCONT` does not remove waiting stop signals) → `boot-smp` fails, `sigtest` step 26. `08-orphans-stay-stopped` (`exit_notify` does not look at `orphaned`) → `boot` fails, `sigtest` step 27.
- [ ] **Step 5: Commit** `feat: stop and continue a process`

### Task 6: Sleeps that go on

**Files:** Modify `kernel/src/time/{hrtimer.rs, timer.rs, posix_timers.rs}`, `kernel/src/kernel/{signal.rs, task.rs, fork.rs, syscall.rs}`, `kernel/src/fs/exec.rs`, `klib/src/syscall.rs`, `user/src/{sys.rs, bin/timetest.rs}`

**Interfaces — Produces:**

```rust
pub enum RestartBlock { Nothing, Nanosleep { until: Deadline, rmtp: u64 } }   // Task.restart: SpinLock<RestartBlock>
impl Deadline { pub fn at(ns: u64) -> Deadline; }        // an absolute monotonic time; a past one has passed
pub fn sys_restart_syscall() -> i64;                      // Nothing → -EINTR
pub fn sys_clock_nanosleep(clock: i32, flags: i32, rqtp: u64, rmtp: u64) -> i64;
```

**Rules:**
- An interrupted relative sleep writes what is left to `rmtp`, stores `until` and returns `-ERESTART_RESTARTBLOCK`. `finish_syscall` for `Restart::Stored` puts 128 into `x8` and `pc` back on the `svc`. With a handler the program sees `-EINTR`, as today.
- `restart_syscall` takes the block out and sleeps until the same end. It may store it again.
- With `TIMER_ABSTIME`: `rmtp` is not used, a past time returns 0 at once, an interruption is `-ERESTARTNOHAND`. For the real-time clock subtract the offset first. Other bits in `flags` are ignored, as in Linux. A time that does not fit is "never", without an overflow.
- `fork`, `exec` and `rt_sigreturn` set the block to `Nothing`.

- [ ] **Step 1: Write the tests in `timetest`.**
  - 5: `clock_nanosleep`: absolute on clocks 0 and 1 (never early, less than 100 ms late), a past time, the errors of `sleep_clock`, `nsec` = 10⁹ → `-EINVAL`. A child that sleeps until `i64::MAX` seconds is killed after 50 ms. A direct call of `restart_syscall` gives `-EINTR`.
  - 6: a child sleeps 1 s. The parent stops it after 200 ms and continues it after 300 ms more. The sleep takes at least 1,000 ms and less than 1,200 ms, and returns 0. Twice in one sleep gives the same.
  - 7: the stop lasts 1,500 ms: the sleep ends right after `SIGCONT`, less than 200 ms later. With a handler for `SIGCONT` a sleep gives `-EINTR` and the right rest in `rmtp`.
  The upper limits grow with `patience`, like those of the other programs.
- [ ] **Step 2: Implement.** `ttytest` step 10 (`-EINTR` with a handler) must stay as it is.
- [ ] **Step 3: Test on the PC:** `cargo test`; `boot`, `boot-smp`, `tty`.
- [ ] **Step 4: Patch `09-sleep-starts-again`** (the restart sleeps the whole time again) → `boot` fails, `timetest: FAIL step 6`.
- [ ] **Step 5: Commit** `feat: a sleep keeps its end time across a stop`

### Task 7: The terminal, `/dev/tty` and Ctrl-Z in the shell

**Files:** Modify `kernel/src/drivers/tty/{tty_io.rs, tty_ioctl.rs, tty_jobctrl.rs}`, the `Cargo.toml` files for `test-tty-race`, `kernel/src/fs/char_dev.rs`, `kernel/src/init/initramfs.rs`, `klib/src/initramfs.rs`, `user/src/bin/{ttytest.rs, fstest.rs}`, `user/src/sys.rs`, `xtask/src/{initramfs.rs, scenarios.rs}`

**Interfaces:**
- Consumes: `background_access`, `is_orphaned`, `kill_pgrp_in`.
- Produces: `NodeKind::Tty`, and in `tty_jobctrl.rs`, in place of `tty_check_change`:

```rust
/// Runs `f` if the caller may use the terminal now. TASKLIST and TTY are held from the check to the end of `f`.
pub fn with_front<R>(sig: u8, f: impl FnOnce(&ProcessTree<Arc<Task>>, &mut Tty) -> Result<R, i64>) -> Result<R, i64>;
```

**Rules:**
- **One rule for the terminal.** Three things belong together: the caller's group, the front group, and what `f` does (take a line, change the settings, change the front group). `with_front` locks `TASKLIST`, looks at the caller's group, session and signal settings, locks `TTY`, compares, and runs `f` with both locks. `setpgid` and `setsid` need `TASKLIST`, and `tcsetpgrp` needs both, so none of them can come between the check and `f`.
- If the caller is behind: free `TTY`, keep `TASKLIST`, ask `background_access`. `Refused` is `-EIO`. `Signal` sends `sig` with `kill_pgrp_in` to the group that was just checked, and gives `-ERESTARTSYS`. `f` does not run.
- `f` copies nothing to or from user memory, does not sleep and wakes nobody. So `tcsetattr` and `tcsetpgrp` copy their argument in first, and `read` copies its line out afterwards.
- `ConsoleFile::read` calls `with_front(SIGTTIN, …)` in **each** round, also after a sleep: `f` takes a line, or puts the caller into `read_wait` and sets `Interruptible`.
- `tcsetattr` and `tcsetpgrp` use `SIGTTOU`; `tiocspgrp` still turns `-EIO` into `-ENOTTY`. `tiocsctty` and `disassociate_ctty` also change `session` and `pgrp` only with both locks. A key's signal (Ctrl-C) still goes to the group that was in front when the key was handled.
- `write` calls `with_front(SIGTTOU, …)` before each chunk if `TOSTOP` is set. It takes no input, so a front group that changes later may let that one chunk through.
- The comment at `ConsoleFile::read` says what differs from Linux: `/dev/console` is treated like any terminal (question 3, option A; Linux: `n_tty.c:2096`); the check is repeated after a sleep (Linux: `:2094`) and is one step with the taking; question 3 comes back when Oakar has an init system.
- `/dev/tty` (5:0, mode 0666): `open` gives the terminal if it belongs to the caller's session, else `-ENXIO`. The archive has 29 entries.

- [ ] **Step 1: Write the tests in `ttytest`** (scenario `tty`, PID 1). Step 11 stays: those groups are orphaned. For the new steps PID 1 starts a helper S; S starts a program G in a group of its own. S ignores `SIGTTOU`, as a shell does, so it can take the front back.
  **Clean signals first.** Step 11 leaves `SIGTTOU` blocked, and a child inherits both the mask and what is ignored. So S and G each begin with an empty mask and the default action for `SIGTTIN`, `SIGTTOU`, `SIGTSTP` and `SIGCONT`; only then S ignores `SIGTTOU`. G does it again, because it inherits that from S. Otherwise a missing stop would look right.
  - 12: G checks that its mask is empty and the four actions are the default ones. G reads from behind: S sees status `0x157f`. S puts G in front and continues it: G gets the next typed line.
  - 13: **the second check.** G is in front and sleeps in `read`. S takes the front back and reads too. One line is typed: S gets all of it, G stops with `0x157f`. S puts G in front and continues it: G gets the next line.
  - 14: `SIGTTIN` ignored or blocked → `-EIO`. `tcsetattr` from behind → `0x167f`; with `SIGTTOU` ignored it works. A write from behind works, and with `TOSTOP` it stops.
  - 15: `/dev/tty` opens and is device `0x500`; after `setsid` in a child it gives `-ENXIO`.
  - 16: Ctrl-Z is typed: G in front stops with `0x147f`; the screen shows `^Z`.
  - 17: **everything at once.** Two readers in two groups ignore `SIGTTIN` and read in a loop (`-EIO` means "again"). S puts one and then the other in front without a pause, and moves a third reader between the two groups with `setpgid`. Meanwhile 40 numbered lines are typed. Each line arrives whole and exactly once, and nobody hangs.
- [ ] **Step 1b: Scenario `tty-race`** (4 CPUs, feature `test-tty-race`, `cmdline: "rdinit=/ttytest -- race"`). In this build `with_front` waits 50 ms between the check and `f` when `sig` is `SIGTTIN`, so a change of group always falls into the gap, if there is one. R ignores `SIGTTIN` and reads in a loop with `O_NONBLOCK` on CPU 1, with a sleep of 1 ms after each read; S runs on CPU 2. 10 rounds each:
  - `setpgid`: S and R are in the front group. S moves R into another group, and **after the call has returned** it asks for the line `L<round>`. S must get it; R must get none.
  - `tcsetpgrp`: R's group is in front. S puts its own group in front, and after the call it asks for the line. The same result.
  Expected: `ttytest: 20 races, no line for the wrong group OK`.
- [ ] **Step 2: Extend `TTY_SCRIPT`** with the typed answers, and add `JOBS_SCRIPT` before `CTRL_C_SCRIPT` in both `busybox-ctrl-c` scenarios. Typed text splits its marker words with `""`, so that no awaited answer appears in it.

| Shell | Typed | Awaited |
|---|---|---|
| first (its jobs are orphaned) | a `sh -c` that prints `up1`, then `exec sleep 2`; after `up1`: Ctrl-Z; then `echo "z=$?"` | `^Z`, then `z=0`: nothing stopped |
| first | `sh` | a prompt |
| second | a `sh -c` that prints `up2`, prints `woken` on `CONT`, and then sleeps 1 s at a time without end; after `up2`: Ctrl-Z | `Stopped` |
| second | `jobs`; `bg`; `jobs` | `Stopped`; `woken`; `Running` |
| second | `fg`; Ctrl-Z; `fg`; after `woken`: Ctrl-C; `echo "f=$?"` | `Stopped`; `woken`; `f=130` |
| second | `cat &`, then an empty line | `Stopped (tty input)` |
| second | `kill -9 %1`, an empty line, `jobs; echo no""jobs`, `exit` | `Killed`, `nojobs` |

  The shell's words in this table are an expectation; nobody has seen them on our kernel yet. If the PC shows other words, write them down and correct the script. A different *behaviour* is a finding.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Test on the PC:** `cargo test`; `tty --times 10`, `tty-smp --times 10`, `tty-race --times 5`, `tty-load`, `busybox-ctrl-c`, `busybox-ctrl-c-smp`, `boot`.
- [ ] **Step 5: Patches.** `10-check-before-the-locks` (`with_front` frees both locks after the check and takes `TTY` again for `f`) → `tty-race` fails: a line for the wrong group. `11-no-second-check` (the check runs only before the first sleep) → `tty` fails in `ttytest` step 13: G takes the line, or never stops.
- [ ] **Step 6: Commit** `feat: Ctrl-Z, background programs and /dev/tty`, then the review of Part 2, the fix pass, a full `cargo xtask test`, Status, stop.

---

## Part 3 — `/proc`, busybox, and closing M7

### Task 8: Time used, load and `sysinfo`

**Files:**
- Create: `klib/src/sched/{cputime.rs, loadavg.rs}`, `klib/src/uapi/sysinfo.rs`, `kernel/src/kernel/sched/{cputime.rs, loadavg.rs}`, `user/src/bin/proctest.rs`
- Modify: `foundation/src/{irq.rs, mm/mod.rs}`, `kernel/src/time/tick_common.rs`, `kernel/src/kernel/{task.rs, fork.rs, sys.rs, syscall.rs, sched/core.rs}`, and the files for a new program

**Interfaces — Produces:**

```rust
// klib::sched
pub struct CpuTime { pub user_ns: u64, pub system_ns: u64 }
pub fn adjust(user_ticks: u64, system_ticks: u64, runtime_ns: u64, prev: CpuTime) -> CpuTime;
pub fn calc_load(load: u64, exp: u64, active: u64) -> u64;         // fixed point, FIXED_1 = 2048
pub fn load_parts(load: u64) -> (u64, u64);                        // whole and hundredths, with FIXED_1/200 added
pub struct SysInfo { pub uptime: i64, pub loads: [u64; 3], pub totalram: u64, pub freeram: u64, pub procs: u16 }
impl SysInfo { pub fn to_bytes(&self) -> [u8; 112]; }              // all other fields 0, mem_unit 1
// foundation
pub fn interrupted_user() -> bool;                                  // irq: only in a handler; what this CPU's interrupt came from
pub fn totalram_pages() -> u64;                                     // mm: what the page allocator got at boot
// kernel::sched
pub struct CpuTicks { pub user: u64, pub system: u64, pub idle: u64 }
pub fn cpu_ticks(cpu: usize) -> CpuTicks;  pub fn nr_switches() -> u64;
pub fn task_cputime(t: &Arc<Task>) -> CpuTime;
pub fn avenrun() -> [u64; 3];                                       // for 1, 5 and 15 minutes
// Task: start_ns: u64 (set by fork, kept by exec)
```

**Rules:**
- The tick adds 1 to this CPU's `user`, `system` or `idle`, and for a task also to this CPU's "ticks since the last switch". `schedule()` moves those to the task that leaves, under the run queue's lock. `task_cputime` adds them for a task that runs now, under the same lock.
- `adjust` (`cputime.c:739-809`): only system ticks 0 → all is user time; only user ticks 0 → all is system time; else `system = runtime × system_ticks / all ticks`, in `u128`. Neither part ever goes down.
- CPU 0 computes the load every 5 × HZ + 1 = 1,251 ticks, with the sum of `loads()` over the online CPUs. `EXP` is 1884, 2014 and 2037.
- `sysinfo`: `uptime` rounded up; `loads` shifted left by 5; memory in bytes; `procs` counts all processes.

- [ ] **Step 1: Write the host tests**

```rust
#[test] fn splits_the_exact_time() // (3,1,100_000_000,0/0) → 75_000_000/25_000_000; (0,0,5,0/0) → 5/0; (0,2,7,0/0) → 0/7
#[test] fn never_goes_down() // (1,3,100_000_000,75_000_000/5_000_000) → 75_000_000/25_000_000; (9,9,50,40/20) → 40/20
#[test] fn no_overflow() // (1, 1, u64::MAX, 0/0) → system u64::MAX / 2, and both parts together u64::MAX
#[test] fn load_steps() // calc_load(0, EXP, 2048) → 164, 34, 11; calc_load(2048, 1884, 0) → 1884; 400 steps without work → 0
#[test] fn load_after_a_minute() // 12 steps with one task → 1299, 378, 132 → "0.63", "0.18", "0.06"
#[test] fn sysinfo_layout() // 112 bytes; uptime at 0, loads at 8, totalram at 32, freeram at 40, procs at 80, mem_unit (1) at 104.
                            // 0: 48..80 (shared, buffers, swap), 82..88 (pad), 88..104 (high memory), 108..112 (the end)
```

- [ ] **Step 2: Write `proctest`** step 1: `sysinfo` into a buffer full of `0xaa`: total between 400 and 512 MiB, free below total, `procs` at least 1, `mem_unit` 1. The reserved bytes are 0: 48 to 79, 82 to 103 and 108 to 111. (A search for `0xaa` in the whole buffer would be wrong: a real number may contain it.) A bad pointer gives `-EFAULT`. `init` runs `proctest` after `timetest`; the archive has 30 entries.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Test on the PC:** `cargo test`; `boot`, `boot-smp`. **Commit** `feat: count the time that programs use, and the load`

### Task 9: The texts of `/proc`

**Files:** Create `klib/src/fs/proc.rs`; modify `klib/src/process.rs`

**Interfaces — Produces:**

```rust
pub struct PidStat<'a> { pub pid: Pid, pub comm: &'a [u8], pub state: u8, pub ppid: Pid, pub pgid: Pid, pub sid: Pid,
    pub tty: Option<Pid>,                 // the front group of its terminal; None: no terminal
    pub time: CpuTime, pub start_ns: u64, pub vsize: u64, pub rss: u64, pub cpu: u32 }
pub fn pid_stat(s: &PidStat<'_>) -> Vec<u8>;
pub struct Stat<'a> { pub cpus: &'a [(usize, [u64; 3])], pub switches: u64, pub boot_time: u64, pub forks: u64, pub running: u64 }  // ticks: user, system, idle
pub fn stat(s: &Stat<'_>) -> Vec<u8>;
pub struct MemInfo { pub total: u64, pub free: u64, pub reserve: u64, pub slab: u64 }     // pages
pub fn meminfo(m: &MemInfo) -> Vec<u8>;
pub fn loadavg(load: [u64; 3], running: u64, all: u64, last_pid: Pid) -> Vec<u8>;
pub enum ProcName { Stat, MemInfo, LoadAvg, Pid(Pid) }
pub fn root_name(name: &[u8]) -> Option<ProcName>;       // "17" → Pid(17); "017", "+1", "0", "" and too large → None
pub const PID_POS: u64 = 256;                             // the place of PID n in a listing is PID_POS + n
impl<T> ProcessTree<T> {
    pub fn next_from(&self, pid: Pid) -> Option<(Pid, &T)>;                    // the first with this number or a higher one
    pub fn holds(&self, pid: Pid, same: impl Fn(&T) -> bool) -> bool;          // the number still belongs to this very item
}
```

**Rules:** `PID/stat` has 52 fields (`array.c:466-669`). Not 0 are only: 1 to 8, `utime` 14, `stime` 15, priority 20 (field 18), threads 1 (20), start (22), `vsize` 23, `rss` 24, the limit `u64::MAX` (25), field 35 (1 if it does not run, else 0), exit signal 17 (38) and the CPU (39). Without a terminal, fields 7 and 8 are 0 and -1.

- [ ] **Step 1: Write the tests** with these exact texts:

```rust
#[test] fn pid_stat_line()
// pid 17, comm "a) R 1 (b", 'S', parent 1, group and session 17, tty Some(17), 50/20 ms, start 12.34 s, 8 MiB, 3 pages, cpu 2 →
// "17 (a) R 1 (b) S 1 17 17 1281 17 0 0 0 0 0 5 2 0 0 20 0 1 0 1234 8388608 3 18446744073709551615 0 0 0 0 0 0 0 0 0 1 0 0 17 2 0 0 0 0 0 0 0 0 0 0 0 0 0\n"
#[test] fn pid_stat_without_a_terminal() // "... 0 -1 ..."; state 'R' → field 35 is 0; 52 fields in all: PID and name, and 50 after the last ')'
#[test] fn stat_text() // cpus [(0,[250,500,2500]),(1,[0,0,250])] →
// "cpu  100 0 200 1100 0 0 0 0 0 0\ncpu0 100 0 200 1000 0 0 0 0 0 0\ncpu1 0 0 0 100 0 0 0 0 0 0\nctxt 9\nbtime 1767323045\nprocesses 40\nprocs_running 2\nprocs_blocked 0\n"
#[test] fn meminfo_text() // total 131072 pages → "MemTotal:         524288 kB\n"; free 100, reserve 40 → MemFree 400, MemAvailable 240; reserve above free → 0
#[test] fn loadavg_text() // ([1299, 378, 132], 1, 12, 40) → "0.63 0.18 0.06 1/12 40\n"
#[test] fn names() // the cases above
#[test] fn listing_goes_on_after_an_exit() // PIDs 3, 5, 9: next_from(4) → 5; 5 leaves → 9; after 9 → None
#[test] fn a_reused_pid_is_another_process() // insert 5 → item A; exit and wait; insert 5 → item B: holds(5, is A) is false, holds(5, is B) is true
```

  `meminfo` prints in this order: `MemTotal`, `MemFree`, `MemAvailable`, `Buffers`, `Cached`, `SwapTotal`, `SwapFree`, `Shmem`, `Slab`, `SReclaimable`. The name with its colon fills 16 columns, the number 8.
- [ ] **Step 2: Implement. Step 3: Test on the PC:** `cargo test`. **Commit** `feat(klib): the texts of /proc`

### Task 10: The `/proc` tree

**Files:**
- Create: `kernel/src/fs/proc/{mod.rs, files.rs}`
- Modify: `kernel/src/fs/{inode.rs, ramfs.rs, readdir.rs, dcache.rs, open.rs, exec.rs}`, `kernel/src/init/initramfs.rs`, `kernel/src/kernel/{task.rs, fork.rs, exit.rs, sched/selftest.rs}`, `user/src/bin/{proctest.rs, fstest.rs, loadtest.rs}`, `xtask/src/scenarios.rs`, the `Cargo.toml` files for `test-proc-hidden`

**Interfaces — Produces:**

```rust
// kernel::fs::proc
pub enum ProcNode { Root, Process(Weak<Task>, Pid), File(ProcFile) }      // InodeKind::Proc(ProcNode)
pub enum ProcFile { Stat, MemInfo, LoadAvg, PidStat(Weak<Task>, Pid), PidCmdline(Weak<Task>, Pid) }
pub fn may_see(viewer: &Task, target: &Task) -> bool;                      // the only place that decides; true
fn process(pid: Pid) -> Result<Arc<Task>, i64>;                            // for lookups and listings: -ENOENT
fn still(task: &Weak<Task>, pid: Pid) -> Result<Arc<Task>, i64>;           // for an open file: -ESRCH
// Task: cmdline: SpinLock<Arc<[u8]>>
```

**Rules:**
- `populate_rootfs` adds `proc` to `/` after the archive (the count of entries does not change). Everything is read-only: directories `0555`, files `0444`, size 0. Opening for writing, creating and removing give `-EACCES`.
- `process` and `still` both call `may_see`, and nothing else in `/proc` reads the process tree. The viewer is always the **running** task, not the one that opened the file.
- `still` gives `-ESRCH` as soon as the process is reaped (`holds(pid, same Arc)`), and the same `-ESRCH` if the viewer may not see it any more. So the answer does not tell which of the two it is.
- **Every** `read`, `readv` and `sendfile` of a `PID` file goes through its `read_at`, and that calls `still` first, also when the text exists already. `File::lock_pos` covers `/proc` files and directories too. The text is made at position 0 and kept with the open file (its own `Mutex`), so a slow reader gets one consistent text.
- Collect the values first and make the text after the last lock is free. Never hold `TASKLIST` while asking for the memory of a process.
- The state letter: `R`, `S`, `T`, and `Z` for a zombie.
- `exec` stores the arguments, each with its NUL, at most 4,096 bytes. `fork` shares them. `do_exit` empties them. A kernel thread has none.
- An open directory `/proc/17` calls `process` for each listing, lookup and `getcwd`.
- Listing: `.`, `..`, `stat`, `meminfo`, `loadavg`, then the PIDs with `next_from`. `getcwd` in `/proc/17` gives that path; after the process is gone `-ENOENT`.

- [ ] **Step 1: Write the tests in `proctest`.**
  - 2: the listing has the three files, PID 1 and itself, in rising order. Modes, sizes, and `-EACCES` for `O_WRONLY`, `O_CREAT`, `mkdir` and `unlink`. `/proc/0`, `/proc/01` and `/proc/999999` give `-ENOENT`.
  - 3: its own `stat`: 52 fields in all (50 after the last `)`), PID, parent, group, session. It spins until clock 2 shows at least 300 ms. Then it reads clock 2, `stat` and clock 2 again: `utime` + `stime` is not above the second time and at most 2 units (20 ms) below the first one. This holds under load too. A stopped child shows `T`, a sleeping one `S`, an ended one `Z` with an empty `cmdline`.
  - 4: 200 rounds of listing and reading everything while two children start and end processes. Only `-ENOENT` and `-ESRCH` are allowed errors.
  - 5: **identity.** Open `stat` and `cmdline` of a child and read 1 byte. The child ends and is reaped. The next `read`, a `read` after `lseek(0)`, and a `sendfile` give `-ESRCH`.
  - 6: `cmdline` is its own arguments with their NULs; 5,000 bytes of arguments are cut at 4,096. A program that overwrites its arguments on its stack changes nothing.
  - 7: **no kernel address.** In every file of every process no number is at or above `0xffff_0000_0000_0000`, except field 25.
  - 8: reading in pieces of 7 bytes gives the same text as one read. `getcwd` in `/proc/1` is `/proc/1`.
- [ ] **Step 2: Scenario `proc-hidden`:** feature `test-proc-hidden`, `cmdline: "rdinit=/proctest -- hidden"`. In this build `may_see` is false if the target is PID 1 and the viewer's umask is `0o707`. The leak self-test runs before PID 1's program and has the umask `022`, so it passes here as in every build. PID 1 starts a child:
  1. With umask `022` the child sees PID 1. It opens `/proc`, `/proc/1`, `/proc/1/stat` twice and `/proc/1/cmdline`, and reads 5 bytes of each file, so the texts exist.
  2. It sets umask `0o707`. New access: PID 1 is not in the listing of the open `/proc`; `/proc/1`, `/proc/1/stat` and `/proc/1/cmdline` give `-ENOENT`; the child finds itself.
  3. The open files: `read` at the old position, `read` after `lseek(0)`, `readv` and `sendfile` (with and without `offset`) give `-ESRCH`, and not one byte arrives. In the open `/proc/1`: `getdents64` and `openat("stat")` give `-ENOENT`.
  4. The other way round: a second child with umask `022` inherits the same open files and can read them. After the first child goes back to `022`, it can too.
  Expected: `proctest: PID 1 is hidden, open files too OK`, then power off.
- [ ] **Step 3: Implement.** `fstest`'s `ROOT_NAMES` gets `proc`. The leak self-test runs `proctest` too (new text in its success line). One lane of `loadtest` gets `timetest` and `proctest`.
- [ ] **Step 4: Test on the PC:** `cargo test`; `boot`, `boot-smp --times 10`, `proc-hidden`, `load --times 3`. Note the least kernel stack left (35,832 of 65,536 bytes today).
- [ ] **Step 5: Patches.** `12-old-text` (`read_at` calls `still` only when it makes the text) → `boot` fails, `proctest: FAIL step 5`. `13-open-file-keeps-its-rights` (`still` does not call `may_see`) → `proc-hidden` fails in its step 3, and `boot` passes.
- [ ] **Step 6: Commit** `feat: a read-only /proc for ps, top and free`

### Task 11: busybox on one CPU and on four

**Files:** Modify `xtask/src/scenarios.rs`, `docs/superpowers/experiments/2026-12-27-m7-leftovers/README.md`, `README.md`

- [ ] **Step 1: Extend `BUSYBOX_SCRIPT`,** which `busybox` and `busybox-smp` both use:

| Typed | Awaited |
|---|---|
| `ps` | `COMMAND`, then `[ttyd]` (a program without arguments) |
| `top -b -n 1 \| head -n 5` | `Mem:`, `CPU:`, `Load average:` |
| `free` | `Mem:` and `Swap:` |
| `uptime` | `load average:` |

  `allowed_unknown` stays `["socket"]`. If one of the programs asks for another call, that is a finding: write it down and ask the user before adding a call or an exception.
- [ ] **Step 2: Look at the output by eye** in the PC's log, once for each number of CPUs. `MemTotal` is close to 512 MiB; `top` shows an idle machine as idle; the times in `ps` are plausible.
- [ ] **Step 3: The last PC round,** after the review of Part 3 and its fix pass: `cargo xtask test` three times in a row (37 scenarios); `busybox`, `busybox-smp`, `busybox-ctrl-c`, `busybox-ctrl-c-smp`, `tty-smp`, `tty-race` and `boot-smp` 10 times each; all 13 patches once.
- [ ] **Step 4: Commit** `test: busybox reads /proc`

### Closing M7

Only after Task 11's PC round has passed.
- [ ] "What really happened" in `docs/study/07-leftovers.md`: the rulings and minors; which statements about busybox were right; what differs from Linux for `/dev/console` (requirement 6) and for the position in `sendfile`.
- [ ] Mark M7 done in the roadmap, update `README.md` and Status. Status also says that M14's minimal `/proc` has its first part, and that M10 gets `rename` and `chmod`, M11 the right to set the time and `may_see`.
- [ ] Ask the user whether to push. Do not push without a yes. The next step is then M8, Study.
