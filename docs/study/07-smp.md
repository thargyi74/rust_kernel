# 07: Several CPUs

**Linux reference:** v7.3 (`c03c1a14507d`), in `reference/linux`

**Scope:** the M7 path. Start the other CPUs, give each one its own data and run queue, and let them send interrupts to each other. M7 is done when `-smp 4` boots all CPUs and the M4–M6 tests pass under load.

**State of our code when this was written (2026-12-26):** M6 Parts 2 to 6 are written, but not compiled or tested. This note was written from reading only. See question 1.

## Files read

- `arch/arm64/kernel/head.S:355-406`: the first instructions of a second CPU
- `arch/arm64/kernel/smp.c:113-276`, `:682-820`, `:994-1056`, `:1182`, `:1216-1300`: starting a CPU, finding the CPUs, interrupts between CPUs, stopping them all
- `arch/arm64/kernel/psci.c:25-46`, `drivers/firmware/psci/psci.c:217-232`: the firmware call that turns a CPU on
- `kernel/smp.c:1116-1134`, `init/main.c:1658-1668`: when in the boot this happens
- `include/linux/percpu-defs.h`, `mm/percpu.c:3312-3330`, `arch/arm64/include/asm/{percpu.h,current.h}`: per-CPU data
- `drivers/irqchip/irq-gic.c:334-372`, `:415`, `:487-526`, `:820-854`: the GICv2 with several CPUs
- `kernel/sched/core.c:1195-1241`, `:3631`, `:3929`, `:4079-4090`, `:4274-4416`, `:5088-5116`, `:5230-5265`, `:5341`: run queues, wake-ups on another CPU, the end of a switch
- `kernel/sched/fair.c:9181`, `:9925`, `:11122`, `:13734`, `:14856`, `:15031`: where a task runs, and balancing
- `arch/arm64/mm/context.c:215-271`, `arch/arm64/include/asm/tlbflush.h:360-383`: address spaces and the TLB
- `kernel/time/tick-common.c:51-88`: who counts `jiffies`

## How Linux does it

### Starting a CPU

1. `of_parse_and_init_cpus()` (`smp.c:682`) reads the `/cpus` nodes of the device tree. Each has a hardware number (`reg`, the MPIDR) and an `enable-method` (`cpu_ops.c:68`). For QEMU `virt` that is `psci`. CPU numbers 0, 1, 2… are Linux's own; a table maps them to hardware numbers.
2. Late in the boot, when PID 1 already runs, `kernel_init_freeable()` calls `smp_prepare_cpus()` and `smp_init()` (`init/main.c:1658`, `:1667`). `smp_init()` makes an idle thread for each CPU and starts them one after the other (`kernel/smp.c:1116-1125`).
3. `__cpu_up()` (`smp.c:113`) stores the idle task in `secondary_data`, asks the firmware (`cpu_psci_cpu_boot()` → `psci_0_2_cpu_on()`, `psci.c:230`) and waits up to 5 seconds.
4. The new CPU starts at `secondary_entry` (`head.S:355`) with the MMU off. It sets up the CPU and turns the MMU on with the same page tables (`:361-376`), then the vectors, its stack and its current task (`:382-403`).
5. `secondary_start_kernel()` (`smp.c:197`) turns on its part of the GIC and its timer (`notify_cpu_starting`), reports itself online, unmasks interrupts and enters the idle loop.

**A trap:** with the MMU off, the new CPU does not see what lies only in another CPU's cache. Linux reads `secondary_data` only after the MMU is on. The one word that is written with the MMU off gets its own cache care (`head.S:437-443`). QEMU models no caches, so no test of ours can catch a mistake here.

### Per-CPU data

- `DEFINE_PER_CPU` puts a variable into its own linker section (`percpu-defs.h:108`). At boot Linux makes one copy of the section for each CPU (`mm/percpu.c:3312-3330`).
- `TPIDR_EL1` holds this CPU's offset (`asm/percpu.h:15-22`), so "my copy" is one addition. `SP_EL0` holds the running task while the CPU is in the kernel (`asm/current.h`).
- A thread that can be preempted may move to another CPU between two instructions. So Linux turns preemption off around most uses.

