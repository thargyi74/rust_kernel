# rust_kernel: notes for Claude

**The project.** This is a learning project: study Linux v7.3 and rebuild it as a Linux-like kernel in pure Rust.
- The Linux source is in `reference/linux`. It is pinned to v7.3 and git-ignored.
- ARM64 comes first (M0–M7), then x86-64 (M8) and RISC-V (M9).
- The roadmap is in `docs/superpowers/plans/2026-11-25-rust-kernel.md`.

## Fixed rules

**Code**
- All `unsafe` code lives in `foundation`. Every other crate has `#![forbid(unsafe_code)]`, except `vmlinux`, whose one-line entry glue needs `#[unsafe(no_mangle)]`.
- No crates.io crates, only `core` and `alloc`. `cargo xtask test` checks this.
- The license is GPL-2.0-only. Every `.rs` file starts with the SPDX line and names its Linux counterpart.
- Run `. "$HOME/.cargo/env"` first in every shell on the PC.

**Machines (the user's permanent policy, 2026-12-24)**
- **MacBook: development only.** Write and review source, keep the documents, commit, prepare source archives. Never run `cargo` or QEMU here, not even for a quick check.
- **Windows PC: the testing laboratory** (Ubuntu under WSL 2). Every build, unit test, QEMU run, benchmark and experiment runs there. Never edit source there.
- Claude's session runs on the Mac and starts the commands on the PC over SSH, with the name `oakar-pc` (setup: `README.md`, "Connect the Mac over SSH").
- If the PC does not answer, report the open checks and leave them open.

**Git**
- Never edit or commit anything under `reference/`.
- Commit straight to `main`.
- Push to `origin main` only when the user asks. Never force-push.
- `docs/` (study notes and plans) is tracked. Commit it along with the work it describes.

**Working with the user**
- The user is on the Pro plan. Do **one step per fresh session** (see below), and never chain steps in one session.
- The user's first language is not English. Use short, plain sentences. Give options, with one recommendation.

## The milestone cycle

Every milestone goes through the steps below. Each step is its own fresh session. The user starts it with:

    Continue rust_kernel: do the next step (see CLAUDE.md).

**In each session:**
1. Read **Status** to find the step.
2. Do only that step.
3. Update Status and commit.
4. Stop.

**The steps:**
1. **Study.**
   - Read the Linux files in the milestone's roadmap row.
   - Write `docs/study/NN-<topic>.md` from `docs/study/TEMPLATE.md`, where NN is the milestone number in two digits.
   - Check every `file:line` citation against `reference/linux`.
   - End by asking the user the note's open questions.
2. **Plan.** Do this once the user has answered.
   - Use superpowers:writing-plans to write `docs/superpowers/plans/<date>-mN-<topic>.md`. Base it on the code as it is now.
   - Split it into parts of 3–5 tasks, with an "Execution in parts" section like the M2 plan's.
   - Give a rough token-cost estimate. For scale, M0 and M1 together took about 26M cached re-read tokens, 0.33M new input and 0.17M output (M0 about 4M / 0.03M / 0.02M, M1 about 22M / 0.30M / 0.15M).
   - Ask the user to review the plan.
3. **Build, one part per session.** Follow the plan's "Execution in parts" rules: superpowers:executing-plans, Native, with a fresh Opus reviewer at the end of each part.
4. **Close.** Do this at the end of the last part's session.
   - Add "what really happened" to the study note.
   - Mark the milestone done in the roadmap.
   - Update `README.md`.
   - Ask whether to push.

## Status

- M0 and M1: done and pushed.
- M2: done (all 3 parts built and reviewed, closed on 2026-11-27) and pushed. The ledger is `.superpowers/sdd/2026-11-25-m2-memory/progress.md` (git-ignored; its rulings and minors are also in `docs/study/02-memory.md`, "What really happened").
- M3: done (all 3 parts built and reviewed, closed on 2026-11-29) and pushed (2026-11-30). The ledger is `.superpowers/sdd/2026-11-27-m3-exceptions/progress.md` (git-ignored; its rulings and minors are also in `docs/study/03-exceptions.md`, "What really happened"). The plan was `docs/superpowers/plans/2026-11-27-m3-exceptions.md`. Each part ended with one Important fix, made with a test that failed first (scenario `sea`, the DAIF policy check, scenario `nested-run`). In Part 1 it was a reviewer Minor that the executor raised to Important.
- M4: step 1, Study, done (2026-11-30). The note is `docs/study/04-processes.md`. Its last table answers the M3 "Decide again before M4" list. It ends with nine open questions (Q1–Q9), each with a recommendation.
- The user answered on 2026-11-30: option A for all of Q1–Q9. The answers are recorded in the note's "Open questions" section.
- M4: step 2, Plan, written (2026-11-30). The plan is `docs/superpowers/plans/2026-11-30-m4-processes.md`: 19 tasks in 5 parts. The user confirmed all 18 "Proposed by Claude" decisions on 2026-12-08.
- M4: step 3, Build Part 1 (Tasks 1–4): done and reviewed (2026-12-08, `65533d9..a7794fb`). The fresh Opus reviewer found no Critical or Important issues; 8 minors are deferred in the ledger `.superpowers/sdd/2026-11-30-m4-processes/progress.md` (git-ignored; keep it until Part 5's review). Kernel stacks are 64 KiB (`THREAD_SHIFT = 16`), the user's choice on 2026-12-08: the debug build's boot uses 46,720 bytes of stack before the MMU is on.
- M4: step 3, Build Part 2 (Tasks 5–8): done and reviewed (2026-12-11, `d42e68c..33a77fe`). Threads and `cpu_switch_to`, EEVDF in `klib`, the run queue and `schedule()`, `do_exit`/`kernel_wait`; PID 1 is `kernel_init`. The fresh Opus reviewer found one Important issue, fixed with a scenario that failed first (`switch-in-irq`: `switch_to` panics on the IRQ stack). 6 minors are deferred in the ledger.
- M4: step 3, Build Part 3 (Tasks 9–12): done and reviewed (2026-12-11, `3003bc6..53c1e03`), pushed. The ELF parser, VMAs and the exec stack in `klib`; `UserPageTable` in `foundation`; user programs are ELF files with `argc`/`argv`. The fresh Opus reviewer found no Critical or Important issues; 8 minors are deferred in the ledger, with notes for Part 4 (first: test a `UserPageTable` dropped while loaded).
- M4: step 3, Build Part 4 (Tasks 13–16): done and reviewed (2026-12-14, `534874a..8905dca`), pushed (2026-12-14). Exec from the kernel (`hello`, `fault`, `undef` run as processes), demand-zero paging, user faults kill only the process, `clone` (fork), `wait4`, `getpid`, `getppid`, `execve`; `run_user`, the user window and `nested-run` are gone. The fresh Opus reviewer found no Critical or Important issues; 9 minors are deferred in the ledger (first, before real hardware: demand-zero executable pages need an I-cache sync).
- M4: step 3, Build Part 5 (Tasks 17–19): done and reviewed (2026-12-16, `646c039..e22377c`). `/init` is PID 1 and ends the boot with `reboot(POWER_OFF)`; the leak self-test; preemption on the way back to EL0, and `sched_yield`; the two-process register test (`spin`). The fresh Opus reviewer found one Important issue: the leak test missed a leak in `exec` (it ran no user-space exec). It was fixed with a mutation that the old test missed and the new one catches. 4 minors are deferred.
- M4: step 4, Close: done (2026-12-16). M4 is done and pushed (2026-12-16). The ledger is `.superpowers/sdd/2026-11-30-m4-processes/progress.md` (git-ignored; its rulings and minors are also in `docs/study/04-processes.md`, "What really happened").
- M5 step 1, Study, done (2026-12-16). [The files study](docs/study/05-files.md) covers the VFS, ramfs, cpio initramfs, file descriptors, pipes and `/dev/console`. It ends with five open questions (Q1–Q5). The user answered on 2026-12-16: option A for all five; the answers are recorded in the note's "Open questions" section.
- M5 step 2, Plan, written (2026-12-16). The plan is `docs/superpowers/plans/2026-12-16-m5-files.md`: 13 tasks in 3 parts. The user confirmed all 18 "Proposed by Claude" decisions on 2026-12-19.
- M5 step 3, Build Part 1 (Tasks 1–5): done and reviewed (2026-12-19, `b874fb0..f9d8f19`), pushed (2026-12-19). The cpio parser, the path walk, the fd slots, the open flags and the pipe ring are in `klib`; `xtask` writes one cpio archive and the kernel embeds it. The fresh Opus reviewer found one Important issue (the path walk could allocate 48 KiB for a path from user code, and panic), fixed. 5 minors are deferred in the ledger `.superpowers/sdd/2026-12-16-m5-files/progress.md` (git-ignored; keep it until Part 3's review).
- M5 step 3, Build Part 2 (Tasks 6–9): done and reviewed (2026-12-22, `676c1ee..41c54b2`), pushed (2026-12-22). The boot archive is unpacked into a ramfs tree, and exec goes through the path walk; open files and `/dev/console` on fds 0–2; `openat`, `read`, `write`, `close` and `dup3` through the fd table; fds across `fork`, `execve` and `exit`; `fstest` and `cat`. The fresh Opus reviewer found no Critical or Important issues. One of its minors was raised to Important and fixed: `fstest` missed a failed exec that loses close-on-exec fds (seen to fail with a mutation). 3 minors are deferred in the ledger.
- M5 step 3, Build Part 3 (Tasks 10–13): done and reviewed (2026-12-23, `68c2255..65c7c98`). Scratch files in `/tmp` and `unlinkat`; pipes, blocking and nonblocking, with a wait queue; the exit test (`pipetest` runs `cat /etc/message` through a pipe); the leak self-test counts files, pipes and scratch storage. The fresh Opus reviewer found no kernel bug and one Important test gap: `pipetest` did not see a pipe end that closes without waking the other side. It was fixed with two mutations that the old test missed and the new one catches. 1 minor is deferred.
- M5: step 4, Close: done (2026-12-23). M5 is done and pushed (2026-12-23). The ledger is `.superpowers/sdd/2026-12-16-m5-files/progress.md` (git-ignored; its rulings and minors are also in `docs/study/05-files.md`, "What really happened").
- M6 step 1, Study, done (2026-12-24). [The busybox study](docs/study/06-busybox.md) covers signals, the terminal, FP/SIMD state, `vfork`, `mmap` and static PIE. It starts with a measurement: which system calls Alpine's static busybox 1.38.0 makes on a real Linux 7.3.9 in QEMU, and what breaks without each one. The user answered its five open questions on 2026-12-24: option A for all. A review of the note was checked and its corrections are in (see "What the review changed").
- M6 step 2, Plan, written (2026-12-24). The plan is `docs/superpowers/plans/2026-12-24-m6-busybox.md`: 23 tasks in 6 parts. It has 24 "Proposed by Claude" decisions that wait for the user's review.
- M6 step 3, Build Part 1 (Tasks 1–5): done and reviewed (2026-12-24, `a8928bc..13109f0`), pushed (2026-12-24). The signal state, the signal frame, the line discipline, the memory-area and `mmap` rules, static PIE in the ELF parser, hard links, the boot command line and the system-call names are in `klib`. The fresh Opus reviewer found no Critical or Important issues. Two of its minors (test gaps in the line discipline) were raised to Important and fixed: three new tests, each seen to fail with a mutation. 5 minors are deferred in the ledger `.superpowers/sdd/2026-12-24-m6-busybox/progress.md` (git-ignored; keep it until Part 6's review), with notes for Tasks 7, 10 and 16.
- The user reviewed the M6 plan's 24 "Proposed by Claude" decisions on 2026-12-24: 21 accepted; 2 (check Alpine's signature), 4 (a memory reserve that can be changed) and 16 (`writev` to a pipe is atomic up to 4,096 bytes) revised, and the plan is updated. Part 1 needs no change.
- The user chose on 2026-12-24 how the two machines work together: code on the Mac, tests on the PC over SSH (see "Machines"). The SSH connection is not set up or tested yet.
- M6 step 3, Build Part 2 (Tasks 6–9): **written and reviewed by reading only; NOT compiled, NOT tested** (2026-12-25, `b1dc8a3..4955d7f`). The user chose on 2026-12-25 to write all of it on the Mac first and test it on the PC afterwards. FP/SIMD registers per program; shared address spaces, `mmap`, `munmap`, `brk` and the memory reserve; the 8 MiB stack, static PIE and `rdinit=`; `vfork`. The fresh Opus reviewer found no Critical issue and one Important one (`vfork` did not check the memory reserve), fixed with a new `memtest` step that nobody has seen fail or pass yet. 3 minors are deferred in the ledger.
- **Open checks on the PC, for Part 2:** (1) the baseline on `8dea528`; (2) `cargo xtask test` on the newest commit: 15 scenarios, 5 `xtask: policy:` lines, and the time of `boot` (its limit is 60 s; `memtest` steps 8–10 use nearly all memory); (3) three experiments, each put back afterwards: without the `tlbi` in `flush_tlb_user_page`, `memtest` step 1 should fail; with `mm_release` before the point of no return, `vforktest` step 3 should fail; without the `CHILD_PAGES` check in `sys_clone`, `memtest` step 10 should fail; (4) Alpine's signature on `busybox-static` (the plan's "Before Part 2").
- M6 step 3, Build Part 3 (Tasks 10–12): **written and reviewed by reading only; NOT compiled, NOT tested** (2026-12-26, `18edd65..a90f0df`), pushed (2026-12-26). The user asked on 2026-12-26 to go on before the PC test. `kill` and the default actions; signal handlers and a checked `rt_sigreturn`; interrupted and restarted calls, `SIGCHLD`, `SIGPIPE`, `rt_sigsuspend`; the test program `sigtest` (18 steps). The fresh Opus reviewer found no Critical issue and two Important ones, both fixed: a handler could run before a deadly signal and block it (new host test), and a host test that would not compile. 3 minors are deferred in the ledger.
- **Open checks on the PC, for Part 3:** (1) `cargo test -p klib` and `cargo xtask test` (still 15 scenarios; `boot` now runs `sigtest`, limit 60 s); (2) the "used greatest stack depth" lines: a `Task` is about 5 KiB now and is built on the stack; (3) the plan's Task 11 step 5: let `parse_frame` accept every `pstate`; `sigtest` step 9 must fail and the child must stay at EL0; put it back.
- M6 step 3, Build Part 4 (Tasks 13–17): **written and reviewed by reading only; NOT compiled, NOT tested** (2026-12-26, `f3b0978..473c930`), not pushed. The user asked on 2026-12-26 to go on before the PC test. File information, directory listing and the working directory; `fcntl`, `O_APPEND`, `writev` and small calls; scenarios that type an answer; the terminal (UART receive interrupt, the thread `ttyd`, line and raw mode, `ioctl`); `ppoll` and `nanosleep`; the test program `ttytest` (10 steps, scenario `tty`). The fresh Opus reviewer found no Critical issue and two Important ones, both lines that clippy would probably refuse; both changed, but clippy has not run. 4 minors are deferred in the ledger.
- **Open checks on the PC, for Part 4:** (1) `cargo test` and `cargo xtask test` on the newest commit: now 16 scenarios, with `tty`; `boot` keeps its 60 s limit; (2) the experiment for the full receive ring: set `RX_SIZE` in `foundation/src/console.rs` to 16, `tty` must still pass; put it back; (3) if `ttytest` step 10 fails on a busy PC, its 100 ms limit is too strict.
- M6 step 3, Build Part 5 (Tasks 18–20): **written and reviewed by reading only; NOT compiled, NOT tested** (2026-12-26, `899c5ef..89899fb`, fixes in `adf7e9b`), not pushed. The user asked on 2026-12-26 to go on, up to M19. Hard links share an inode; `/dev/null`; `cargo xtask fetch-busybox` with a hash check; the exit test (scenario `busybox`). The fresh Opus reviewer found three problems that would each stop the exit test, all fixed: `fstest` did not know `/bin`, the prompt is `~ # `, and `ls` and `poweroff` also call `clock_gettime`, `gettimeofday` and `socket`. These three are allowed by name in the scenario, because Decision 15 leaves clocks out. The user decided on 2026-12-26 that clocks wait for M7, unless the PC tests show that busybox does not work without them. 2 minors are deferred in the ledger.
- M6 step 3, Build Part 6 (Tasks 21–23): **written and reviewed by reading only; NOT compiled, NOT tested** (2026-12-26, `96887fa..7c7a2b8`, fixes in `eac034f`), not pushed. Sessions and process groups; the controlling terminal, Ctrl-C and Ctrl-\ (scenario `busybox-ctrl-c`); the leak self-test covers `vfork`, signals and `mmap`. The fresh Opus reviewer found no Critical issue and one Important one (no test showed that Ctrl-C reaches only the front group), fixed. 3 minors are deferred in the ledger.
- **Open checks on the PC, for Parts 5 and 6:** (1) Alpine's signature (`README.md`, "Check the signature"), then `cargo xtask fetch-busybox`; a wrong hash that starts with `729c916b` is Alpine's other build of the same version; (2) `cargo test` and `cargo xtask test` on the newest commit: 18 scenarios; (3) try `cargo xtask run --busybox` by hand; (4) the three mutations of Task 23 step 5, and one that sends Ctrl-C to the whole session: `ttytest` step 11 must fail; (5) the echo delay (Task 23 step 6).
- M7 step 1, Study, done (2026-12-26). [The study of several CPUs](docs/study/07-smp.md) had six open questions (Q1–Q6). The user answered on 2026-12-26: option A for all; the answers are recorded in the note. **One more requirement from the user, a gate:** the rules for a shared `vfork` address space (parent to child and child to parent), with regression tests, come before any user process runs on a second CPU. See the note's "When may a page table be loaded?".
- **PC round 1** (2026-12-26, commit `da27a0e`, rustc 1.101.0, QEMU 10.2.1; run by the user's Claude session on the PC): the kernel did not compile, so **0 of 18 scenarios ran**. Alpine's signature and the program's hash are checked and right, which closes that open check of Parts 2 and 5. Two compile errors, one host test that was out of date and one clippy lint are fixed on the Mac; round 2 must show it.
- **PC rounds 2 to 7** (2026-12-26, up to `36af444`): **all 18 scenarios pass, three full runs in a row**, with 404 `klib` and 51 `xtask` tests; the M6 exit test is met (`busybox`, `busybox-ctrl-c`). The rounds found one clippy lint, `Arc`'s new name in rustc 1.101 (a policy check), a leak test that took a grown slab for a leak (no leak; it now counts the heap's objects exactly), and a scenario rule that forbade the self-tests' own faults. `boot` takes 36 s; its limit is 120 s now. The least kernel stack left is 35,608 of 65,536 bytes. The baseline on `8dea528` is not needed any more.
- **The experiments** (2026-12-26, `36af444`; `docs/superpowers/experiments/2026-12-24-m6`): nine patches break the kernel on purpose, and each time the right test failed; with a tiny receive ring all 18 scenarios pass. The echo delay is about 0.3 ms alone and 0.4 ms beside a busy program, so wake-up preemption can wait. All "Open checks on the PC" lines above are done, except the user's try by hand (`cargo xtask run --busybox`), which was not reported.
- M6: step 4, Close: done (2026-12-26). **M6 is done.** The ledger is `.superpowers/sdd/2026-12-24-m6-busybox/progress.md` (git-ignored; its rulings and minors are also in `docs/study/06-busybox.md`, "What really happened").
- **How the PC tests run now:** SSH (`oakar-pc`) was never set up. Instead a Claude session on the PC runs them: `/remote-control` on both sides, then `ListAgents` and `SendMessage`. It gets the code from GitHub, only tests, and reports back. Experiments that change source need the user's OK there and a throwaway copy.
- M7 step 2, Plan, written (2026-12-26). The plan is `docs/superpowers/plans/2026-12-26-m7-smp.md`: 14 tasks in 5 parts, for the CPU work only. It has 14 "Proposed by Claude" decisions. The user revised the plan and started Part 1 from that version (2026-12-26). The `vfork` gate is Task 11; Task 12 must not start before it has passed on the PC. The leftovers of M6 (Ctrl-Z, `/proc`, clocks and more) get their own study and plan after Part 5, still inside M7, if the user agrees (Decision 1).
- M7 step 3, Build Part 1 (Tasks 1–4): done, reviewed and tested on the PC (2026-12-26, `eddcba7..9734c42`), pushed (2026-12-26). CPU masks and placement rules in `klib`; the CPU number in `TPIDR_EL1` and per-CPU data; a run queue, flags and a tick per CPU; one CPU reports a panic; the ticket lock in one word; one console message at a time; `schedule()` with a lock held is a panic; barriers between sleeping and waking. The fresh Opus reviewer found no Critical or Important issues. One of its minors was raised to Important and fixed (the expected result of patch 02 was too narrow), and four Linux citations are corrected. 4 minors are deferred in the ledger `.superpowers/sdd/2026-12-26-m7-smp/progress.md` (git-ignored; keep it until Part 5's review), with notes for Tasks 6 and 7.
- **PC round for M7 Part 1** (2026-12-26, commit `f56d558`, run once; 8 CPUs, rustc 1.101.0, QEMU 10.2.1): **all 19 scenarios pass**, with 423 `klib` and 53 `xtask` tests and no warning. The two patches in `docs/superpowers/experiments/2026-12-26-m7` failed in the expected scenarios. The least kernel stack left, seen with patch 01, is 35,560 of 65,536 bytes. No check is open.
- M7 step 3, Build Part 2 (Tasks 5–6): done, reviewed and tested on the PC (2026-12-26, `5ac64e7..4664d37`), pushed (2026-12-26). The boot CPU starts the others with PSCI; each has its own idle thread, IRQ stack and tick; a CPU that comes too late is parked. Interrupts between CPUs ("reschedule", "stop"); a panic stops all other CPUs first and then prints one report; `kernel_thread_on`. New command: `cargo xtask scenario <name> [--times <n>]`. User programs still run on CPU 0 only. The fresh Opus reviewer found no Critical issue and one Important one (no scenario had a CPU that is stuck inside a console message); two of its minors were raised to Important. All three are fixed (scenario `smp-panic-console`). 5 minors are deferred in the ledger, 3 of them for Task 7 and one before Task 12.
- **PC round for M7 Part 2** (2026-12-26, commit `4664d37`; rustc 1.101.0): **all 25 scenarios pass**, with 423 `klib` and 55 `xtask` tests and no warning. The `smp` scenarios were also repeated, 20 times each and all good: `smp` and `smp-late` on `b913d67`, the three panic ones on `4664d37`. Patches 03 to 08 failed as expected. No check is open.
- **Next: M7 step 3, Build Part 3 (Tasks 7–9), in a fresh session.** First read the deferred minors for Task 7 in the ledger.

**Redox side step, outside the milestone cycle — done on 2026-11-27.** The release comparison and its two open questions are in [the Redox overview](docs/study/redox-overview.md). The prerequisite for the M3 study is complete.
- **When:** after M2 closes, before the M3 study (the user chose this on 2026-11-27). The M2 Close session should end by reminding the user to start the Redox session next. If a session is asked for the M3 study while this side step is still open, it should remind the user first.
- **Goal:** one study note, `docs/study/redox-overview.md`. It compares the Redox OS kernel (a Rust microkernel, MIT license) with Linux and with our design. Use `docs/study/TEMPLATE.md` where it fits.
- **Source:** clone `https://gitlab.redox-os.org/redox-os/kernel` into `reference/redox` and pin it to a release tag. `reference/` is git-ignored; never commit it. Read the code, not the website: `doc.redox-os.org` refused automated reads (HTTP 403).
- **Topics:**
  - what runs in the kernel and what runs in user space ("schemes");
  - the ARM64 boot;
  - memory: page tables, the frame allocator and the heap;
  - how `unsafe` code is kept in one place;
  - task switching;
  - system-call entry.
- **For each topic:** say how Linux does it, how we do it (or plan to), and whether we should change anything. Cite `file:line` in `reference/redox` and check every citation.
- **Rules:** we learn from Redox; we don't copy its code. Quote only short excerpts. Our "no crates" rule still holds, even though Redox uses crates.
- **Finish:** commit the note, mark this side step done here, and end by asking the user the note's open questions.
