# M7: experiments that break the kernel on purpose

A test is only worth something if it fails when the kernel is wrong. Each patch here breaks one thing, and the test beside it must notice. They belong to the [M7 plan](../../plans/2026-12-26-m7-smp.md).

Rules: apply a patch only in a throwaway copy on the test PC (`patch -p1 < NN-name.patch`), never in the repository, and never commit the result. Run `cargo xtask test` in each copy. The patches fit the commit that added them; later code may need new ones.

| Part | Patch | What it breaks | What must happen |
|---|---|---|---|
| 1 | `01-lock-held-unnoticed` | `schedule()` does not look at the count of held locks | Scenario `sched-locked` fails: the panic is missing. The kernel goes on with a normal boot, so the error is the 10-second timeout |
| 1 | `02-one-overflow-stack-offset` | The overflow stack's size is not added, so CPU 0 reports from below its own stack | Scenario `stack-overflow` fails, and only that one. Most likely with `BUG: the stack report runs on the wrong stack`; a silent end or a timeout counts too (see below) |
| 2 | `03-no-stop` | A panic sends the other CPUs a wake-up in place of the stop. It still waits for them to stop | `cargo xtask scenario smp-panic` fails: `SMP: failed to stop secondary CPUs 0-1,3` |
| 2 | `04-no-panic-claim` | No CPU ever becomes the one that reports a fatal error | `cargo xtask scenario smp-panic-two` fails. Two CPUs report, so there is a second banner, a `recursive panic`, a CPU that did not stop, or a timeout |
| 2 | `05-no-ipi` | No CPU gets an interrupt from another one | `cargo xtask scenario smp` fails: `smp self-test: CPU 1 took 0 of 100 interrupts` |
| 2 | `06-wait-for-stopped-owner` | The report waits for the console for an hour, not for 100 ms | `cargo xtask scenario smp-panic-console` fails with a timeout, and the log has no report |
| 2 | `07-report-in-open-line` | After the stop, the report goes on in the line that the stopped CPU has left open (the code of `555c49e`) | `cargo xtask scenario smp-panic-console --times 20` fails: the first line of the report comes right after a dot |
| 2 | `08-late-stop` | The first line of the report comes before the stop, and the other CPUs still begin new messages until then | `cargo xtask scenario smp-panic --times 20` fails: a line with `works` is inside the report |
| 3 | `06-no-on-cpu-rule` | A wake-up may send a task to another CPU while the last one still saves its registers | `cargo xtask scenario smp` fails in the forced wake-up test: `the CPU of a wake-up during a switch`, or `another CPU still uses the next thread` |
| 3 | `07-lost-wakeup` | In the wake-up test, a thread looks at its turn first and only then says that it will sleep | `cargo xtask scenario smp --times 20` fails: `no progress: pair ... stands still` |
| 3 | `08-no-pull` | An idle CPU takes no task from another one | `cargo xtask scenario smp` fails: `balance self-test: only CPUs 0 have run a task` |
| 3 | `09-mutex-open` | The mutex never makes anybody wait | `cargo xtask scenario smp` fails: `two threads had the lock at once` |
| 3 | `10-pull-during-switch` | An idle CPU may take a task while the last CPU still saves its registers | `cargo xtask scenario smp` fails in the forced wake-up test: `moves to CPU 1, but still runs on another one` |
| 3 | `11-no-cpu-recheck` | A wake-up does not look again, under the lock, whether the task still belongs to that CPU | `cargo xtask scenario smp` fails in the forced wake-up test: `enqueue of PID ..., which is already queued` |
| 4 | `10-local-tlbi` | An unmap flushes the page only on its own CPU (rule 2), in case 1 of the gate | `cargo xtask scenario gate` fails: `vforksmp: FAIL step 1`, and before it the kernel's line `gate: case 1 ... every step was right ... but CPU 0 still had page P` |
| 4 | `11-local-tlbi-late-unload` | Rules 1 and 2, in case 2 | `cargo xtask scenario gate` fails: `vforksmp: FAIL step 2`, and before it `gate: case 2 ... every step was right ... but CPU 1 still had page P` |
| 4 | `12-late-unload` | A dead process leaves its page table loaded until its last switch (rule 1), in case 3 | `cargo xtask scenario gate` fails: `BUG: page table freed while CPU 0 has it loaded` |
| 4 | `13-late-unload-unchecked` | Rules 1 and 3, in case 3: nobody checks that the freed table is out of use | Only to look at: write down what `cargo xtask scenario gate` does. If it passes, that proves nothing |
| 4 | `14-unload-after-drop` | `do_exit` unloads the table, but only after it has given up its share (rule 1, too late), in every exit | `cargo xtask scenario gate` fails before the first round: `gives up its address space, but CPU 0 still has a user table loaded` |
| 5 | `14-no-reader-mutex` | Each reader of a pipe has a turn of its own, so two readers on two CPUs can take the same bytes | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 2` |
| 5 | `15-no-pos-lock` | Two tasks that share an open file do not wait for each other's position | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 3` |
| 5 | `16-reserve-checked-once` | The floor of free pages is not looked at again when a page is taken; only `fork`, `mmap` and `brk` still check the reserve, before they start | `cargo xtask scenario reserve-smp` fails: `BUG: a user page was taken from the kernel's reserve` |
| 5 | `17-no-wait-for-idle` | The leak self-test counts while other CPUs may still let go of their last task | `cargo xtask scenario boot-smp --times 10`: at least one run fails in the leak self-test. If none does, that is no proof; the next two rows decide |
| 5 | `17-window-only` | Nothing: from the "before" count on, a child of PID 1 that ends on another CPU than 0 waits 50 ms before its last switch | `cargo xtask scenario boot-smp` passes. This is the control for the next row |
| 5 | `17-window-no-wait-for-idle` | Both of the above | `cargo xtask scenario boot-smp` fails: `leak self-test: before 5 runs`, and the counts after them differ |
| 5 | `18-pull-once` | An idle CPU asks only the fullest CPU for a task, and no other one | `cargo xtask scenario smp` fails in the pull self-test |
| 5 | `19-no-file-mutex` | Two writers of one file do not wait for each other | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 4` |
| 5 | `20-read-while-refilled` | One read of a pipe goes on for as long as a writer adds bytes | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 1` |
| 5 | `21-claim-before-stop` | The power-off claims the console before it stops the other CPUs | `cargo xtask scenario smp-panic-off` fails: the report of CPU 1 is missing |
| 5 | `22-fork-misses-a-signal` | `fork` does not look for a waiting signal under the lock of the process tree | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 8` |
| 5 | `23-fork-misses-a-blocked-signal` | A signal to the process group that comes during a `fork`, and that the caller blocks, does not reach the child | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 9`, after 20 seconds of tries |