### Interrupts between CPUs

- The GIC sends interrupts 0–15 from one CPU to others. Linux uses them for: "look at your scheduler", "call this function", "stop" and a few more (`do_handle_IPI`, `smp.c:994`).
- The sender does a `dmb ishst` before the write to the GIC (`irq-gic.c:842`). The receiver does an `smp_rmb()` after the read (`:358`). Without them the receiver may see the interrupt before the data.
- The acknowledge register also gives the sender's number, and it must go back unchanged at the end (`:360-367`).
- GICv2 knows 8 CPUs at most (`:118`). The number that the GIC uses for a CPU is read from the GIC itself (`gic_get_cpumask`, `:415`).

### Scheduling

- Each CPU has a run queue with its own lock. The running task of CPU 2 is only ever changed by CPU 2.
- **The hand-off.** `schedule()` keeps the run-queue lock across the switch. The next task releases it (`core.c:5230-5265`). So nobody can take the old task while its registers are being saved.
- **`on_cpu`.** This flag is set before a task runs, and cleared as the very last step after a switch away from it (`prepare_task` and `finish_task`, `core.c:5088-5113`). A wake-up on another CPU must not queue the task before that. It either gives the job to the CPU that is still switching (`ttwu_queue_wakelist`, `:4079`) or waits (`:4414`).
- **A wake-up** picks a CPU (`select_task_rq`, `:3631`): the old one if it is idle, or an idle one near it (`fair.c:9181`). Then `resched_curr()` sets a flag there, and sends an interrupt if that is another CPU (`core.c:1195-1237`).
- **Balancing.** A CPU that becomes idle takes tasks from a busy one (`sched_balance_newidle`, `fair.c:14856`). A timer does the same now and then (`:15031`).

### Address spaces

- Each address space has a number, the ASID. The TLB keeps the entries of many at once, so a switch flushes nothing (`context.c:215-271`).
- When a page is unmapped, `tlbi …is` tells every CPU (`tlbflush.h:382`).

### Time and panic

- Every CPU has its own timer interrupt. Only one of them counts `jiffies` (`tick_do_timer_cpu`, `tick-common.c:51`, `:88`).
- `panic()` stops the others with an interrupt, then waits up to a second for them (`smp.c:1216-1266`).

## Key data structures

- `struct secondary_data` (`asm/smp.h:90`): the idle task for the CPU that starts now. The starting CPU owns it; only one CPU starts at a time.
- `struct rq` (`kernel/sched/sched.h`): one CPU's run queue. Its lock may be taken by any CPU.
- `task_struct.on_cpu` and `on_rq`: "its registers are in use" and "it is queued". These are two different facts, and most scheduler races come from mixing them up.
- `gic_cpu_map[8]` (`irq-gic.c:119`): our CPU number → the GIC's bit.

## Engineering techniques worth stealing

- **One owner for each piece of data.** Most per-CPU data needs no lock, because only one CPU writes it.
- **Let the busy CPU finish the job.** A wake-up of a task that is still switching away goes to that CPU. Nobody waits in a loop.
- **Start one CPU at a time, with a time limit.** A CPU that does not come up gives a message, not a hang.
- **Order first, then ring the bell:** data, barrier, interrupt.

## What breaks in our code with a second CPU

I went through every `static` and every comment that says "one CPU".

