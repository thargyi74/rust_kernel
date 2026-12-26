# M6: experiments that break the kernel on purpose

A test is only worth something if it fails when the kernel is wrong. Each patch here breaks one thing, and the test beside it must notice. They belong to the [M6 plan](../../plans/2026-12-24-m6-busybox.md).

Rules: apply a patch only in a throwaway copy on the test PC, never in the repository, and never commit the result. The patches fit the commit that added them; later code may need new ones.

| Patch | What it breaks | What must happen |
|---|---|---|
| `01-no-tlb-flush` | An unmapped page stays in the TLB | `memtest: FAIL step 1` |
| `02-early-mm-release` | `execve` wakes the `vfork` parent before it can fail | `vforktest: FAIL step 3` |
| `03-no-reserve-check` | `vfork` may use the kernel's memory reserve | `memtest: FAIL step 10` |
| `04-any-pstate` | `rt_sigreturn` accepts every `pstate` | `sigtest: FAIL step 9`, and no kernel error: the program stays at EL0 |
| `05-small-receive-ring` | Nothing: the receive ring holds 16 bytes, so it is often full | **All scenarios pass** |
| `06-ctrl-c-to-the-session` | Ctrl-C reaches the whole session | Scenario `tty`: `ttytest: FAIL step 11` |
| `07-lost-address-space` | Each `execve` loses one address space | The leak self-test panics; `address_spaces` differs |
| `08-reader-stays-in-queue` | A reader that a signal ended stays in the terminal's queue | The leak self-test panics; `tty_waiters` differs |
| `09-sleeper-stays-in-list` | A sleeper that a signal ended stays in the timer list | The leak self-test panics; `sleepers` differs |
| `10-lost-8-bytes` | Each `getpid` loses 8 bytes | The leak self-test panics; the first number of `objects` differs |
| `11-measure-echo-delay` | Nothing: it prints the time from a key's interrupt to its echo | Numbers for the ledger (Task 23, step 6) |

**Result (2026-12-26, commit `36af444`, on the test PC): all eleven did what the table says.**

Patches 05 and 06 need `cargo xtask test`. The others show in a normal boot, `cargo xtask run`. Patch 04 also makes a host test fail, which is right.
