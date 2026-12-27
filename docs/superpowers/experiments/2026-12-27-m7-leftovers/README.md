# M7 leftovers: experiments that break the kernel on purpose

A test is only worth something if it fails when the kernel is wrong. Each patch here breaks one thing, and the test beside it must notice. They belong to the [plan for the M7 leftovers](../../plans/2026-12-27-m7-leftovers.md).

Rules: apply a patch only in a throwaway copy on the test PC (`patch -p1 < NN-name.patch`), never in the repository, and never commit the result. Each patch gets its own copy, freshly unpacked. The patches fit the last commit of their part; later code may need new ones.

| Part | Patch | What it breaks | What must happen |
|---|---|---|---|
| 1 | `01-clock-skew` | The clock of CPU 0 is 1 ms ahead of that of CPU 1, and so on | `cargo xtask scenario boot-smp` fails: `timetest: FAIL step 3`. `boot` passes: with one CPU nobody can see it |
