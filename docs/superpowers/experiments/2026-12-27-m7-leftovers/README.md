# M7 leftovers: experiments that break the kernel on purpose

A test is only worth something if it fails when the kernel is wrong. Each patch here breaks one thing, and the test beside it must notice. They belong to the [plan for the M7 leftovers](../../plans/2026-12-27-m7-leftovers.md).

Rules: apply a patch only in a throwaway copy on the test PC (`patch -p1 < NN-name.patch`), never in the repository, and never commit the result. Each patch gets its own copy, freshly unpacked. The patches fit the last commit of the plan.

| Part | Patch | What it breaks | What must happen |
|---|---|---|---|
| 1 | `01-clock-skew` | The clock of CPU 0 is 1 ms ahead of that of CPU 1, and so on | `cargo xtask scenario boot-smp` fails: `timetest: FAIL step 3`. `boot` passes: with one CPU nobody can see it |
| 1 | `02-readv-in-a-loop` | `readv` makes one read for each piece | `cargo xtask scenario boot` fails with a timeout: `pipetest` waits for ever in step 14. The leak self-test runs `pipetest` first, so the log ends before its line |
| 1 | `03-sendfile-without-a-position-lock` | One step of `sendfile` does not keep the position of the input | `cargo xtask scenario boot-smp` fails: `smptest: FAIL step 10`, most likely in the leak self-test, which then panics |
| 1 | `04-sendfile-locks-as-given` | `sendfile` takes the lock of the input first and then that of the output, in place of the lower address first | `cargo xtask scenario boot-smp` fails: two programs wait for each other in `fstest` step 29. After 20 seconds it says `fstest: FAIL step 29`: in the leak self-test, which then panics, or in the loud `fstest` later. In the second case the boot never ends, because the two programs still wait |
| 1 | `05-no-directory-limit` | There may be any number of directories in `/tmp` | `cargo xtask scenario boot` fails: `fstest: FAIL step 31`, in the leak self-test, which then panics |
| 1 | `06-dead-directory-in-use` | Nobody looks whether a directory was removed: new files can be made in it | `cargo xtask scenario boot` fails: `fstest: FAIL step 30`, in the leak self-test, which then panics |
| 2 | `07-continue-leaves-the-stop` | `SIGCONT` does not remove a stop signal that still waits | `cargo xtask scenario boot-smp` fails: `sigtest: FAIL step 26`, in the leak self-test, which then panics. `boot` fails in the same way: with one CPU the child sees both signals only after the parent has sent them |
| 2 | `08-orphans-stay-stopped` | An exit does not look at the groups that it orphans | `cargo xtask scenario boot` fails: `sigtest: FAIL step 27`, in the leak self-test, which then panics |
| 2 | `09-sleep-starts-again` | A sleep that a stop has interrupted starts again with its whole time | `cargo xtask scenario boot` fails: `timetest: FAIL step 6` |
| 2 | `10-check-before-the-locks` | A read checks whether the program is in front, frees both locks, and only then takes them again for the line | `cargo xtask scenario tty-race` fails: `ttytest: FAIL step 1`, because the reader gets a line that is not for it |
| 2 | `11-no-second-check` | A read checks this only before its first sleep | `cargo xtask scenario tty` fails: `ttytest: FAIL step 13`. The program that fell behind gets the line, or it never stops |
| 3 | `12-old-text` | An open file of `/proc` asks for its process only when it makes a text, and not when it has one | `cargo xtask scenario boot` fails: `proctest: FAIL step 5`, in the leak self-test, which then panics |
| 3 | `13-open-file-keeps-its-rights` | An open file of `/proc` does not ask whether the reader may see the process | `cargo xtask scenario proc-hidden` fails: `proctest: FAIL hidden step 3`. `boot` passes: there everybody may see all |

Two more patches break nothing and only watch. They look for the cause of two hangs of `busybox-ctrl-c`: once after a Ctrl-Z (commit `4be75ee`), and once after a Ctrl-\\ (`942862c`, with another script).

| Patch | What it shows | What must happen |
|---|---|---|
| `14-say-when-a-vfork-child-stops`, for `4be75ee` | A line `experiment 14` when a program is about to stop before its exec, while its `vfork` parent waits for it | `cargo xtask scenario busybox-ctrl-c --times 40` on `4be75ee`: a run hangs if, and only if, its log has this line. A hang without the line has another cause |
| `15-say-who-sleeps`, for `942862c` or later | If no program has written anything for 20 seconds after a Ctrl-Z or a Ctrl-\\: what every process does, which signals wait, and which group got the key. Then it panics | `cargo xtask scenario busybox-ctrl-c --times 40`: a run that hangs ends with `experiment 15: the report is complete`. A hang without any report means that the CPU takes no interrupts any more |

Patch 15 found the cause after a Ctrl-\\ in its first run: the key reached the right program, and that program ignored `SIGQUIT` at that moment. It was still busybox's shell, before its `exec sleep`. The shell ignores this signal, and sets it back only just before it starts a program (`shell/ash.c` of busybox 1.38.0, `setsignal`). Linux drops an ignored signal, too (`kernel/signal.c:80-105`). So the script was wrong, and not the kernel. Later commits press the key only when `cat` has printed something itself.