The three rules are in the head comment of `foundation/src/mm/user_pt.rs`. The patches 10 to 13 break their rules only in the rounds of their own case, so an earlier case cannot fail first. Rule 2 alone also protects case 2; that is why patch 11 takes out both.

The leak self-test runs `smptest` before `/init` does. So with the patches 14, 15, 19, 20, 22 and 23 the line `smptest: FAIL step N` comes from there, and right after it a kernel panic that names `/smptest`. That is the expected failure.

The numbers 06 to 08, 10, 11 and 14 are used twice, because the M7 plan had fixed some names before other parts needed more patches, and 17 has three forms. Always use the full name.

From Part 2 on, run the scenario that the table names, not all of them: `cargo xtask test` stops at the first one that fails, and with patch 04 that may be `smp-panic`.

With patch 02 the report writes over whatever lies below the overflow stacks in `.bss`. That may be the panic's own flags or the console's, and then the panic cannot say anything. Which data lies there is the linker's choice.

**Result for Part 1 (2026-12-26, commit `f56d558`, on the test PC): both did what the table says.**
- Patch 01: `sched-locked` ended with a timeout, and the log has no "scheduling while atomic".
- Patch 02: `stack-overflow` failed with `BUG: the stack report runs on the wrong stack`.
- `cargo xtask test` stops at the first scenario that fails. So "only that one" is seen only for the scenarios before it: 13 for patch 01 and 9 for patch 02.

**Result for Part 2 (2026-12-26, on the test PC): all six did what the table says.** Patches 03 to 05 ran on commit `b913d67`, 06 to 08 on `4664d37`, each one once.
- Patch 03: `SMP: failed to stop secondary CPUs 0-1,3`.
- Patch 04: `recursive panic, powering off`, and no report at all. Another run may end in another way.
- Patch 05: `smp self-test: CPU 1 took 0 of 100 interrupts`.
- Patch 06: a timeout. The last line of the log is the message that never ends.
- Patch 07: failed in run 1 of 20; `Kernel panic - not syncing` comes right after a dot.
- Patch 08: failed in run 1 of 20; seven lines of other CPUs are inside the report, the last one cut off.