| Where | What goes wrong | What it needs |
|---|---|---|
| `foundation/src/task.rs:97-99` `CURRENT`, `LAST` | Each CPU runs another thread | Per CPU |
| `foundation/src/task.rs:59` `Sync for Thread` | Two CPUs could load or save one thread's registers at the same time | An `on_cpu` flag that `foundation` checks itself |
| `kernel/src/kernel/sched/core.rs:78-85` `RQ`, `NR_QUEUED`, `NEED_RESCHED` | One queue for all; the flag reaches the wrong CPU | Per CPU, and an interrupt for another CPU |
| `sched/core.rs` `schedule()` | It releases `RQ` **before** the switch. Another CPU may then run the old task while its registers are still being saved | See "The end of a switch" below |
| `foundation/src/mm/user_pt.rs` `LOADED` and `Drop` | It knows only one loaded table | Per CPU, and the rule below |
| `foundation/src/irq.rs:110-111` IRQ stack; `entry.rs:310` overflow stack | Two CPUs on one stack | Per CPU |
| `foundation/src/arch/aarch64/traps.rs:30-33` `FATAL`, `DIE_COUNTER`; `kernel/src/kernel/panic.rs:16` | Plain load and store: two CPUs can both be "first" | Real atomic swaps, and "stop the others" |
| `kernel/src/time/tick_common.rs:23-25` `JIFFIES`, `NEXT` | Each timer would count | `NEXT` per CPU; only CPU 0 counts `JIFFIES` |
| `kernel/src/kernel/softirq.rs` `PENDING` | Load and store race; and it asks the wrong CPU for a `schedule()` | Per CPU |
| `foundation/src/console.rs:47-52` receive ring | One writer and one reader, but now on two CPUs | `Release` and `Acquire` |
| `foundation/src/console.rs` output | It takes no lock: lines from two CPUs mix | A lock that `panic` may pass by |
| `kernel/src/kernel/pid.rs:18`, `exit.rs:36`, `fs/inode.rs` link and number counters | Two CPUs get the same PID or number, or lose a count | Atomic adds, or the lock that is already there |
| `kernel/src/fs/pipe.rs:135-147` | Two readers `peek` the same bytes, then both `consume` | A sleeping lock |
| `kernel/src/fs/file_table.rs:83` position | Two readers of one open file get the same bytes | A sleeping lock (Linux `f_pos_lock`, `fs.h:1273`) |
| `foundation/src/sync/spinlock.rs` `try_lock` | After 65,535 turns on another CPU it could give a second guard | One `AtomicU32`, as Linux has |
| `foundation/src/arch/aarch64/mod.rs` `sync_icache` | `ic iallu` cleans this CPU only | `ic ialluis` |
| `kernel/src/kernel/sched/selftest.rs` leak test | It counts pages while another CPU may still be ending a task | Wait until the other CPUs are idle |

**What is already right:** the locks spin with the correct orderings; the flush of kernel addresses already reaches every CPU (`tlbi vaae1is`); our kernel is not preemptible, so code keeps its CPU until it calls `schedule()`.

**The policy check** `no read-modify-write outside SpinLock` (`xtask/src/policy.rs`) must change. Swaps and atomic adds become right in a few named places.

### The end of a switch

A Rust guard cannot cross `cpu_switch_to`, so we cannot hand the lock over as Linux does. My proposal:

1. Each `Thread` gets `on_cpu`. `switch_to(next)` swaps it to true with `Acquire`. If it was true already, that is a bug, and it panics. `finish_task_switch` stores false with `Release` as its last step.
2. A wake-up looks at the flag under the run-queue lock. If the task is still switching away, it is queued on **that same CPU**. That CPU cannot pick it before its own switch is complete.
3. A CPU that looks for work takes only tasks whose flag is false.

**Why not simply wait for the flag in `switch_to`?** Two CPUs could each wait for the task that the other one is leaving, forever. With rule 2 nobody waits.

The check is in `foundation`, so a scheduler bug gives a panic and never two CPUs on one stack.

### When may a page table be loaded?

`schedule()` loads the next task's table, or the kernel's own, and that flushes this CPU's TLB. So a user table is normally loaded only on the CPU that runs its process. Threads do not exist yet. The one case of two processes in one address space is `vfork`, and there the simple picture is wrong in three places. On one CPU all three are fine.

