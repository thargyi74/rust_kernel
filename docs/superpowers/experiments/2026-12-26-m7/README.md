# M7: experiments that break the kernel on purpose

A test is only worth something if it fails when the kernel is wrong. Each patch here breaks one thing, and the test beside it must notice. They belong to the [M7 plan](../../plans/2026-12-26-m7-smp.md).

Rules: apply a patch only in a throwaway copy on the test PC (`patch -p1 < NN-name.patch`), never in the repository, and never commit the result. Run `cargo xtask test` in each copy. The patches fit the commit that added them; later code may need new ones.

| Part | Patch | What it breaks | What must happen |
|---|---|---|---|
| 1 | `01-lock-held-unnoticed` | `schedule()` does not look at the count of held locks | Scenario `sched-locked` fails: the panic is missing. The kernel goes on with a normal boot, so the error is the 10-second timeout |
| 1 | `02-one-overflow-stack-offset` | The overflow stack's size is not added, so CPU 0 reports from below its own stack | Scenario `stack-overflow` fails, and only that one. Most likely with `BUG: the stack report runs on the wrong stack`; a silent end or a timeout counts too (see below) |

With patch 02 the report writes over whatever lies below the overflow stacks in `.bss`. That may be the panic's own flags or the console's, and then the panic cannot say anything. Which data lies there is the linker's choice.

**Result for Part 1 (2026-12-26, commit `f56d558`, on the test PC): both did what the table says.**
- Patch 01: `sched-locked` ended with a timeout, and the log has no "scheduling while atomic".
- Patch 02: `stack-overflow` failed with `BUG: the stack report runs on the wrong stack`.
- `cargo xtask test` stops at the first scenario that fails. So "only that one" is seen only for the scenarios before it: 13 for patch 01 and 9 for patch 02.