**Result for Part 3, first round (2026-12-27, commit `7aa0d84`, on the test PC, each patch once): five of six were noticed.**
- Patch 06: `another CPU still uses the next thread`.
- Patch 07: failed in run 1 of 20; `pair 1 stands still at turn 159`.
- Patch 08: `only CPUs 0 have run a task, with loads [9, 0, 0, 0, 0, 0, 0, 0]`.
- Patch 09: `two threads had the lock at once`; 19,480 turns were counted, not 20,000.
- Patch 10: `PID 18 moves to CPU 1, but still runs on another one`. The CPU that panicked held the lock of a run queue, so three others waited for it with interrupts masked and could not be stopped. The report came all the same.
- **Patch 11 was not noticed: `smp` passed 20 of 20 times.** In that form it also waited a little before the lock, to make the race more likely. By chance the race is too rare, and most of the time it does no harm that can be seen. The forced wake-up test has a third race for it since then, and the patch has no wait any more.
- The pairs that move found 06 and 10, before the forced test had its turn. The forced test comes first now, so it must notice 06, 10 and 11 by itself. The second round checks that.

**Result for Part 3, second round (2026-12-27, commit `c3b4a62`, on the test PC, each patch once): all three were noticed, in the forced wake-up test.** With the first round, all six patches of Part 3 have now been noticed.
- Patch 06: `round 0: the CPU of a wake-up during a switch`; it was CPU 1, not 0.
- Patch 10: `PID 15 moves to CPU 1, but still runs on another one`.
- Patch 11: `enqueue of PID 15, which is already queued`.
- With 06 and 10, CPU 0 could not be stopped. That comes from the test: it holds CPU 0 in the middle of the switch, with interrupts masked.
- Patch 11 gives a compiler warning (`Elsewhere` is never constructed), because it removes the only place that uses it.

**Result for Part 4 (2026-12-27, commit `c132ca7`, on the test PC, each patch once): the four that must be noticed were noticed.** Before that, on the same commit, all 26 scenarios passed, and `gate` passed 50 times in a row.
- Patch 10: `vforksmp: FAIL step 1` in round 1, after `every step was right, parent on CPU 0, child on CPU 1; but CPU 0 still had page P: read gave 1`.
- Patch 11: case 1 passed its 100 rounds. Then `vforksmp: FAIL step 2` in round 1, after `every step was right, child on CPU 1, parent from CPU 0 to CPU 1; but CPU 1 still had page P: read gave 1`.
- Patch 12: cases 1 and 2 passed. Then `BUG: page table freed while CPU 0 has it loaded`.
- Patch 14: `PID 8 gives up its address space, but CPU 0 still has a user table loaded`, in the leak self-test, before the first round.
- **Patch 13, only to look at: `gate` passed.** CPU 0 went on with a page table that was free already, and nothing could be seen, probably because nobody had used those pages again yet. So a pass without the check in `Drop` says nothing about safety. That is the reason for the check.

**Result for Part 5 (2026-12-27, on the test PC): each patch that must be noticed was noticed, one of them only after a fix of the test.** The first round ran on commit `400084c`, each patch once.
- Patch 14-no-reader-mutex: `smptest: FAIL step 2`. Patch 15: step 3. Patch 19: step 4. Patch 20: step 1. Patch 22: step 8. Patch 23: step 9, after 33 seconds.
- Patch 16: `BUG: a user page was taken from the kernel's reserve: 4095 pages are free, 4096 must stay`.
- Patch 18: `pull self-test: CPU 3 takes no task, with loads [0, 3, 2, 0, 0, 0, 0, 0]`.
- Patch 21: the report of CPU 1 is missing; the log goes straight to `reboot: Power down`.
- **Patch 17-window-no-wait-for-idle was not noticed.** `smptest`, the last program before the count, ended on CPU 0. PID 1 is there, too, so the program was always gone completely before PID 1 counted. Since commit `9164712` it ends on another CPU, and the window is 50 ms and not 5.
- The patches 14-no-reader-mutex and 18 give a compiler warning each, because they leave something unused.

The three forms of 17 ran again on `9164712`:
- `17-window-only` passes, as it must.
- `17-window-no-wait-for-idle`: `leak self-test: before 5 runs`. After them 18 pages were missing, and there was one object more in the class of 1,024 bytes. A kernel stack (16 pages) and a `Task` (about 5 KiB, 2 pages) are 18 pages, so this fits one task that is not gone yet.
- `17-no-wait-for-idle` passes 10 of 10 times, on both commits. The race without the window is too rare to see.