1. **Parent to child.** `sys_clone` calls `wake_up_new_task` first, and the parent goes to sleep after that (`kernel/src/kernel/fork.rs`). On two CPUs the child can run, unmap a page and exit before the parent sleeps. `wait_for_vfork_done` then returns without a `schedule()`. The parent's CPU never flushed, so it can still use the page that the child gave back. (The first version of this note missed this one. The user asked for both directions on 2026-12-26.)
2. **Child to parent.** `do_exit` drops the child's share of the address space and wakes the parent. The table stays loaded on the child's CPU until the child calls `schedule()`. The parent may already run elsewhere and unmap a page. If it then comes back to that CPU, `activate()` sees "already loaded" and flushes nothing.
3. **The parent is killed while the child goes on.** The parent drops its share, with the table still loaded on its CPU. If the child then calls `execve`, it is the last user, and it frees the table. `UserPageTable::drop` looks only at its own CPU, so another CPU could still walk freed pages.

`execve` itself is right: it loads the new table before it drops the old space and wakes the parent.

**The rules for M7:**

- **A task gives up its share only after its CPU has unloaded the table.** `do_exit` loads the kernel's table first, for every process and not only after `vfork`. This closes cases 2 and 3.
- **An unmap tells every CPU:** `tlbi vale1is` in place of `vale1` in `flush_tlb_user_page`. This closes case 1.
- **`foundation` checks it.** The record of the loaded table is kept per CPU, and `UserPageTable::drop` panics if any other CPU still has this table. A mistake in the kernel is then a clear stop, and never a use of freed memory.

**This is a gate (the user's requirement, 2026-12-26):** no user process runs on a second CPU before these rules are built and their tests pass. The tests, each many times, with parent and child held on different CPUs by a test hook:

- the child unmaps a page and exits at once; then a `read` by the parent into that page must give `-EFAULT`;
- the child exits; the parent unmaps a page and moves to the child's CPU; the same check;
- the parent is killed, and the child then calls `execve`; the leak test's counts must not change.

Each test must be seen to fail once with its fix taken out. QEMU keeps a TLB for each CPU, so I expect the first two to catch an old entry, but only those experiments can show it.

## Our Rust design and why it differs

| Linux | Ours | Why |
|---|---|---|
| Any number of CPUs | 8 at most (`NR_CPUS`), tested with 4 | GICv2's own limit |
| Per-CPU linker section, copied at boot | `PerCpu<T>`: an array with one entry per CPU, padded to a cache line, indexed by the CPU number in `TPIDR_EL1` | No raw pointer arithmetic, and it works in `const` |
| Preemption off around per-CPU access | Nothing to do | Our kernel is not preemptible. An interrupt handler and the code below it on the same CPU still need the old rules |
| CPU hotplug states | CPUs start once and never stop, except in a panic | Not needed |
| `secondary_data.task` | The same idea: the idle thread's stack, plus the table addresses, cleaned to memory before `CPU_ON` | The new CPU has no stack and no MMU |
| 8 kinds of interrupt between CPUs | 2: "reschedule" and "stop" | Nothing needs "call this function" while user tables stay on one CPU |
| Lock handed across the switch | `on_cpu` with the three rules above | A guard cannot cross the switch |

**The order of the work, with a test for each step:**

1. Per-CPU data and the race fixes, still with one CPU. All old scenarios must pass.
2. Start the CPUs, each in its idle loop. New scenario `smp`: "4 CPUs online"; and a panic on one stops all.
3. A run queue for each CPU and wake-ups across CPUs, with kernel threads only.
4. Sleeping locks for files and pipes.
5. **The gate:** who may have an address space loaded, with the three `vfork` tests above.
6. User processes on every CPU, and idle CPUs that take work.
7. Load tests: the M4–M6 tests in several copies at once, with `-smp 4`, many times.
8. The leftovers of M6 (question 6).

**What our tests cannot show.** The test PC has an x86 processor. QEMU runs ARM code there with x86's stricter memory order. A missing barrier may never show up. Races between locks do show up, if the tests run long enough. So each ordering needs a written reason in the code, and a review.

## Open questions

The user answered on 2026-12-26: option A for all six questions, with one more requirement: the `vfork` rules above come before any user process runs on a second CPU. All open M6 checks on the PC come before the plan for M7, too. Correctness and isolation come first; scheduling, ASIDs and preemption are improved later, from measurements.

1. **Do we build M7 before M6 has run on the PC?**
   - **A (recommended).** No. First M2 to M6 pass on the PC, then we plan and build M7. Today 18 tasks (6 to 23) have never been compiled. A second CPU makes every bug harder to find, and we could not tell an old bug from a new one.
   - B. Plan M7 now, build it after the PC test.
   - C. Write M7 on the Mac too, untested.
   - **Answer (user, 2026-12-26): A.**
2. **Where does a task run?**
   - **A (recommended).** A new task goes to the CPU with the fewest tasks. A wake-up goes to the task's last CPU if that is idle, else to an idle one, else to the last one. A CPU with nothing to do takes a task from the fullest one.
   - B. The same, and also a timer that balances busy CPUs.
   - C. One run queue for all CPUs. It is the simplest, but the roadmap says one for each.
   - **Answer (user, 2026-12-26): A.**
3. **How do we protect a pipe and a file position across a user copy?**
   - **A (recommended).** A small sleeping `Mutex` in the kernel, with our wait queue. Linux does the same.
   - B. Take the bytes out first, then copy them. Simpler, but a bad address loses data.
   - **Answer (user, 2026-12-26): A.**
4. **TLB: do we build ASIDs now?**
   - **A (recommended).** No. Keep the full flush at each switch, with the rules above. Measure the cost first.
   - B. Yes, now.
   - **Answer (user, 2026-12-26): A.**
5. **Kernel preemption?**
   - **A (recommended).** Not in M7. The kernel keeps its CPU until it sleeps or returns.
   - B. Yes, with a preempt count in every lock.
   - **Answer (user, 2026-12-26): A.**
6. **You moved some M6 leftovers to M7** on 2026-12-24: Ctrl-Z ("stop"), `readv`, `sendfile`, `lseek`, `mkdir`, `/dev/tty`, `/proc` and clocks.
   - **A (recommended).** They become their own last parts of M7, after the CPUs work. They do not depend on several CPUs.
   - B. They become a small milestone of their own.
   - C. They come first, before the CPUs.
   - **Answer (user, 2026-12-26): A.**

## What really happened (CPU parts, built and tested 2026-12-26 to 2026-12-27)

The leftovers of M6 (question 6) came after this; they are in [07-leftovers.md](07-leftovers.md), and M7 is closed. This section is about the CPUs, Parts 1 to 5 of [the plan](../superpowers/plans/2026-12-26-m7-smp.md).

Programs now run on 1 to 8 CPUs. On the test PC all **34 scenarios** pass, with 429 tests in `klib` and 59 in `xtask`. A full run takes about 9 minutes; M6 had 18 scenarios. The scenarios for several CPUs were also repeated: `gate` 50 times and later 30 more, `load` 25 times, `boot-smp` and `tty-load` 20 times, `smp` 50 times. None of these runs failed.

**What the reviews found.** A fresh Opus reviewer read each part before its PC round:
- Part 1 (per-CPU data, locks): nothing important. The expected result of one experiment was too narrow.
- Part 2 (CPU start, interrupts between CPUs, panic): no scenario had a CPU that is stuck inside a console message.
- Part 3 (tasks on every CPU, the sleeping `Mutex`): no test let tasks change their CPU freely.
- Part 4 (the `vfork` gate): the gate did not notice an exit that unloads its page table too late.
- Part 5 (programs on every CPU, load): a signal to a process group could miss a child that was just being made, if the forking program blocked the signal. This was a real kernel bug: in Linux the child gets the signal. Also one line that clippy refuses.

**What the PC found.** No wrong behaviour of the kernel, but three weak or wrong tests:
1. In Part 3 a patch that breaks a wake-up was not noticed. The race is forced now.
2. In Part 5 the busybox test read the columns of `ls`, and new programs had moved them. It asks for one name in a line now.
3. In Part 5 the leak self-test did not notice that it no longer waits for the other CPUs. `smptest` had ended on CPU 0, where PID 1 counts, and there everything is over before the count. It ends on another CPU now, and the experiment sees that the memory of one task is not back yet.

The third one came from a test step that was added after the review. **What we learned:** an experiment that is not noticed says as much as a test that fails. Without the patches, all tests were green and one of them proved nothing.

**The experiments:** 31 [patches](../superpowers/experiments/2026-12-26-m7/README.md). Each one that must be noticed has been noticed in the end. Three passed: one is a control that must pass, and for the other two a pass proves nothing (13 and `17-no-wait-for-idle`).

**Where we differ from Linux on purpose:**
- Only an idle CPU takes tasks from others. There is no timer that balances busy CPUs.
- There is no wake-up preemption and no kernel preemption, and there are no ASIDs.
- A `fork` that finds a waiting signal starts again after it, for every signal. Linux does it only if the caller must die, and gives other group signals to the child.
- One read of a pipe gives at most what is there at its first look.
- The sleeping `Mutex` does not hand itself to the next waiter, so a waiter can lose its turn several times.
- Only CPU 0 runs the timers of sleeping programs.

**Before later milestones:**
- **Before real hardware:** a page that a program executes needs an instruction-cache flush, now on every CPU. QEMU has no caches and a stricter memory order than ARM, so no test sees such a mistake.
- **Before an interactive desktop:** wake-up preemption (see the numbers below).

**Small issues that we did not fix (minors):**
- The policy check allows atomic read-modify-writes by the name of the function. A new caller that runs with the MMU off would pass.
- `cargo xtask test` runs clippy without the test features, so their code is only compiled.
- `set_cpus_allowed_current` on an idle task does not panic if the mask holds its CPU, although its comment says that it panics.
- A few old comments are out of date (`irq.rs`, `init/main.rs`, `xtask/src/main.rs`), and three test programs have a double empty line.

## The numbers (CPU parts, measured 2026-12-27)

Measured with `cargo xtask measure --smp <n>` on commit `400084c`, on the test PC: an x86 PC with 8 CPUs, Ubuntu under WSL 2, QEMU 10.2.1 `virt`, `cortex-a72`, 512 MiB, rustc 1.101.0. **QEMU imitates the ARM CPU in software, and the kernel is a debug build without optimization.** So the numbers can be compared with each other, but not with a real machine. A look at the counter takes about 0.3 µs by itself.

Each cell is the median / the 95th percentile / the maximum, in µs. Medians and percentiles are right to about 6%; the maximum is exact. "Alone" is `smptest measure`, one operation at a time. "Load" is `loadtest`, eight lanes of test programs.

| Alone | 1 CPU | 2 CPUs | 4 CPUs | Samples (1, 2, 4 CPUs) |
|---|---|---|---|---|
| Switch with another page table | 70 / 111 / 304 | 86 / 188 / 698 | 98 / 254 / 1,061 | 8,452, 16,792, 15,494 |
| – of it: page table and TLB flush | 4.6 / 7.4 / 83 | 5.6 / 15 / 116 | 6.6 / 17 / 314 | the same |
| Lock of a run queue | 1.7 / 2.7 / 69 | 1.8 / 4.8 / 258 | 1.9 / 8.2 / 405 | 69,760, 148,927, 154,206 |
| Wake-up on the same CPU | 197 / 360 / 3,904 | 221 / 492 / 4,756 | 229 / 688 / 4,681 | 4,356, 4,323, 4,304 |
| Wake-up on another CPU, idle | – | 188 / 328 / 816 | 213 / 426 / 932 | –, 3,575, 2,940 |
| Wake-up on another CPU, busy | – | 1,704 / 2,359 / 3,767 | 3,670 / 3,932 / 4,287 | –, 404, 403 |
| Signal to a program that is busy on another CPU | – | 539 / 2,401 / 3,366 | 760 / 1,642 / 2,652 | –, 200, 200 |
| A program reads 64 pages right after a switch | 23 / 25 / 393 | 23 / 52 / 963 | 23 / 54 / 289 | 2,000 each |
| – and once more | 5.0 / 5.2 / 59 | 5.1 / 11 / 135 | 5.1 / 12 / 326 | 2,000 each |

| Load | 1 CPU | 2 CPUs | 4 CPUs | Samples (1, 2, 4 CPUs) |
|---|---|---|---|---|
| Switch with another page table | 139 / 221 / 911 | 127 / 229 / 1,707 | 164 / 393 / 4,882 | 18,290, 29,040, 32,719 |
| Lock of a run queue | 1.6 / 4.1 / 253 | 1.6 / 4.6 / 1,732 | 2.0 / 9.2 / 2,834 | 290,450, 675,180, 751,252 |
| Wake-up on the same CPU, busy | 754 / 19,923 / 85,612 | 655 / 9,961 / 56,256 | 754 / 8,913 / 41,436 | 5,418, 6,016, 2,316 |
| Wake-up on another CPU, idle | – | 328 / 786 / 15,186 | 295 / 852 / 35,667 | –, 346, 4,934 |
| Wake-up on another CPU, busy | – | 1,901 / 11,534 / 52,990 | 1,507 / 8,389 / 52,114 | –, 4,976, 5,547 |
| Time of the whole test | 52.3 s | 42.2 to 43.2 s (3 runs) | 37.4 to 40.5 s (3 runs) | 1, 3, 3 |

With one CPU `loadtest` skips 20 of its 180 programs, because `smptest` needs two. So its 52 seconds are for less work, and the three times are not an exact comparison. We did not look for the reason why four CPUs are only a little faster than two.

**What they say about ASIDs (question 4): not urgent.** The flush is about 7% of a switch. More time goes later, when the program fills the TLB again: about 18 µs for 64 pages. Together that is a quarter to a third of a switch here, for a program that uses 64 pages. An optimized kernel would make the rest of the switch smaller and so this part larger. So measure again with an optimized build, or on real hardware, before building ASIDs.

**What they say about wake-up preemption: this is the first thing to improve.** On an idle CPU a woken program runs after 0.2 ms. On a busy one it waits for that CPU's next tick, up to 4 ms, and under load for its turn in the queue, too. A desktop that must answer to keys needs better. Linux interrupts the running program if the woken one should go first. M6 found that the echo of a key takes only 0.4 ms beside a busy program, but there the kernel's own thread does the work.

**Signals:** none of the 400 signals in the table, to a program that was busy on another CPU, took 4 ms. So no extra interrupt for signals is needed now (the plan's Decision 12).

**The outliers, and what we know about them:**
- **A round trip between two busy CPUs** takes 4.0 ms with 2 CPUs and 7.7 to 8.0 ms with 4 (3 runs each). Both are whole ticks of 4 ms. Each CPU starts its own tick when it starts, and the distance between two CPUs' ticks then stays the same. If the ticks are well apart, the way there and the way back together wait for one period. If they come at almost the same time, each way waits for a whole one. The times of the single wake-ups fit this: 1.7 and about 2.4 ms with 2 CPUs, 3.7 to 3.9 ms with 4. We did not measure the distance itself, and we do not know why it goes with the number of CPUs. Wake-up preemption would remove the effect.
- **Long wake-ups under load** (up to 86 ms) are on busy CPUs, where several programs wait for their turn.
- **15 and 36 ms on "idle" CPUs under load:** the CPU was idle when the waker looked. What came between is not measured. Another task may have come first, or Windows may have stopped QEMU's thread. The 95th percentile is below 1 ms.
- **Up to 2.8 ms for a run-queue lock under load:** its holder has interrupts masked and does little, so probably the host stopped its thread. This is not shown either.

**Kernel stack:** at least 35,832 of 65,536 bytes are left in a normal boot, with 1 CPU and with 4.
