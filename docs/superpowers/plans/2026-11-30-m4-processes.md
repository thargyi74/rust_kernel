# M4 — Processes, Scheduling, fork/exec/exit, Address Spaces, Page Faults: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Real processes on ARM64:
- each task has its own kernel stack, with a guard page;
- an EEVDF scheduler switches tasks and preempts user code on the timer tick;
- `clone`, `execve`, `wait4`, `exit`, `getpid`, `getppid`, `sched_yield` and `reboot` work by Linux's numbers;
- each process has its own address space, loaded from an ELF file, with demand-zero page faults;
- user memory is read and written only through `LDTR`/`STTR` copies with fault fix-ups;
- PID 1 is `/init`, which runs the tests and powers off.

**Architecture:**
- Pure data and decisions live in `klib` and are host-tested:
  - the M4 address layout;
  - `unmap`, the slot bitmap and the exception-table search;
  - the EEVDF run queue (`FairQueue`);
  - the process tree (`ProcessTree`);
  - the ELF parser, the VMA set and the exec stack builder;
  - the new system-call decoding.
- `foundation` holds the machine:
  - vmapped kernel stacks and the IRQ stack;
  - the user-copy routines and their exception table;
  - `Thread` and the context switch;
  - user page tables (`UserPageTable`);
  - the hooks into the kernel.
- `kernel` (still `#![forbid(unsafe_code)]`) holds the rest:
  - `Task`, the run queue and `schedule()`, the idle loop;
  - `do_exit`/`wait4`, `clone`, exec and the `AddressSpace`;
  - the page-fault handler and `reboot`;
  - `kernel_init`, which ends in `/init`.

**Tech Stack:**
- Rust `stable` (tested with 1.100.0), `core` + `alloc` only;
- `klib` gains `extern crate alloc`, for `BTreeMap` and `Vec`;
- `aarch64-unknown-none-softfloat`, also for the user programs;
- QEMU 11.1.3 `virt`, with `cortex-a72` and 512 MiB;
- `llvm-objcopy`, now for the kernel image only.

**Spec:** `docs/study/04-processes.md` (the study note, with the user's answers), together with the M4 row of the main plan, `docs/superpowers/plans/2026-11-25-rust-kernel.md`. Executors read both.

## Decisions

**Made by the user**
- 2026-11-30: option A for all nine open questions of the study note:
  1. The kernel image stays low. Every process table shares the kernel's 1–2 GiB slot. Devices move to `TTBR1`.
  2. `UserPtr` copies use `LDTR`/`STTR`, with an exception table of fix-ups.
  3. `fork` copies every present user page. No copy-on-write.
  4. `execve` finds programs in a table of ELF files built into the kernel.
  5. EEVDF's math lives in `klib`, on a plain list.
  6. Tasks are preempted only on the way back to EL0.
  7. Kernel stacks are 16 KiB, vmapped in `TTBR1` with a guard page, aligned to 32 KiB. There is one 16 KiB IRQ stack.
  8. Two spinning programs check `x19`–`x28` and `TPIDR_EL0` across ticks.
  9. `init` calls `reboot(POWER_OFF)`. If `init` exits, the kernel panics.
- 2026-12-08, during Part 1 (Task 2): **kernel stacks are 64 KiB, `THREAD_SHIFT = 16`**, not 16 KiB. The boot stack's paint showed that the debug build uses 46,720 bytes, most of it in `memblock_init` before the MMU is on, where an overflow is silent. Decision 3's 32 KiB fallback is too small too. The user chose this over 32 KiB with `opt-level = 1` (22,832 bytes used, but the atomic check would need rework) and over keeping 16 KiB (memblock in static memory). Where this plan says 16 KiB for a kernel or IRQ stack, read `THREAD_SIZE`.
- 2026-11-30, smaller choices (the user did not object): the list at the end of the note.
  - PIDs count up from 1 and are never reused.
  - The M3 programs become ELF programs that `init` runs.
  - W+X segments are refused.
  - Segment file bytes are copied in at exec time. `.bss` and the stack are demand-zero.
  - The user stack is a fixed 64 KiB VMA.
  - `wait4` supports `pid = -1` and `pid > 0`, `options` 0 or `WNOHANG`, and `rusage = NULL`.
- Everything in the main plan's, the M2 plan's and the M3 plan's Decisions still holds:
  - ARM64 first, the safety wall, no crates, GPL-2.0-only;
  - Native execution, commits on `main`;
  - the sealed `BootFdt` rule.

**Proposed by Claude, confirmed by the user on 2026-12-08** (all 18, unchanged).

1. **A fixed `ioremap`.** A device at physical `pa` is mapped at `IOREMAP_START + pa`, for `pa < 2^40`. There is no allocator. Linux allocates `ioremap` space in the vmalloc area.
2. **`TASK_SIZE` = 1 GiB.** User space is `L1` slot 0 of `TTBR0`. `STACK_TOP = TASK_SIZE`.
3. **Only the boot stack is painted, and fills the fallback.**
   - The boot stack shrinks to 16 KiB, but the build is debug.
   - `head.rs` paints it, and the boot prints how much was used.
   - Fallback: `THREAD_SHIFT = 15`. Linux uses 15 with KASAN (`memory.h:107`, `:115`).
4. **The tick takes no lock.** It only sets `need_resched`. `update_curr` runs inside `schedule()`, from a counter delta. A tick (4 ms) is longer than a slice (0.7 ms), so this changes nothing but where the charge happens.
5. **The whole fair run queue is data in `klib`.** `FairQueue<T>` holds `(T, Entity)` pairs, and the kernel uses `T = Arc<Task>`. Every call scans the list, so no running sums are kept.
6. **The process tree is data in `klib`.** `ProcessTree<T>` sits under one lock (Linux's `tasklist_lock`). Parent links are PIDs, so there are no `Arc` cycles.
7. **`foundation` owns the running thread's `Arc`.**
   - `CURRENT` holds it, and `LAST` holds the previous thread across the switch. The next thread drops `LAST`.
   - The kernel's current `Task` is the run queue's `curr`.
   - `schedule_tail` is `foundation`-only and needs no kernel hook: the run-queue guard is dropped before the switch.
8. **Freeing a user table is safe even while it is loaded.** `UserPageTable`'s `Drop` loads the kernel table first if this table is loaded. There are no ASIDs: a `TTBR0` change is followed by `tlbi vmalle1`. Kernel threads and idle use the kernel's own low table (no lazy TLB).
9. **Exec never writes the new program with `STTR`.** It writes the segments and the stack through the linear map (Linux's `get_arg_page` route). It reads `argv`/`envp` from the old space before building the new one.
10. **One `set_kernel_hooks` call** replaces `set_syscall_handler`. It installs the system call, the page fault, the user-fault kill and (from Task 18) the exit-to-user check.
11. **`ALLOWED_RMW` gains a prefix rule** for `Arc` and `Weak` functions (Global Constraints).
12. **The ELF checks are stricter than Linux's:**
    - `ET_EXEC` only;
    - class, data and version are checked;
    - W+X segments, overlapping `PT_LOAD` pages and `PT_INTERP` are all refused (`-ENOEXEC`).
13. **`run_user` stays a little longer.** It loads ELF files from Task 12, and runs `fault` and `undef` until Task 14 turns them into processes.
14. **A kernel thread's first frame has `pstate = PSR_MODE_EL1h | PSR_IL_BIT`**, as in Linux (`process.c:500-501`). If the thread returns without an exec, the `eret` traps.
15. **M4 limits:**
    - `clone` accepts only `flags == SIGCHLD`; anything else gives `-EINVAL`;
    - `wait4` gives `-EINVAL` for `pid == 0`, `pid < -1` and `rusage != NULL`;
    - `reboot` knows only `POWER_OFF`.
16. **A partial `write` follows Linux's tty rule** (`tty_io.c:1004-1036`). A chunk that faults is not written. The call returns the bytes written before it, or `-EFAULT` if there are none.
17. **A wake-up never preempts a running fair task.** There is no `check_preempt_wakeup_fair`. A wake-up sets `need_resched` only when idle runs. The next tick decides.
18. **A task's exit prints Linux's stack-depth line** when it sets a new low (`kernel/exit.c:867`). The pattern comes from painting every kernel stack.

## Execution in 5 parts

Each part runs Native (superpowers:executing-plans) in its **own fresh Claude Code session**. The model is the one chosen in "Cost estimate".

| Part | Tasks | Done when `cargo xtask test` is green with these scenarios |
|---|---|---|
| 1 | 1–4: devices in `TTBR1`, vmapped stacks, the IRQ stack, `LDTR`/`STTR` user copies | the M3 scenarios, with `boot` showing the new self-test lines and the `-EFAULT` steps |
| 2 | 5–8: threads and the switch, EEVDF, the run queue and the tick, exit/wait for kernel threads | the above, plus `kstack-overflow`; `boot` shows the switch, scheduler and exit/wait self-tests |
| 3 | 9–12: ELF parser, VMAs and the exec stack, `UserPageTable`, ELF user programs | the above, with `boot` showing the user page-table self-test and `hello`'s `argv` |
| 4 | 13–16: exec from the kernel, demand paging and kills, `clone`/`wait4`, `execve` | the above, minus `nested-run`; `boot` runs `hello`, `fault`, `undef` and `forktest` as processes |
| 5 | 17–19: `/init` and `reboot`, preemption, the register test and README | the above, plus `init-exit`; `boot` ends in `reboot: Power down`; this meets the M4 exit test |

**Rules for every part.** These override executing-plans where they differ.
- **Start from the record, not from memory.** A fresh session remembers nothing of earlier parts.
  - Read the ledger `.superpowers/sdd/2026-11-30-m4-processes/progress.md` (create it in Part 1), and read `git log`.
  - Begin at the part's first task.
- **Stop after the part's last task.** Don't start the next part, even though executing-plans says to run every task.
- **Review each part.**
  - At the end of the part, review its commits (from the BASE of its first task to HEAD) with one fresh reviewer subagent, `model: "opus"`.
  - Then do the single fix pass, as executing-plans says.
  - Add `Part <N>: reviewed (<base7>..<head7>)` to the ledger.
- **Keep the workspace.** Don't delete `.superpowers/sdd/2026-11-30-m4-processes/` until Part 5's review is done.
- **Finish with a short report:** the rulings made, the deferred minors, and the exact text that starts the next part.

**Start text** (paste into a fresh session; change the part number and the tasks):

```
Run Part 1 of docs/superpowers/plans/2026-11-30-m4-processes.md (Tasks 1–4), following its "Execution in 5 parts" section.
```

## Cost estimate

No real token counts were recorded for M3. These guesses scale the M3 plan's estimate (37–54M cache reads for 11 tasks) and the measured M1 (22M / 0.30M / 0.15M).

| Part | Cache reads | Why |
|---|---|---|
| Part 1 | 15–22M | Assembly: the stacks, the IRQ stack, the copy loops; a new kind of fault path |
| Part 2 | 15–22M | The context switch is the riskiest assembly in M4 |
| Part 3 | 10–15M | Two pure `klib` tasks; one `unsafe` module |
| Part 4 | 15–22M | Exec and kills tie everything together; `fork` is new |
| Part 5 | 10–15M | `init`, preemption, one asm test |
| **Total** | **about 65–95M** | with about 1.3–1.9M cache writes and 0.6–0.9M output |

That is about 3–4 times M1. A part that runs into a debugging loop can double its share.

**Recommendation:** Opus for Parts 1, 2 and 4. Sonnet for Parts 3 and 5. Opus for every review. This saves about 20–25% against Opus everywhere.

## Global Constraints

Every Global Constraint of the main plan, the M2 plan and the M3 plan still applies. These are the changes and additions for M4.

- **The M4 layout** (`klib::mm::layout`; Decisions 1–2):
  - `TASK_SIZE = 0x4000_0000`: user space is `[0, 1 GiB)`, `L1` slot 0 of `TTBR0`;
  - the kernel slot is `[0x4000_0000, 0x8000_0000)`, `L1` slot 1. The image and the DTB must lie in it;
  - `STACK_TOP = TASK_SIZE`, and the user stack VMA is `STACK_SIZE = 0x1_0000`;
  - `THREAD_SHIFT = 16` (the user, 2026-12-08; Linux uses 14), `THREAD_SIZE = 1 << THREAD_SHIFT`, `THREAD_ALIGN = 2 * THREAD_SIZE` (`memory.h:115-138`);
  - kernel stacks: `KSTACK_START = 0xffff_8000_0000_0000`, `KSTACK_SLOTS = 1024`. Slot `i`'s stack is `[KSTACK_START + i * THREAD_ALIGN, + THREAD_SIZE)`. The `THREAD_SIZE` above each stack is never mapped;
  - devices: `IOREMAP_START = 0xffff_c000_0000_0000`, `IOREMAP_PA_LIMIT = 1 << 40`.
- **What a process table shares:**
  - each process has its own `L0`, its own `L1` and its own slot-0 `L2`;
  - only `L1[1]` is copied from the kernel's low table, as a table descriptor to the kernel's own `L2`;
  - the process never frees that subtree and never writes into it.
- **User page descriptor** for read-only data: `UserReadOnly = pa | 0x0060_0000_0000_0fc3` (`PTE_USER | PTE_NG | PTE_PXN | PTE_UXN | PTE_RDONLY`).
- **Barriers and the TLB:**
  - after a new valid user or kernel entry: `dsb ishst; isb` (Linux `emit_pte_barriers`, `pgtable.h:43`);
  - taking a mapping away is always, in this order: clear the entry, then the TLB flush (`dsb ishst; tlbi vaae1is, va >> 12` for each page; `dsb ish; isb`), then free the page;
  - a `TTBR0` change: `dsb ish; msr ttbr0_el1; isb; tlbi vmalle1; dsb nsh; isb`.
- **Locks and interrupts:**
  - **The lock order** is `TASKLIST` → `RQ` → any one task's own lock. An `mm` lock is never held across a user copy, `schedule()`, or a `TASKLIST`/`RQ` lock.
  - **No sleeping under a spinlock.** A task never calls `schedule()` while it holds a `SpinLock`.
  - **The run-queue lock `RQ`** is always taken with `lock_irqsave`.
  - **The tick handler takes no lock** (the `request_irq` rule).
- **No `&mut PtRegs` across a kernel hook.** From Task 13 on, the EL0 handlers take the frame as `*mut PtRegs`. They make short-lived references only between hook calls, because exec and fork read and write the same frame through `task::current_frame()`.
- **`ALLOWED_RMW`** (Decision 11) gains a prefix rule. A function whose demangled name starts with `<alloc::sync::Arc<`, `<alloc::sync::Weak<` or `alloc::sync::Arc<` is allowed. The reason: an `Arc` exists only once the heap does, after the MMU is on.
  - Debug builds can emit separate helpers, such as `Atomic<usize>` functions. Add each extra name the policy reports, with its reason, in the task that brings it.
  - Claim zombies under `TASKLIST`, not with a compare-and-swap.
  - Counters with one writer keep using a plain `load` + `store`.
- **System calls** (`scripts/syscall.tbl:159`, `:179`, `:213-214`, `:264-265`, `:309`):
  - `sched_yield = 124`, `reboot = 142`, `getpid = 172`, `getppid = 173`;
  - `clone = 220`, `execve = 221`, `wait4 = 260`.
  - `clone`'s argument order is `CLONE_BACKWARDS` (`Kconfig:111`, `fork.c:2891-2894`): `(flags, newsp, parent_tid, tls, child_tid)`.
- **Error numbers** (`errno-base.h:5-26`, `errno.h:8`):
  - `EPERM 1`, `ENOENT 2`, `ESRCH 3`, `E2BIG 7`, `ENOEXEC 8`, `ECHILD 10`;
  - `ENOMEM 12`, `EINVAL 22`, `ENAMETOOLONG 36`;
  - plus M3's `EBADF 9`, `EFAULT 14`, `ENOSYS 38`.
- **Other ABI numbers:**
  - `WNOHANG = 1` (`uapi/linux/wait.h:5`), `SIGCHLD = 17` (`signal.h:28`), `CSIGNAL = 0xff` (`uapi/linux/sched.h:10`);
  - `LINUX_REBOOT_MAGIC1 = 0xfee1dead`, `MAGIC2 = 672274793`, `2A = 85072278`, `2B = 369367448`, `2C = 537993216`, `CMD_POWER_OFF = 0x4321fedc` (`uapi/linux/reboot.h:9-13`, `:33`);
  - the exit status: `(code & 0xff) << 8` for `exit`, `sig & 0x7f` for a kill (`exit.c:1096`);
  - `PATH_MAX = 4096` (`limits.h:13`), `MAX_ARG_STRLEN = 32 * 4096` (`binfmts.h:15`).
- **ELF** (`uapi/linux/elf.h`):
  - `ELFCLASS64 = 2` (`:371`), `ELFDATA2LSB = 1` (`:375`), `EV_CURRENT = 1` (`:379`), `ET_EXEC = 2` (`:74`);
  - `PT_LOAD = 1`, `PT_INTERP = 3`, `PT_PHDR = 6` (`:29-34`), `PF_X/W/R = 1/2/4` (`:253-255`);
  - `EM_AARCH64 = 183` (`elf-em.h:46`); `e_phentsize` must be 56; `56 * e_phnum` must be in `1..=65536` (`binfmt_elf.c:528`, `:533-534`).
- **The auxiliary vector** (`uapi/linux/auxvec.h`), in this order: `AT_PAGESZ 6`, `AT_PHDR 3`, `AT_PHENT 4`, `AT_PHNUM 5`, `AT_ENTRY 9`, `AT_RANDOM 25`, `AT_EXECFN 31`, `AT_NULL 0`.
- **EEVDF** (`core.c:10673-10682`, `fair.c:85`, `vdso/jiffies.h:9`):
  - Linux's 40-entry `sched_prio_to_weight` table, with nice 0 = 1024;
  - `BASE_SLICE_NS = 700_000`, `TICK_NSEC = (1_000_000_000 + HZ/2) / HZ = 4_000_000`.
  - We use the table's 1024 scale and divide in `u128`. Linux scales by another 2^10 on 64-bit, for its fixed-point inverse weights.
- **PSTATE:** `PSR_MODE_EL0t = 0`, `PSR_MODE_EL1h = 5` (`uapi/asm/ptrace.h:32-34`), `PSR_IL_BIT = 1 << 20` (`asm/ptrace.h:31`).
- **Log lines copy Linux wherever Linux has one:**
  - `Attempted to kill init! exitcode=0x%08x` (`exit.c:939-940`);
  - `reboot: Power down` (`reboot.c:8`, `:721`);
  - `IRQ stack:      [0x%016lx..0x%016lx]`, between the Task and Overflow stack lines (`traps.c:915-919`);
  - `%s (%d) used greatest stack depth: %lu bytes left` (`exit.c:867`);
  - `No working init found.  Try passing init= option to kernel. See Linux Documentation/admin-guide/init.rst for guidance.` (`init/main.c:1627-1628`).
- **The init environment** is Linux's `envp_init`: `HOME=/`, `TERM=linux` (`init/main.c:199`).
- **One line, one `write`.** Every line a user program prints is built in a stack buffer and sent with a single `write`. From Task 18 on, preemption can split a line made of several `write` calls, and then a scenario pin never matches. This covers `hello`'s `fail()` too.
- **Spins are timed, not counted.** A user program that spins to pass time reads `CNTVCT_EL0` and `CNTFRQ_EL0` (EL0 may read both: M3's `CNTKCTL_EL1` ruling) and spins for a fixed time. A fixed count of rounds can make the debug boot slow.
- **Commits:** each task's commit step adds only the paths it lists. Never commit `.openidea/`, `.claude/` or anything under `reference/`.

## Review Focus

1. **A failed exec must leave the caller running.** This covers an unknown name, a file that is not ELF, a bad filename pointer, a bad `argv` pointer and too many arguments. The call returns `-ENOENT`, `-ENOEXEC`, `-EFAULT` or `-E2BIG`, and the old program goes on: the point of no return. → Task 16, `forktest` exec steps.
2. **Every new call gives `-EFAULT` for a bad user pointer, never a kernel fault.**
   - `write` from an unmapped address, and from a buffer that runs off a mapped page;
   - `wait4` with a status pointer into read-only text: `STTR` takes a permission fault, and the child is still reaped;
   - `execve` with a bad filename.
   
   → Task 4, `hello` steps 5–6; Task 15 and Task 16, `forktest`.
3. **An orphan is adopted by PID 1 and reaped.** Its `getppid()` returns 1. → Task 8, the exit/wait self-test; Task 15, `forktest` orphan step.
4. **Nothing leaks.** After a warm-up run, five more runs of `forktest` (fork, exec, exit, wait) leave `nr_free_pages()` exactly as it was. This covers kernel stacks, page tables, user pages and `Task`s. → Task 17, the leak self-test.
5. **A user stack that grows past its 64 KiB VMA kills only that process** (`SIGSEGV`). The next program still runs. → Task 14, `fault stack`.

---

## File Structure (after M4)

New and changed files only. `↔` names the Linux counterpart.

```
klib/src/lib.rs                         + extern crate alloc; mod bitmap, elf, exec, process, sched
klib/src/mm/layout.rs                   M4 layout, ioremap_va, kstack_base, access_ok; user window deleted (Task 14)
klib/src/mm/map.rs, arch/aarch64/pgtable.rs   + UserReadOnly, unmap, entry helpers  ↔ mmu.c, pgtable.h
klib/src/mm/vma.rs                      Prot, Vma, VmaSet, access_allowed, page_access ↔ mm_types.h, mmap.c, fault.c
klib/src/bitmap.rs                      slot bitmap                                   ↔ lib/find_bit.c
klib/src/arch/aarch64/{extable.rs, esr.rs}   exception-table search; fault-kind helpers ↔ extable.c, esr.h
klib/src/sched/{mod.rs, fair.rs}        weights, Entity, FairQueue (EEVDF)            ↔ kernel/sched/fair.c, core.c
klib/src/process.rs                     ProcessTree: parents, zombies, reaping        ↔ kernel/exit.c
klib/src/elf.rs                         ELF64 parser and checks                       ↔ fs/binfmt_elf.c
klib/src/exec.rs                        the initial user stack                        ↔ fs/exec.c, binfmt_elf.c create_elf_tables
klib/src/syscall.rs, uapi/*             new calls and numbers
foundation/src/mm/{kstack.rs, kernel_pt.rs, user_pt.rs}   vmapped stacks, TTBR1 edits, user tables ↔ kernel/fork.c, mmu.c, pgd.c, memory.c
foundation/src/uaccess.rs, arch/aarch64/uaccess.rs        UserPtr, copies, __ex_table      ↔ asm/uaccess.h, copy_*_user.S
foundation/src/task.rs, arch/aarch64/process.rs           Thread, switch, ret_from_fork    ↔ process.c, entry.S
foundation/src/arch/aarch64/{entry.rs, traps.rs, head.rs, kernel.ld}   IRQ stack, bit-14 check, hooks, paint
foundation/src/{console.rs, irq.rs, user.rs}              ioremapped devices; hooks; run_user deleted (Task 14)
kernel/src/kernel/{task.rs, pid.rs, fork.rs, exit.rs, signal.rs, reboot.rs, umh.rs}  ↔ sched.h, pid.c, fork.c, exit.c, signal.c, reboot.c, umh.c
kernel/src/kernel/sched/{mod.rs, core.rs, idle.rs, selftest.rs}   ↔ kernel/sched/core.c, idle.c
kernel/src/mm/{mmap.rs, memory.rs}      AddressSpace; handle_mm_fault                 ↔ mmap.c, memory.c
kernel/src/fs/{exec.rs, binfmt_elf.rs}  kernel_execve, sys_execve; load_elf_binary   ↔ fs/exec.c, fs/binfmt_elf.c
kernel/src/init/main.rs                 rest_init, kernel_init                        ↔ init/main.c
kernel/src/usr/initramfs_data.rs        ELF files by path, plus /junk
user/src/bin/{init.rs, forktest.rs, spin.rs}   new programs; hello/fault/undef updated
xtask/src/{main.rs, policy.rs, scenarios.rs}   ELF user build, prefix RMW rule, scenarios
```

Every `.rs` file starts with the SPDX line and a `//!` comment naming its Linux counterpart.

---

## Part 1 — Kernel memory for many tasks

### Task 1: Devices in `TTBR1`, and the kernel slot

**Files:**
- Modify: `klib/src/mm/{layout.rs, map.rs}`, `foundation/src/mm/mod.rs`, `foundation/src/arch/aarch64/paging.rs`, `foundation/src/console.rs`, `foundation/src/irq.rs`, `foundation/src/drivers/irqchip/gic.rs` (comments only)
- Create: the ledger `.superpowers/sdd/2026-11-30-m4-processes/progress.md` (git-ignored)

**Interfaces:**
- Produces, in `klib::mm::layout`:
  - every constant in Global Constraints "The M4 layout";
  - `pub fn ioremap_va(pa: PhysAddr) -> Option<VirtAddr>`: `IOREMAP_START + pa` if `pa < IOREMAP_PA_LIMIT`;
  - `pub fn kstack_base(slot: usize) -> Option<VirtAddr>`: `KSTACK_START + slot * THREAD_ALIGN`, if `slot < KSTACK_SLOTS`.
- `boot_mappings` changes:
  - each device is emitted as `Root::High` at `ioremap_va(pa)`, read-write Device, rounded out to whole pages. `pa + size > IOREMAP_PA_LIMIT` → `OutOfRange`;
  - every `Low` image range and the DTB must lie inside the kernel slot → otherwise the new `MapError::KernelOutsideSlot`;
  - the M3 user window stays as it is, in `L1` slot 0. It is below `TASK_SIZE`.
- Produces, in `foundation`:
  - `console::remap(va: VirtAddr)` (crate-private): the console writes through `va` from now on;
  - `irq::mark_mapped(dist: VirtAddr, cpu: VirtAddr)` (crate-private): `gic()` now builds the `Gic` from these addresses.
- `paging_init` calls both **as the first statements after `arch::enable_paging` returns**, before anything prints. It also stores the boot `low` and `high` roots and the `LinearMap` in a `foundation::mm` static, `KERNEL_ROOTS`, for Tasks 2 and 11.

- [ ] **Step 1: Write the failing tests** in `layout.rs`:

```rust
#[test] fn ioremap_va_values() {
    assert_eq!(ioremap_va(PhysAddr::new(0x0900_0000)).map(|v| v.as_u64()), Some(0xffff_c000_0900_0000));
    assert_eq!(ioremap_va(PhysAddr::new(0)).map(|v| v.as_u64()), Some(IOREMAP_START));
    assert_eq!(ioremap_va(PhysAddr::new(1 << 40)), None);
}
#[test] fn kstack_base_values() {
    assert_eq!(kstack_base(0).map(|v| v.as_u64()), Some(0xffff_8000_0000_0000));
    assert_eq!(kstack_base(1).map(|v| v.as_u64()), Some(0xffff_8000_0000_8000));
    assert_eq!(kstack_base(KSTACK_SLOTS), None);
}
```

Also, in `layout.rs`:
- `devices_go_to_the_ioremap_area`: the UART at `0x0900_0000` gives one `High` mapping at `0xffff_c000_0900_0000`, and no `Low` mapping for it;
- `image_outside_the_kernel_slot_is_rejected`: an image at `0x8008_0000` (RAM up to `0x9000_0000`) gives `KernelOutsideSlot`;
- `dtb_outside_the_kernel_slot_is_rejected`;
- `device_past_the_ioremap_limit_is_rejected`;
- update the existing tests that expected devices in `Low`.

- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Implement** the `klib` side, then the `foundation` side.
- [ ] **Step 4: Run and check.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: all green, with the boot output unchanged. Every line after `MMU on` now goes through the `TTBR1` UART mapping, and the IRQ self-test reaches the GIC there.
- [ ] **Step 5: Commit**

```bash
git add klib foundation
git commit -m "feat(mm): devices move to an ioremap area in TTBR1; the image must lie in the kernel's 1-2 GiB slot"
```

### Task 2: Vmapped kernel stacks, and the 16 KiB boot stack

**Files:**
- Create: `klib/src/bitmap.rs`, `foundation/src/mm/{kernel_pt.rs, kstack.rs}`
- Modify: `klib/src/lib.rs`, `klib/src/arch/aarch64/pgtable.rs`, `foundation/src/mm/mod.rs`, `foundation/src/arch/aarch64/{kernel.ld, head.rs, entry.rs, mod.rs}`, `kernel/src/mm/selftest.rs`, `kernel/src/init/main.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces, in `klib::arch::aarch64::pgtable`: `pub fn unmap(mem: &mut impl TableMemory, root: PhysAddr, va: VirtAddr, size: u64) -> Result<(), MapError>`.
  - It clears the level-3 entries of `[va, va + size)`.
  - Every page must be mapped by a level-3 entry. A block gives `BreakBeforeMake { va }`, and an unmapped page gives the new `MapError::NotMapped { va }`. On an error, nothing is cleared: check first, then clear.
  - It frees no table. The caller flushes the TLB, then frees the pages.
- Produces, in `klib::bitmap` (Linux `find_first_zero_bit`):
  - `pub struct Bitmap<const WORDS: usize>`, with `pub const fn new() -> Self`;
  - `pub fn alloc(&mut self) -> Option<usize>`: the lowest clear bit, now set;
  - `pub fn free(&mut self, bit: usize) -> bool`: `false` if it was not set or is out of range.
- Produces, in `foundation::mm::kernel_pt` (crate-private):
  - `LinearTables`, a `TableMemory` over the linear map. `alloc_table` takes `alloc_pages(0)` and zeroes it;
  - `map_kernel(m: &Mapping)` and `unmap_kernel(va, size)` on the `TTBR1` root from `KERNEL_ROOTS`, under one `SpinLock<()>`. `unmap_kernel` flushes the TLB for the range before it returns;
  - `pub fn kernel_translate(va: VirtAddr) -> Option<PhysAddr>` (public, for self-tests).
- Produces, in `foundation::mm::kstack` (Linux `alloc_thread_stack_node`, `kernel/fork.c:333`, `VMAP_STACK`):
  - `pub struct KernelStack` owns a slot (from a `SpinLock<Bitmap<16>>`) and an order-2 `Pages` block;
  - `pub fn KernelStack::new() -> Option<KernelStack>` paints the pages with `STACK_PAINT = 0x57ac_6e9d_57ac_6e9d` through the linear map, then maps them read-write at `kstack_base(slot)`;
  - `pub fn bottom(&self) -> u64`, `pub fn top(&self) -> u64`, and `pub fn unused_bytes(&self) -> u64` (painted words counted up from the bottom);
  - `Drop` runs `unmap_kernel`, then frees the pages, then frees the slot.
- Produces, in `foundation::mm`: `pub fn boot_stack_unused() -> u64`, the same count for the boot stack.
- The boot stack:
  - `kernel.ld`: 16 KiB (`. += 0x4000`), `ALIGN(0x8000)`, at least one unmapped page below it, and `ASSERT`s for all three;
  - `head.rs` paints `[__stack_bottom, __stack_top)` with `STACK_PAINT` using `stp` before the first Rust call (no `dc zva`);
  - `paging_init` returns the new `PagingError::BadBootStack` unless `image_layout().stack` is `THREAD_SIZE` long and `THREAD_ALIGN`-aligned;
  - `entry.rs`'s `STACK_SHIFT` becomes `klib::mm::layout::THREAD_SHIFT`.

**Rules:**
- **The fallback** (Decision 3) applies if `boot` or `stack-overflow` fails with `Insufficient stack space` outside the scenario that wants it, or if the boot-stack line shows more than 12288 bytes used. Then:
  - set `THREAD_SHIFT = 15`, a 32 KiB stack aligned to 64 KiB, and change `kernel.ld` to match;
  - record the ruling and the measured figure in the ledger.
- `kernel_translate` and the `map_kernel`/`unmap_kernel` pair trust `klib`'s walker to pass only the root and addresses read from table descriptors. That is the same trust `foundation` already gives `klib`'s buddy allocator. Say so in the SAFETY comment.

- [ ] **Step 1: Write the failing tests:**
  - `pgtable.rs`:
    - `unmap_clears_pages_and_keeps_tables`: map 4 pages, unmap them, `translate` gives `None` for each, and `tables_used` is unchanged;
    - `unmap_of_a_hole_changes_nothing`: map pages 0 and 2, unmap 0–2 → `NotMapped { va: page 1 }`, and page 0 is still mapped;
    - `unmap_inside_a_block_is_refused`.
  - `bitmap.rs`:
    - `alloc_takes_the_lowest_clear_bit`;
    - `free_then_alloc_reuses`;
    - `full_bitmap_gives_none` (`Bitmap<1>` after 64 allocations);
    - `double_free_is_false`.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Make the scenario fail.** In `boot` `must_contain`, after `heap self-test OK`, add `"rust_kernel: kernel stack self-test OK"`. Before the last line, add `"rust_kernel: boot stack: "`.
- [ ] **Step 4: Implement:**
  - `klib`, then `kernel_pt.rs` and `kstack.rs`;
  - the boot-stack change and the paint;
  - in `kernel::mm::selftest`, `kstack_selftest()`. It allocates and drops one stack as a warm-up, so the area's tables exist, then records `nr_free_pages()`. Then it allocates a stack and checks:
    - `top - bottom == 16384` and `bottom % 32768 == 0`;
    - `kernel_translate(bottom)` is `Some`, and `kernel_translate(bottom - 4096)` is `None`;
    - `unused_bytes() == 16384`.
    
    It drops the stack, checks that `nr_free_pages()` is back, and prints the OK line;
  - in `start_kernel`, just before the power-off line, print `rust_kernel: boot stack: {16384 - boot_stack_unused()} of 16384 bytes used`.
- [ ] **Step 5: Run and check.** Run `cargo test -p klib`, then `cargo xtask test`. Expected:
  - all green;
  - `stack-overflow` still reports, now from the bit-14 check;
  - record the boot-stack figure in the ledger.
- [ ] **Step 6: Commit**

```bash
git add klib foundation kernel xtask
git commit -m "feat(mm): vmapped 16 KiB kernel stacks with guard pages in TTBR1; 16 KiB boot stack, painted"
```

### Task 3: The IRQ stack, and its line in the bad-stack report

**Files:**
- Modify: `foundation/src/irq.rs`, `foundation/src/arch/aarch64/{entry.rs, traps.rs, mod.rs}`, `foundation/src/arch/mod.rs`, `kernel/src/kernel/irq.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Consumes: Task 2's `KernelStack`.
- Produces:
  - `irq::init` allocates the IRQ stack. Without one, it gives the new `IrqError::NoIrqStack`.
  - Two `AtomicU64` hold its bottom and top. They are written once and read without a lock.
  - `arch::call_on_irq_stack(arg: u64, f: extern "C" fn(u64), stack_top: u64)` (Linux `call_on_irq_stack`, `entry.S:868`). It saves `fp`/`lr`, keeps the old `sp` in a callee-saved register, sets `sp = stack_top`, calls `f(arg)`, then restores `sp`, `fp` and `lr`.
  - `el1h_64_irq_handler` and `el0t_64_irq_handler` run `handle_irq` through it.
  - `pub fn irq::current_sp() -> u64` (from `arch`), for the self-test.
  - `handle_bad_stack` prints `IRQ stack:      [0x{bottom:016x}..0x{top:016x}]` between the Task and Overflow lines. Both are 0 before `irq::init`. The Task stack line still shows the boot stack; Task 5 makes it the current thread's.
- The IRQ self-test's SGI handler records `current_sp()`. The test checks that the value lies inside the IRQ stack.

- [ ] **Step 1: Make the scenarios fail.**
  - In `boot`, change `"rust_kernel: irq self-test OK (SGI 15)"` to `"rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)"`.
  - In `stack-overflow`, add `"IRQ stack:      [0x"` after the Task stack line.
- [ ] **Step 2: Run and confirm it fails.** Run `cargo xtask test`. Expected: `scenario boot: missing (in order): "rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)"`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and confirm it passes.** Run `cargo xtask test`. Expected: every scenario is `ok`. The tick self-test now runs its handler on the IRQ stack too.
- [ ] **Step 5: Commit**

```bash
git add foundation kernel xtask
git commit -m "feat(irq): interrupts run on a 16 KiB vmapped IRQ stack; the bad-stack report names it"
```

### Task 4: User copies with `LDTR`/`STTR` and an exception table

**Files:**
- Create: `klib/src/arch/aarch64/extable.rs`, `foundation/src/uaccess.rs`, `foundation/src/arch/aarch64/uaccess.rs`
- Modify: `klib/src/arch/aarch64/mod.rs`, `klib/src/mm/layout.rs`, `foundation/src/{lib.rs, user.rs}`, `foundation/src/arch/aarch64/{traps.rs, kernel.ld, mod.rs}`, `foundation/src/arch/mod.rs`, `kernel/src/fs/read_write.rs`, `kernel/src/init/main.rs`, `user/src/bin/hello.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces, in `klib::mm::layout`: `pub fn access_ok(addr: u64, len: u64) -> bool`. It is `len == 0`, or `addr + len <= TASK_SIZE` without overflow (`uaccess.h:29-50`). It replaces `user_range_ok`. `UserWindow::phys_addr` and `user_range_ok` are deleted.
- Produces, in `klib::arch::aarch64::extable` (Linux `extable.h:18-22`, `search_exception_tables`):
  - `#[repr(C)] #[derive(Clone, Copy, Debug)] pub struct ExEntry { pub insn: i32, pub fixup: i32 }`;
  - `pub fn search(table: &[ExEntry], table_addr: u64, pc: u64) -> Option<u64>`. Entry `k` lies at `table_addr + 8k`. Its instruction is at `entry + insn`, and its fix-up is at `entry + 4 + fixup`, as in Linux, where each offset is relative to its own field. It returns the fix-up of the entry whose instruction is `pc`.
- Produces, in `foundation::uaccess` (the M3 copy in `user.rs` is deleted):
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct UserPtr(pub u64)`, with `pub fn add(self, n: u64) -> Option<UserPtr>`;
  - `BadAddress` moves here from `foundation::user`, and `pub use klib::mm::layout::access_ok`;
  - `pub fn copy_from_user(dst: &mut [u8], src: UserPtr) -> Result<(), BadAddress>`;
  - `pub fn copy_to_user(dst: UserPtr, src: &[u8]) -> Result<(), BadAddress>`;
  - `pub fn get_user_u64(src: UserPtr) -> Result<u64, BadAddress>`, `pub fn put_user_i32(dst: UserPtr, v: i32) -> Result<(), BadAddress>`;
  - `pub fn strncpy_from_user(dst: &mut [u8], src: UserPtr) -> Result<usize, BadAddress>`. It returns the length before the NUL. `== dst.len()` means no NUL was found.
  
  Each copy checks `access_ok` first, then runs the arch routine. A nonzero remainder gives `BadAddress`.
- Produces, in `foundation::arch` (`copy_from_user.S:24`, `:64-81`):
  - `__arch_copy_from_user(to: *mut u8, from: u64, n: u64) -> u64` and `__arch_copy_to_user(to: u64, from: *const u8, n: u64) -> u64`;
  - each is a byte loop on `ldtrb`/`sttrb` that returns the bytes **not** copied;
  - each user-access instruction has a `.pushsection __ex_table, "a"` entry `.long (insn - .), (fixup - .)`. The fix-up returns the remaining count;
  - `kernel.ld` collects `KEEP(*(__ex_table))` between `__start___ex_table` and `__stop___ex_table`, inside the read-only part.
- Produces: `pub fn arch::read_id_aa64mmfr1() -> u64`. The kernel prints `rust_kernel: ID_AA64MMFR1_EL1: PAN={(v >> 20) & 0xf} HAFDBS={v & 0xf}` right after `MMU on` (study note, "Facts about our machine").

**Rules:**
- **`el1h_64_sync_handler`** checks for a fix-up **before** `fatal_enter()`. Otherwise one `-EFAULT` copy would set `FATAL`, and the next real oops would power off with no report.
  - The check: a `DataAbort` with `far < TASK_SIZE` whose `regs.pc` the table knows → set `regs.pc` to the fix-up and return through `ret_to_kernel`.
  - Every other case is as in M3.
- **`sys_write`** (Decision 16): check `access_ok(buf, count)` first, which gives `-EFAULT`. Then copy chunks of 256 bytes. If a chunk faults, return the bytes written before it, or `-EFAULT` if there are none.

- [ ] **Step 1: Write the failing tests:**
  - `extable.rs`:
    - `search_finds_relative_entries`: a two-entry table at `0x1000`, with entry 0 `{insn: 0x100, fixup: 0x200}`, so the instruction is at `0x1100` and the fix-up at `0x1204`, and entry 1 `{insn: -8, fixup: 0x10}`, at `0x1000` and `0x101c`;
    - `search_misses_other_pcs`.
  - `layout.rs`, `access_ok_cases`:
    - `(0, 0)` and `(0x4000_0000, 0)` are true;
    - `(0x3fff_fff0, 16)` is true; `(0x3fff_fff0, 17)` is false;
    - `(0x4008_0000, 16)` is false;
    - `(u64::MAX - 1, 4)` is false.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Make the scenario fail.**
  - `hello` gains two steps after step 4:
    - step 5: `write_raw(1, 0x50_0000, 16) == -14` (inside `TASK_SIZE`, between the window's two parts, so unmapped), then it prints `"hello: write from an unmapped address gives -EFAULT\n"`;
    - step 6: `write_raw(1, 0x40_fff8, 16) == -14` (it starts in the text window and runs past its end), then it prints `"hello: write running off a mapped page gives -EFAULT\n"`.
  - In `boot`, add `"rust_kernel: ID_AA64MMFR1_EL1: PAN=0 HAFDBS=0"` after `MMU on`, and the two `hello` lines after the `-EBADF` line.
- [ ] **Step 4: Run and confirm it fails.** Run `cargo xtask test`. Expected: `scenario boot: missing (in order): "rust_kernel: ID_AA64MMFR1_EL1: PAN=0 HAFDBS=0"`.
- [ ] **Step 5: Implement.**
- [ ] **Step 6: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`, and no `Internal error` appears in `boot`.
- [ ] **Step 7: Commit**

```bash
git add klib foundation kernel user xtask
git commit -m "feat(uaccess): LDTR/STTR user copies with an exception table of fix-ups; access_ok is TASK_SIZE"
```

---

## Part 2 — Threads and the scheduler

### Task 5: Threads and the context switch

**Files:**
- Create: `foundation/src/task.rs`, `foundation/src/arch/aarch64/process.rs`, `kernel/src/kernel/sched/{mod.rs, selftest.rs}`
- Modify: `foundation/src/lib.rs`, `foundation/src/arch/aarch64/{entry.rs, traps.rs, mod.rs}`, `foundation/src/arch/mod.rs`, `kernel/src/kernel/mod.rs`, `kernel/src/init/main.rs`, `kernel/Cargo.toml`, `vmlinux/Cargo.toml`, `xtask/src/{scenarios.rs, policy.rs}`

**Interfaces:**
- Consumes: Task 2's `KernelStack`.
- Produces, in `foundation::task`:
  - `pub struct Thread`. Its private fields are the stack (the boot stack, or a `KernelStack`), an `UnsafeCell<CpuContext>` and the saved `TPIDR_EL0` (`AtomicU64`). It implements `Sync`, with a SAFETY comment: only `switch_to` touches the context, with IRQs masked, on the one CPU;
  - `pub fn Thread::stack_range(&self) -> (u64, u64)` and `pub fn Thread::stack_unused(&self) -> u64`;
  - `pub fn init_idle()`: the boot thread becomes a `Thread` on the boot stack and the current thread. It panics on a second call;
  - `pub fn current() -> Arc<Thread>`, which panics before `init_idle`;
  - `pub fn kernel_thread(f: fn(usize), arg: usize) -> Option<Arc<Thread>>`;
  - `pub fn switch_to(next: Arc<Thread>)`. It panics unless IRQs are masked, and returns when this thread is switched back in;
  - `pub fn user_tls() -> u64` and `pub fn set_user_tls(v: u64)`: the running thread's `TPIDR_EL0`;
  - `pub(crate) fn current_stack_range_unlocked() -> Option<(u64, u64)>`, for the bad-stack report.
- `CpuContext` moves to `process.rs`. `KERNEL_CONTEXT` still uses it until Task 14.

**Rules:**
- **`cpu_switch_to(prev: *mut CpuContext, next: *const CpuContext)`** is `entry.S:817-844`: save `x19`–`x29`, `sp` and `lr` into `prev`, load them from `next`, `ret`. We keep `current` in a static, not in `SP_EL0`. M7 revisits this.
- **`ret_from_fork`** is `entry.S:850-858`: `bl schedule_tail; cbz x19, 1f; mov x0, x20; blr x19; 1: b ret_to_user`. `schedule_tail` (Rust, `foundation`) drops `LAST` and enables IRQs, as Linux's `finish_task_switch` does through its unlock.
- **A new kernel thread:**
  - a zeroed `PtRegs` at its stack top, with `pstate = PSR_MODE_EL1h | PSR_IL_BIT` (Decision 14), `sp = 0` and `syscallno = NO_SYSCALL`;
  - its context: `x19 = f`, `x20 = arg`, `pc = ret_from_fork`, `sp =` the frame;
  - its TLS is 0.
- **`switch_to`** (`process.c:523-542`, `:730-778`):
  1. If `next` is the current thread, return.
  2. Save `TPIDR_EL0` into the current thread, load `next`'s, and write 0 to `TPIDRRO_EL0` (`tls_thread_switch`).
  3. Move the current thread's `Arc` from `CURRENT` into `LAST`. Put `next` in `CURRENT` (`Arc::into_raw`). Both statics are `AtomicPtr`, with plain loads and stores.
  4. `dsb ish` (`process.c:756`), then `cpu_switch_to`.
  5. On return, drop `LAST`.
- **`handle_bad_stack`'s Task stack line** uses `current_stack_range_unlocked()`, and the boot stack before `init_idle`.
- **A new scenario, `kstack-overflow`:**
  - a kernel feature `test-kstack-overflow` (forwarded by `vmlinux`) starts a kernel thread that recurses, as `recurse` does, and switches to it;
  - expected, in order: `"Insufficient stack space to handle exception!"`, `"Task stack:     [0xffff8000"`, `"Kernel panic - not syncing: kernel stack overflow"`;
  - `must_not_contain`: `"boot OK"`.
- **`context_switch_selftest()`** (`kernel::sched::selftest`), run after `tick_selftest`:
  1. `init_idle()`. Mask IRQs and set the TLS to `0x1111`.
  2. Start thread A and switch to it. A checks that its TLS is 0, sets `0x2222`, records that it ran, masks IRQs and switches back to the idle `Arc`, which a `SpinLock<Option<Arc<Thread>>>` holds.
  3. Idle checks that its TLS is still `0x1111` and that A ran, then switches to A again.
  4. A checks that its TLS is `0x2222`, sets a done flag and switches back.
  5. Idle prints `rust_kernel: context switch self-test OK (4 switches, TLS kept)`. Then it drops its last `Arc` of A: A's stack is freed with A never run again.
- **`ALLOWED_RMW`** gets its prefix rule (Global Constraints) and the policy tests for it, in this task.

- [ ] **Step 1: Write the failing tests** in `policy.rs`: `arc_functions_are_allowed_by_prefix`, and `other_rmw_is_still_reported` (an `AtomicBool::swap` name).
- [ ] **Step 2: Make the scenarios fail.** In `boot`, add `"rust_kernel: context switch self-test OK (4 switches, TLS kept)"` after the tick self-test line. Add the `kstack-overflow` scenario.
- [ ] **Step 3: Run and confirm they fail.** Run `cargo test -p xtask`, then `cargo xtask test`. Expected: a compile error, then `scenario boot: missing (in order): "rust_kernel: context switch self-test OK`.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo xtask test`. Expected: every scenario is `ok`, `kstack-overflow` included.
- [ ] **Step 6: Commit**

```bash
git add foundation kernel vmlinux xtask
git commit -m "feat(sched): threads with their own kernel stacks; cpu_switch_to, ret_from_fork and per-thread TPIDR_EL0"
```

### Task 6: EEVDF in `klib`

**Files:**
- Create: `klib/src/sched/{mod.rs, fair.rs}`
- Modify: `klib/src/lib.rs` (`extern crate alloc;`, `pub mod sched;`)

**Interfaces:**
- Produces, in `klib::sched`:
  - `pub const SCHED_PRIO_TO_WEIGHT: [u32; 40]` (Global Constraints) and `pub const NICE_0_WEIGHT: u64 = 1024`;
  - `pub fn nice_to_weight(nice: i32) -> Option<u64>`, for `-20..=19`;
  - `pub const BASE_SLICE_NS: u64 = 700_000` and `pub const TICK_NSEC: u64` (from `klib::time::HZ`).
- Produces, in `klib::sched::fair`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct Entity { pub weight: u64, pub vruntime: u64, pub deadline: u64, pub vlag: i64, pub slice: u64, pub sum_exec_runtime: u64 }`, and `pub fn Entity::new(weight: u64) -> Entity`, which sets `slice = BASE_SLICE_NS` and the rest to 0;
  - `pub fn calc_delta_fair(delta: u64, weight: u64) -> u64`: `delta * 1024 / weight`, in `u128` (`fair.c:303-309`);
  - `pub struct FairQueue<T>`, with these methods:
    - `pub const fn new() -> Self`, `len`, `is_empty`;
    - `get(i) -> Option<(&T, &Entity)>`, `position(|t| ..) -> Option<usize>`;
    - `pub fn avg_vruntime(&self) -> u64`;
    - `pub fn eligible(&self, i: usize) -> bool`;
    - `pub fn pick(&self) -> Option<usize>`;
    - `pub fn update_curr(&mut self, i: usize, delta_exec: u64) -> bool`;
    - `pub fn yield_entity(&mut self, i: usize)`;
    - `pub fn enqueue(&mut self, item: T, se: Entity, initial: bool)`;
    - `pub fn dequeue(&mut self, i: usize) -> (T, Entity)`.

**Rules** (the formulas of the study note; `fair.c` lines in brackets):
- **`V`** [`:583-643`, `:749`]: `v0` is the smallest queued `vruntime`. `V = v0 + Σ(v_i - v0)·w_i / Σ w_i`, rounded down, in `i128`. For an empty queue, `V` is the last `V` computed (Linux's `zero_vruntime`). Keep that value in a field, starting at 0.
- **Eligible** [`:922-949`]: `Σ(v_j - v0)·w_j >= (v_i - v0)·Σ w_j`, cross-multiplied in `i128`, with no division.
- **`pick`** [`:1187-1256`]: with one entity, that entity. Otherwise, the eligible entity with the earliest deadline (ties go to the lowest index). If none is eligible, which only rounding can cause, the earliest deadline.
- **`update_curr`** [`:2250`, `:1289-1312`]:
  1. Add `delta_exec` to `sum_exec_runtime`, and `calc_delta_fair(delta_exec, w)` to `vruntime`.
  2. If `vruntime >= deadline`: `deadline = vruntime + calc_delta_fair(slice, w)`, and return `true`.
- **`yield_entity`** [`fair.c:10377-10414`]: if eligible, `vruntime = deadline`, then the same deadline update.
- **`enqueue`** (`place_entity`) [`:6382-6528`]:
  1. `lag = se.vlag`. If the queue is not empty and `lag != 0`: `lag += lag·w / W`, where `W` is the queue's total weight.
  2. `vruntime = V - lag`.
  3. `deadline = vruntime + vslice`, with `vslice = calc_delta_fair(slice, w)` halved when `initial`.
  4. Push.
- **`dequeue`** (`update_entity_lag`) [`:862-903`]: `V` with the entity still in the queue, then `vlag = clamp(V - v, ±calc_delta_fair(BASE_SLICE_NS + TICK_NSEC, w))`, then remove it.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn weights_match_linux() {
    assert_eq!(nice_to_weight(0), Some(1024)); assert_eq!(nice_to_weight(-20), Some(88761));
    assert_eq!(nice_to_weight(19), Some(15)); assert_eq!(nice_to_weight(20), None); assert_eq!(nice_to_weight(-21), None);
}
#[test] fn calc_delta_fair_scales_by_weight() {
    assert_eq!(calc_delta_fair(700_000, 1024), 700_000); assert_eq!(calc_delta_fair(700_000, 2048), 350_000);
    assert_eq!(calc_delta_fair(u64::MAX / 2, 1024), u64::MAX / 2);
}
```

Also:
- `average_and_eligibility`. It uses a `#[cfg(test)] fn push_raw(&mut self, item: T, se: Entity)`, which skips placement, to queue `(v=100, w=1024)` and `(v=300, w=3072)`. Then `V = (100·1024 + 300·3072) / 4096 = 250`. It checks:
  - `avg_vruntime() == 250`;
  - `eligible(index of v=100)`, and `!eligible(index of v=300)`;
  - `pick` takes the eligible one even when the other has the earlier deadline.
- `new_task_gets_v_and_half_a_slice`: one entity at `vruntime 5000` is queued. A new nice-0 entity placed with `initial` gets `vruntime == V` and `deadline == V + 350_000`.
- `update_curr_ends_the_slice`: for a nice-0 entity, a 4 ms charge returns `true`, adds 4 ms to `vruntime`, and gives a new deadline 0.7 ms later. A 0.1 ms charge after a fresh deadline returns `false`.
- `lag_is_clamped`: a dequeued entity far behind `V` gets `vlag == 4_700_000` (nice 0).
- `lag_survives_sleep`: dequeue an entity with lag `L`, then enqueue it again. Afterwards `V - vruntime` is within 1 of `L`.
- `two_nice_0_tasks_share_equally`: simulate 1000 ticks, charging 4 ms to `pick()` each tick. The two runtimes differ by at most one tick.
- `weight_sets_the_share`: the same with weights 1024 and 3121 (nice −5). The runtime ratio is within 5% of 3121/1024.
- `yield_moves_the_deadline`.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and confirm they pass.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: all green.
- [ ] **Step 5: Commit**

```bash
git add klib
git commit -m "feat(sched): EEVDF in klib: weights, lag, eligibility, deadlines and placement, host-tested"
```

### Task 7: The run queue, `schedule()`, the tick and the idle loop

**Files:**
- Create: `kernel/src/kernel/{task.rs, pid.rs}`, `kernel/src/kernel/sched/{core.rs, idle.rs}`
- Modify: `kernel/src/kernel/{mod.rs, sched/mod.rs, sched/selftest.rs}`, `kernel/src/time/tick_common.rs`, `kernel/src/init/main.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Consumes: Task 5's `Thread`, `kernel_thread`, `switch_to` and `init_idle`, and Task 6's `FairQueue`.
- Produces, in `kernel::kernel::task` (Linux `struct task_struct`, `sched.h:835`):
  - `pub type Pid = u32`;
  - `pub struct Task { pub pid: Pid, pub thread: Arc<Thread>, state: AtomicU8, se: SpinLock<Option<Entity>>, comm: SpinLock<[u8; 16]> }`. `se` is `Some` only while the task is not queued; while queued, the entity lives in the `FairQueue`;
  - `pub enum TaskState { Running, Interruptible, Dead }`, with `Task::state()` and `Task::set_state()`, as a plain load and store;
  - `pub fn comm(&self) -> Comm`, and `Comm: Display`.
- Produces, in `kernel::kernel::pid`: `pub fn alloc_pid() -> Pid`. It counts up from 1 and is never reused.
- Produces, in `kernel::kernel::sched::core`:
  - `pub fn sched_init()`: makes the idle `Task` (pid 0, comm `swapper`) on the boot thread and installs the run queue;
  - `pub fn schedule()`, `pub fn cond_resched()`, `pub fn need_resched() -> bool` and `pub fn sched_tick()`;
  - `pub fn wake_up_new_task(t: Arc<Task>)` and `pub fn wake_up_process(t: &Arc<Task>) -> bool`;
  - `pub fn set_current_state(s: TaskState)`;
  - `pub fn current() -> Arc<Task>`;
  - `pub fn current_runtime_ns() -> u64`.
- Produces, in `kernel::kernel::sched::idle`: `pub fn cpu_startup_entry() -> !` (`kernel/sched/idle.c:448`).
- Produces, in `kernel::time`: `pub fn sched_clock() -> u64`, the counter in nanoseconds (`u128` math).
- Produces, in `kernel::kernel::sched`: `pub fn kernel_thread(f: fn(usize), arg: usize, comm: &str) -> Result<Pid, i64>`, which gives `-ENOMEM` when `foundation` has no stack.

**Rules:**
- **`RQ: SpinLock<Option<RunQueue>>`**, always taken with `lock_irqsave`. It holds `struct RunQueue { fair: FairQueue<Arc<Task>>, curr: Arc<Task>, idle: Arc<Task>, exec_start: u64 }`. Two more statics:
  - `NR_QUEUED: AtomicU32`, written under `RQ`;
  - `NEED_RESCHED: AtomicBool`.
  
  Both use plain loads and stores.
- **`sched_tick()`** (IRQ context, Decision 4): `if NR_QUEUED.load() > 1 { NEED_RESCHED.store(true) }`. It takes no lock. `tick_handle_periodic` calls it last.
- **`schedule()`** (`core.c:7111-7292`):
  1. `local_irq_save`, then lock `RQ` and clear `NEED_RESCHED`.
  2. Charge `curr` if it is queued: `delta = sched_clock() - exec_start`, then `fair.update_curr`.
  3. If `curr` is not `Running` and is queued, `dequeue` it and put the entity back in `curr.se`.
  4. `next = fair.pick()`, or idle if there is none.
  5. If `next` is `curr`, unlock and return.
  6. Otherwise set `rq.curr = next` and `exec_start = sched_clock()`, drop the guard, `foundation::task::switch_to(next.thread.clone())`, and `local_irq_restore`.
- **Wake-ups** (Decision 17):
  - `wake_up_new_task` enqueues with `initial = true`;
  - `wake_up_process` acts only on an `Interruptible` task: it sets it `Running` and, if it is not queued, enqueues its saved entity;
  - both set `NEED_RESCHED` if `curr` is idle.
- **`cpu_startup_entry`** (`do_idle`, `idle.c:278`) loops forever:
  1. `local_irq_disable()`;
  2. if `!need_resched()`, `wfi`;
  3. `local_irq_enable()`;
  4. if `need_resched()`, `schedule()`.
- **`sched_selftest()`:**
  1. Start two kernel threads, `sched-a` and `sched-b`. Each loops `cond_resched()` until `jiffies()` reaches the start + 50, stores its `current_runtime_ns()`, sets `Interruptible` and calls `schedule()` for good.
  2. The boot thread calls `schedule()`. It comes back only when both threads sleep, because idle runs only with an empty queue.
  3. It checks that each runtime is at least 40% of the sum, and prints `rust_kernel: scheduler self-test OK (sched-a {a} ms, sched-b {b} ms)`.
  
  In this task, `start_kernel` runs `sched_init()` and this test after the context-switch self-test. The two threads take PIDs 1 and 2. Task 8 moves the test into `kernel_init`, so that `kernel_init` is the first task and PID 1.

- [ ] **Step 1: Make the scenario fail.** In `boot`, add `"rust_kernel: scheduler self-test OK (sched-a "` after the context-switch line.
- [ ] **Step 2: Run and confirm it fails.** Run `cargo xtask test`. Expected: `missing (in order): "rust_kernel: scheduler self-test OK`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and confirm it passes.** Run `cargo xtask test`. Expected: every scenario is `ok`. Record the two runtimes in the ledger.
- [ ] **Step 5: Commit**

```bash
git add kernel xtask
git commit -m "feat(sched): run queue on klib's EEVDF; schedule(), need_resched from the tick, the idle loop"
```

### Task 8: The process tree, `do_exit` and `kernel_wait`; PID 1 is `kernel_init`

**Files:**
- Create: `klib/src/process.rs`, `kernel/src/kernel/exit.rs` (rewritten)
- Modify: `klib/src/lib.rs`, `kernel/src/kernel/{pid.rs, sched/core.rs, sched/mod.rs, sched/selftest.rs, mod.rs}`, `kernel/src/init/main.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces, in `klib::process` (Linux `exit_notify`, `forget_original_parent`, `do_wait`, `wait_task_zombie`; `exit.c:647-789`, `:1184-1291`, `:1684-1744`):
  - `pub type Pid = u32` and `pub const INIT_PID: Pid = 1`;
  - `pub enum WaitFor { Any, Pid(Pid) }`;
  - `pub enum TreeError { Exists, NoParent, NotFound, AlreadyZombie, Init }` and `pub enum WaitError { NoChild }`;
  - `pub struct Reaped<T> { pub pid: Pid, pub status: u32, pub item: T }`;
  - `pub struct ExitNotice { pub parent: Pid, pub adopted: Vec<Pid>, pub init_has_zombie: bool }`;
  - `pub struct ProcessTree<T>`, with these methods:
    - `pub const fn new() -> Self`;
    - `pub fn insert(&mut self, pid: Pid, parent: Pid, item: T) -> Result<(), TreeError>`. Parent 0 (idle) is not in the tree and is allowed;
    - `pub fn get(&self, pid: Pid) -> Option<&T>` and `pub fn parent(&self, pid: Pid) -> Option<Pid>`;
    - `pub fn exit(&mut self, pid: Pid, status: u32) -> Result<ExitNotice, TreeError>`. Its children go to `INIT_PID`, and it becomes a zombie. `exit(INIT_PID)` gives `Init`;
    - `pub fn reap(&mut self, parent: Pid, which: WaitFor) -> Result<Option<Reaped<T>>, WaitError>`. It takes the lowest-PID matching zombie. `Ok(None)` means there are matching children but no zombie yet; `NoChild` means there is none;
  - `pub fn exit_status(code: i32) -> u32` and `pub fn signal_status(sig: u8) -> u32`.
- Produces, in `kernel`:
  - `TASKLIST: SpinLock<ProcessTree<Arc<Task>>>` in `pid.rs`;
  - `kernel_thread` inserts the new task under the current task's PID;
  - `pub fn do_exit(status: u32) -> !` (`exit.c:906-1029`);
  - `pub fn kernel_wait(which: WaitFor) -> Result<(Pid, u32), i64>`, which gives `-ECHILD`;
  - `pub fn rest_init() -> !` and `fn kernel_init(_: usize)` in `init/main.rs` (`init/main.c:681-732`, `:1554`).
- `sys_exit` does not change in this task. Every user program still runs through `run_user`, so `exit` still ends a run with `SyscallAction::Exit`. Task 13 makes it call `do_exit`.

**Rules:**
- **`do_exit(status)`:**
  1. PID 1 → `panic!("Attempted to kill init! exitcode=0x{status:08x}")`.
  2. Print Linux's stack-depth line if `stack_unused()` is a new low (Decision 18).
  3. Under `TASKLIST`: `exit`. Then `wake_up_process` the parent, and PID 1 too if `init_has_zombie`.
  4. `set_current_state(Dead)`, then `schedule()`. Reaching the line after it panics.
- **`kernel_wait`:** loop:
  1. `set_current_state(Interruptible)` (before the check, so no wake-up is lost);
  2. `reap` under `TASKLIST`;
  3. `Some` → `Running`, and return. `NoChild` → `Running`, and `-ECHILD`. `None` → unlock, then `schedule()`.
  
  The reaped `Arc<Task>` is dropped after `TASKLIST` is unlocked.
- **The boot order.**
  - `start_kernel` ends with `rest_init()`. It starts `kernel_init` as PID 1 (comm `init`), prints the boot-stack line, and enters `cpu_startup_entry()`.
  - `kernel_init` is the first task ever created, so it is PID 1, as in Linux. It runs, in order:
    1. the exit/wait self-test (PIDs 2–5);
    2. the M3 programs through `run_user`. The label PIDs come from `alloc_pid()`, so they are 6, 7 and 8;
    3. the EL0-interrupt check;
    4. the scheduler self-test, moved here from `start_kernel`. Its two threads now record their runtimes in statics and end with `do_exit(0)`, and `kernel_init` reaps both with `kernel_wait`. It runs last so that it does not shift the PIDs above;
    5. then `boot OK, powering off`.
  - From here on, the scheduler self-test line stays just before the power-off line. Tasks 13–16 add their programs before it, and Task 17 runs it before `exec /init`.
- **The exit/wait self-test** (`kernel::sched::selftest`), from PID 1:
  - start `A` (PID 2), which exits with `exit_status(3)`;
  - start `B` (PID 3), which exits with `exit_status(5)`;
  - start `C` (PID 4). It starts `D` (PID 5), then exits with `exit_status(9)`;
  - `D` loops `cond_resched()` until its parent is `INIT_PID`, then exits with `exit_status(7)`;
  - PID 1 calls `kernel_wait(Any)` until `-ECHILD`, and checks that it reaped `{2: 0x300, 3: 0x500, 4: 0x900, 5: 0x700}`;
  - it prints `rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)`.

- [ ] **Step 1: Write the failing tests** in `process.rs`:
  - `reap_takes_zombies_lowest_first`;
  - `reap_of_a_running_child_is_none`;
  - `no_children_is_nochild`;
  - `a_non_child_pid_is_nochild`;
  - `exit_gives_children_to_init`, which also checks `init_has_zombie` when a child is already a zombie;
  - `reap_removes_the_node_and_returns_the_item`;
  - `double_reap_is_nochild`;
  - `exit_of_init_is_refused`;
  - `exit_status_encoding`: `exit_status(42) == 0x2a00`, `exit_status(-1) == 0xff00` and `signal_status(11) == 11`.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Make the scenario fail.** In `boot`:
  - move `"rust_kernel: boot stack: "` to just after the context-switch line: `rest_init` prints it before idle first runs;
  - add `"rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)"` after it;
  - change the program labels to `hello[6]`, `fault[7]` and `undef[8]`;
  - move `"rust_kernel: scheduler self-test OK (sched-a "` to just before `"rust_kernel: boot OK, powering off"`.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`. The stack-depth lines appear, and the scenario does not pin them.
- [ ] **Step 6: Commit**

```bash
git add klib kernel foundation xtask
git commit -m "feat(exit): process tree in klib; do_exit, kernel_wait and orphans to init; PID 1 is kernel_init"
```

---

## Part 3 — User address spaces

### Task 9: The ELF parser

**Files:**
- Create: `klib/src/elf.rs`, `klib/src/mm/vma.rs` (only `Prot` for now)
- Modify: `klib/src/lib.rs`, `klib/src/mm/mod.rs`

**Interfaces:**
- Produces, in `klib::mm::vma`: `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)] pub struct Prot { pub read: bool, pub write: bool, pub exec: bool }`.
- Produces, in `klib::elf` (`binfmt_elf.c:829-1376`):
  - `pub struct LoadSegment { pub vaddr: u64, pub memsz: u64, pub offset: u64, pub filesz: u64, pub prot: Prot }`;
  - `pub struct ElfImage { pub entry: u64, pub phdr_addr: u64, pub phnum: u16, pub segments: Vec<LoadSegment> }`;
  - `pub enum ElfError { BadMagic, NotElf64, NotLittleEndian, BadVersion, NotExec, WrongMachine, BadPhdrs, Interpreter, BadSegment, Truncated, WriteExec, Overlap, NoSegments }`;
  - `pub fn ElfError::errno(self) -> i64`: `BadSegment` is `-EINVAL` (`binfmt_elf.c:1226-1232`), and every other error is `-ENOEXEC`;
  - `pub fn parse(file: &[u8], task_size: u64) -> Result<ElfImage, ElfError>`.

**Rules** (checks in this order, Decision 12):
1. 64 bytes of header, and magic `\x7fELF` → `BadMagic`.
2. Then `NotElf64`, `NotLittleEndian`, `BadVersion` (`EI_VERSION` and `e_version`).
3. `ET_EXEC` → otherwise `NotExec`.
4. `EM_AARCH64` → otherwise `WrongMachine`.
5. `e_phentsize == 56`, `56 * e_phnum` in `1..=65536`, and the table inside the file without overflow → otherwise `BadPhdrs`.
6. Any `PT_INTERP` → `Interpreter`.
7. For each `PT_LOAD` with `memsz > 0`:
   - `filesz <= memsz`, and `vaddr + memsz <= task_size` without overflow → otherwise `BadSegment`;
   - `offset + filesz` inside the file → otherwise `Truncated`;
   - W+X → `WriteExec`;
   - its page range `[vaddr & !0xfff, align_up(vaddr + memsz))` overlaps an earlier one → `Overlap`.
8. No `PT_LOAD` → `NoSegments`.
9. `phdr_addr` is Linux's rule (`binfmt_elf.c:1209-1213`): `e_phoff - p_offset + p_vaddr` of the segment whose file part holds `e_phoff`, or 0.

- [ ] **Step 1: Write the failing tests.** Use a test-only builder, `fn elf(phdrs: &[Ph]) -> Vec<u8>`, for a minimal valid file.
  - `minimal_exec_parses`: one RX segment at `0x40_0000`, and the right entry, `phnum` and `prot`.
  - One test per error, each with the smallest change from the minimal file: `bad_magic`, `class_32`, `big_endian`, `bad_version`, `et_dyn_is_refused`, `wrong_machine`, `phentsize_not_56`, `phnum_0`, `phnum_too_big` (1171 entries), `phoff_past_end`, `phoff_overflow` (`u64::MAX - 8`), `interp_is_refused`, `filesz_over_memsz`, `vaddr_overflow` (`u64::MAX - 10`, `memsz 100`), `segment_past_task_size` (`task_size - 0x1000`, `memsz 0x2000`), `file_part_past_end`, `wx_is_refused`, `overlapping_pages_are_refused`, `no_load_is_refused`.
  - `errno_mapping`: `BadSegment` is `-22`, and `BadMagic` and `Interpreter` are `-8`.
  - `phdr_addr_inside_first_segment` and `phdr_addr_absent_is_0`.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Implement.** Read fields with `u16/u32/u64::from_le_bytes` on checked slices (`get(..)`), never with indexing that can panic.
- [ ] **Step 4: Run them and confirm they pass.** Run `cargo test -p klib`. Expected: all green.
- [ ] **Step 5: Commit**

```bash
git add klib
git commit -m "feat(exec): ELF64 parser in klib with Linux's checks and stricter ones, tested against hostile input"
```

### Task 10: The VMA set, the exec stack and the fault-kind helpers

**Files:**
- Create: `klib/src/exec.rs`
- Modify: `klib/src/mm/{vma.rs, map.rs}`, `klib/src/arch/aarch64/{pgtable.rs, esr.rs}`, `klib/src/lib.rs`

**Interfaces:**
- Produces, in `klib::mm::map` and `pgtable`: `Access::UserReadOnly`, with the descriptor in Global Constraints.
- Produces, in `klib::mm::vma`:
  - `pub struct Vma { pub start: u64, pub end: u64, pub prot: Prot }`;
  - `pub enum VmaError { Empty, Misaligned, OutOfRange, Overlap }`;
  - `#[derive(Clone, Default)] pub struct VmaSet` over a `BTreeMap<u64, Vma>`, with these methods:
    - `insert(&mut self, v: Vma) -> Result<(), VmaError>`: page-aligned, non-empty, `end <= TASK_SIZE`, no overlap;
    - `find(&self, addr: u64) -> Option<&Vma>`: the VMA that contains `addr` (Linux `find_vma` plus the `vm_start` check);
    - `iter`, `len`;
  - `pub enum FaultAccess { Read, Write, Exec }`;
  - `pub fn access_allowed(prot: Prot, a: FaultAccess) -> bool`: a read is allowed with any of R/W/X, a write needs W, and an exec needs X (`fault.c:637-661`);
  - `pub fn page_access(prot: Prot) -> Option<Access>`:
    - R → `UserReadOnly`; RW or W → `UserReadWrite`; RX or X → `UserReadExecute`;
    - W+X, or no rights → `None`.
- Produces, in `klib::exec` (`exec.c:1936-1945`, `binfmt_elf.c:164-358`):
  - `pub struct AuxInfo { pub phdr: u64, pub phnum: u64, pub entry: u64 }`;
  - `pub struct InitialStack { pub sp: u64, pub bytes: Vec<u8> }`, where `bytes` is the image of `[sp, top)`;
  - `pub enum StackError { TooBig }`, which is `-E2BIG`;
  - `pub fn build_initial_stack(top: u64, limit: u64, filename: &[u8], argv: &[&[u8]], envp: &[&[u8]], aux: &AuxInfo, random: &[u8; 16]) -> Result<InitialStack, StackError>`.
- Produces, in `klib::arch::aarch64::esr`:
  - `pub fn is_translation_fault(esr: u64) -> bool`: `(esr & 0x3c) == 0x04` (`esr.h:116`, `:122`, `:463`);
  - `pub fn is_write_abort(esr: u64) -> bool`: WnR set and CM (bit 8) clear (`fault.c:583-586`).

**Rules for `build_initial_stack`**, from `top` downwards:
1. `filename` + NUL (`AT_EXECFN` points here);
2. the `envp` strings, then the `argv` strings, each with its NUL, so that `argv[0]` is the lowest;
3. the 16 random bytes (`AT_RANDOM`);
4. `sp` is rounded down to 16 so that the table below ends 16-aligned (`STACK_ROUND`). The table, from `sp` up:
   - `argc`;
   - the `argv` pointers, then 0;
   - the `envp` pointers, then 0;
   - the auxv pairs, in the Global Constraints order. `AT_PHENT` is 56 and `AT_PAGESZ` is 4096.

`top - sp > limit` → `TooBig`.

- [ ] **Step 1: Write the failing tests:**
  - `vma.rs`:
    - `insert_and_find`;
    - `find_misses_gaps_and_ends` (`end` itself is outside);
    - `overlap_is_refused`;
    - `misaligned_and_empty_are_refused`;
    - `past_task_size_is_refused`;
    - `access_rules_match_linux`, which covers the 3×3 table and a read of an X-only VMA;
    - `page_access_cases`.
  - `pgtable.rs`: `user_read_only_descriptor`, `== Ok(0x0060_0000_4100_0fc3)` for `pa 0x4100_0000`.
  - `exec.rs`:
    - `layout_points_at_the_strings`: decode `bytes` back, and check `argc`, each pointer's string, the NULLs and every auxv value;
    - `sp_is_16_aligned` for 0–3 arguments;
    - `random_bytes_are_where_at_random_says`;
    - `too_big_is_refused`;
    - `empty_envp`.
  - `esr.rs`: `translation_and_write_helpers` on DFSC `0x07` (level 3 translation), `0x0f` (permission), WnR alone, and WnR with CM.
- [ ] **Step 2: Run them and confirm they fail.** Run `cargo test -p klib`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run them and confirm they pass.** Run `cargo test -p klib`. Expected: all green.
- [ ] **Step 5: Commit**

```bash
git add klib
git commit -m "feat(mm): VMA set, fault-access rules, the exec stack builder and fault-kind helpers in klib"
```

### Task 11: `UserPageTable`

**Files:**
- Create: `foundation/src/mm/user_pt.rs`
- Modify: `foundation/src/mm/{mod.rs, kernel_pt.rs}`, `foundation/src/arch/aarch64/{mmu.rs, mod.rs}`, `foundation/src/arch/mod.rs`, `klib/src/arch/aarch64/pgtable.rs`, `kernel/src/mm/selftest.rs`, `kernel/src/init/main.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Consumes: `KERNEL_ROOTS` (Task 1), `LinearTables` (Task 2), `copy_from_user` (Task 4) and `Access::UserReadOnly` (Task 10).
- Produces, in `klib::arch::aarch64::pgtable`:
  - `pub fn table_addr(desc: u64) -> Option<PhysAddr>`, for a valid table entry;
  - `pub fn page_addr(desc: u64) -> Option<PhysAddr>`, for a valid level-3 page;
  - `pub fn with_page_addr(desc: u64, pa: PhysAddr) -> u64`.
- Produces, in `foundation::mm::user_pt` (Linux `pgd_alloc`, `copy_page_range`, `free_pgtables`, `cpu_do_switch_mm`):
  - `pub struct UserPageTable { l0: PhysAddr, l1: PhysAddr, l2: PhysAddr }`. It owns its tables and every page mapped in slot 0;
  - `pub enum UserMapError { Misaligned, OutOfRange, NotUser, AlreadyMapped, NotMapped, NoMemory }`;
  - `pub fn new() -> Result<Self, UserMapError>`. It makes `L0[0] → l1`, `l1[0] → l2`, and `l1[1] =` the kernel low table's `L1[1]`;
  - `pub fn map_zeroed(&mut self, va: u64, access: Access) -> Result<(), UserMapError>`;
  - `pub fn is_mapped(&self, va: u64) -> bool` and `pub fn mapped_pages(&self) -> usize`;
  - `pub fn write(&mut self, va: u64, bytes: &[u8]) -> Result<(), UserMapError>` and `pub fn read(&self, va: u64, buf: &mut [u8]) -> Result<(), UserMapError>`. Both go through the linear map, may cross pages, and only touch mapped pages;
  - `pub fn duplicate(&self) -> Result<Self, UserMapError>`: a new table with a copy of every mapped page and the same descriptor bits (Decision 3);
  - `pub fn activate(&self)` and `pub fn activate_kernel_table()`.

**Rules:**
- **`map_zeroed`:**
  - `va` must be page-aligned and below `TASK_SIZE`, with a user `Access`;
  - the page comes from `alloc_pages(0)` and is zeroed through the linear map;
  - it ends with `dsb ishst; isb`.
- **`write` to a `UserReadExecute` page, and `duplicate` of one,** call `arch::sync_icache` on the page's linear alias.
- **Loading** (Decision 8):
  - `activate` uses the `TTBR0` sequence of Global Constraints and records the loaded root in a static;
  - `activate_kernel_table` loads `KERNEL_ROOTS.low`;
  - `Drop`, with IRQs masked: if this table is loaded, call `activate_kernel_table()` first. Then free every page and every level-3 table under `l2`, then `l2`, `l1` and `l0`. Never touch the `L1[1]` subtree.
  - M7 must revisit this, when a table can be loaded on another CPU.
- **`user_page_table_selftest()`** (`kernel::mm::selftest`), after `kstack_selftest`:
  1. Record `nr_free_pages()`.
  2. Map two `UserReadWrite` pages at `0x1000_0000`. Write a 64-byte pattern across the page boundary, and read it back.
  3. `duplicate`. Write a new pattern into the original; the copy still holds the first one.
  4. `activate(copy)`, then `copy_from_user` from `0x1000_0ff0`. This proves the hardware walk, `LDTR` and the shared kernel slot: the kernel kept running.
  5. `activate_kernel_table()`, then drop both.
  6. Check that `nr_free_pages()` is back. Print `rust_kernel: user page table self-test OK`.

- [ ] **Step 1: Write the failing tests** in `pgtable.rs`: `table_and_page_addr_decode` and `with_page_addr_keeps_bits`.
- [ ] **Step 2: Make the scenario fail.** In `boot`, add `"rust_kernel: user page table self-test OK"` after the kernel-stack line.
- [ ] **Step 3: Run and confirm they fail.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: compile errors, then `missing (in order): "rust_kernel: user page table self-test OK"`.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`.
- [ ] **Step 6: Commit**

```bash
git add klib foundation kernel xtask
git commit -m "feat(mm): per-process user page tables sharing the kernel's slot; duplicate, activate, safe drop"
```

### Task 12: User programs as ELF files

**Files:**
- Modify: `xtask/src/main.rs`, `user/{build.rs, user.ld}`, `user/src/sys.rs`, `user/src/bin/{hello.rs, fault.rs, undef.rs}`, `kernel/src/usr/initramfs_data.rs`, `kernel/src/init/main.rs`, `foundation/src/user.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Consumes: Task 9's `parse` and Task 10's `build_initial_stack`.
- Produces:
  - **`xtask::build_user`** copies each built ELF to `user-bin/<name>`, with no `llvm-objcopy`;
  - **`kernel::usr::initramfs_data`:**
    - `pub static FILES: [(&str, &[u8]); N]`, with paths `"/hello"`, `"/fault"` and `"/undef"`;
    - `pub fn find(path: &[u8]) -> Option<&'static [u8]>`;
  - **`user/user.ld`** keeps `.text` (with `_start` first) at `0x40_0000`, then `. = ALIGN(4096)` before `.rodata` and before `.data`/`.bss`. It keeps the M3 asserts: no writable statics, and everything below `0x41_0000`. The window still holds the code. `build.rs` adds `-zmax-page-size=4096`;
  - **`user/src/sys.rs`:**
    - `_start` becomes `global_asm!`: `mov x0, sp; b {start}`, with `extern "C" fn start(sp: *const u64) -> !`;
    - `pub struct Args`, with `pub fn argc(&self) -> usize`, `pub fn arg(&self, i) -> Option<&'static [u8]>` and `pub fn env(&self, i) -> Option<&'static [u8]>`. It reads the stack the kernel built, under SAFETY comments;
    - every program's `main` becomes `fn main(args: &sys::Args) -> i32`;
  - **`foundation::user::run_user(file: &[u8], argv: &[&[u8]]) -> Result<UserExit, UserError>`:**
    - it parses the ELF;
    - every segment must be non-writable and inside the text window → otherwise the new `UserError::Unsupported`;
    - it copies the file bytes and builds the initial stack at `USER_STACK_TOP`, with `filename = argv[0]`;
    - it enters at `e_entry`.
- `hello` prints `hello: argc {n}, argv[0] {argv0}` first, in raw bytes with no `core::fmt`.

- [ ] **Step 1: Make the scenario fail.** In `boot`, add `"hello: argc 1, argv[0] hello"` after `"Hello from EL0!"`.
- [ ] **Step 2: Run and confirm it fails.** Run `cargo xtask test`. Expected: `missing (in order): "hello: argc 1, argv[0] hello"`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and check.** Run `cargo xtask test`. Expected:
  - every scenario is `ok`;
  - `llvm-readelf -l` of `hello` shows only `PT_LOAD`s with page-aligned `p_vaddr`, none of them W+X;
  - record the segment list in the ledger.
- [ ] **Step 5: Commit**

```bash
git add xtask user kernel foundation
git commit -m "feat(user): user programs are ELF files; _start passes argc/argv; run_user loads ELF segments"
```

---

## Part 4 — Processes

### Task 13: Exec from the kernel — `hello` runs as a process

**Files:**
- Create: `kernel/src/mm/mmap.rs`, `kernel/src/fs/{exec.rs, binfmt_elf.rs}`, `kernel/src/kernel/umh.rs`
- Modify: `kernel/src/kernel/{task.rs, sched/core.rs, exit.rs, mod.rs}`, `kernel/src/mm/mod.rs`, `kernel/src/fs/mod.rs`, `kernel/src/init/main.rs`, `foundation/src/task.rs`, `foundation/src/arch/aarch64/{process.rs, traps.rs}`, `klib/src/prandom.rs` (if it needs a seed function), `xtask/src/scenarios.rs`

**Interfaces:**
- Consumes: everything in Part 3.
- Produces, in `kernel::mm::mmap` (Linux `struct mm_struct`, `mm_types.h:1175`):
  - `pub struct AddressSpace { pt: UserPageTable, vmas: VmaSet }`, with these methods:
    - `pub fn new() -> Result<Self, i64>`;
    - `pub fn add_vma(&mut self, v: Vma) -> Result<(), i64>`;
    - `pub fn populate(&mut self, start: u64, end: u64) -> Result<(), i64>`, which maps every page of `[start, end)` that is in a VMA;
    - `pub fn write(&mut self, va: u64, bytes: &[u8]) -> Result<(), i64>`, which maps the missing pages it touches, then writes;
    - `pub fn activate(&self)`.
- `Task` gains `pub mm: SpinLock<Option<AddressSpace>>`. `schedule()` activates `next`'s table, or the kernel table, after dropping the `RQ` guard and before `switch_to`.
- Produces, in `kernel::fs::binfmt_elf`: `pub fn load_elf_binary(file: &[u8], filename: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<(AddressSpace, u64 /* entry */, u64 /* sp */), i64>`.
- Produces, in `kernel::fs::exec`: `pub fn kernel_execve(path: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<(), i64>`. An unknown path gives `-ENOENT`.
- Produces, in `foundation::task`:
  - `pub fn start_thread(pc: u64, sp: u64)` (`processor.h:339-345`): it rewrites the current thread's top frame (every register 0, `pc`, `sp`, `pstate = 0`, `syscallno = NO_SYSCALL`) and zeroes `TPIDR_EL0` (`tls_thread_flush`). It panics on the idle thread;
  - `pub(crate) fn current_frame() -> *mut PtRegs`.
- Produces, in `kernel::kernel::umh` (Linux `call_usermodehelper`, `umh.c:107`):
  - `pub fn call_usermodehelper(path: &'static [u8], argv: &'static [&'static [u8]]) -> Result<(Pid, u32), i64>`;
  - it starts a kernel thread that `kernel_execve`s and returns into user mode, or calls `do_exit(exit_status(127))` on an error. Then it calls `kernel_wait(Pid(pid))`.

**Rules:**
- **`load_elf_binary`** (Decision 9). In this task every page is mapped at exec time. Task 14 makes them demand-zero.
  1. Parse the file.
  2. For each segment: a VMA `[vaddr & !0xfff, align_up(vaddr + memsz))` with its `Prot`, then `write` the `filesz` file bytes at `vaddr`, then `populate` the whole VMA.
  3. The stack VMA is `[STACK_TOP - STACK_SIZE, STACK_TOP)` RW, populated.
  4. `build_initial_stack(STACK_TOP, STACK_SIZE / 2, ..)`, with 16 random bytes from `klib::prandom` seeded from the counter. `write` the result at its `sp`.
- **`kernel_execve`'s point of no return** (`exec.c:1161`, `:884-907`):
  1. Everything above happens first. An error there leaves the task as it was.
  2. Then `new.activate()`, swap it into `current().mm`, and drop the old one, which is no longer loaded.
  3. Set `comm` to the path's last part.
  4. `start_thread(entry, sp)`.
- **`do_exit` drops the task's `mm` first** (`exit_mm`, `exit.c:974`): it takes `current().mm` and drops it before the `TASKLIST` step. The table unloads itself (Decision 8).
- **From here on, the EL0 handlers take `*mut PtRegs`** (Global Constraints).
- **`kernel_init`** runs `hello` with `call_usermodehelper(b"/hello", &[b"hello"])` (PID 6). It prints `rust_kernel: hello[6] exited with code {c}`. `fault` and `undef` stay on `run_user`, labelled `fault[7]` and `undef[8]` (Decision 13).
- **The old `run_user` path** still ends a run through `.Lend_user_run`. Only `fault` and `undef` reach it in this task, and they never call `exit`. `hello`'s `exit` goes to `do_exit`.

- [ ] **Step 1: Make the scenario fail.** `kernel_init` prints `rust_kernel: running /hello as a process` just before it starts `hello`. In `boot`, add that line before `"Hello from EL0!"`, and keep every `hello` line.
- [ ] **Step 2: Run and confirm it fails.** Run `cargo xtask test`. Expected: `missing (in order): "rust_kernel: running /hello as a process"`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and confirm it passes.** Run `cargo xtask test`. Expected: every scenario is `ok`, and the EL0-interrupt count is still above 0.
- [ ] **Step 5: Commit**

```bash
git add kernel foundation klib xtask
git commit -m "feat(exec): AddressSpace, load_elf_binary and kernel_execve; hello runs as a real process"
```

### Task 14: Demand paging and kills; `run_user` goes away

**Files:**
- Create: `kernel/src/mm/memory.rs`, `kernel/src/kernel/signal.rs`
- Modify: `foundation/src/user.rs`, `foundation/src/arch/aarch64/{entry.rs, traps.rs, paging.rs, process.rs}`, `foundation/src/arch/mod.rs`, `foundation/src/mm/mod.rs`, `klib/src/mm/layout.rs`, `kernel/src/kernel/{syscall.rs, exit.rs}`, `kernel/src/fs/{binfmt_elf.rs, read_write.rs}`, `kernel/src/init/main.rs`, `kernel/Cargo.toml`, `vmlinux/Cargo.toml`, `user/user.ld`, `user/src/bin/{hello.rs, fault.rs}`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces, in `foundation::user` (Decision 10):
  - `pub struct KernelHooks { pub syscall: fn(u64, [u64; 6]) -> i64, pub page_fault: fn(u64, FaultAccess) -> bool, pub user_fault: fn(UserFault) -> ! }`;
  - `pub fn set_kernel_hooks(h: KernelHooks)`, which panics on a second call;
  - it replaces `set_syscall_handler` and `SyscallAction`.
- Produces, in `kernel::mm::memory`: `pub fn handle_mm_fault(addr: u64, access: FaultAccess) -> bool` (`memory.c:6514-6596`, `:5427-5530`):
  - it locks `current().mm`, finds the VMA and checks `access_allowed`;
  - it calls `map_zeroed(page, page_access(prot))`. `AlreadyMapped` counts as handled;
  - it returns `false` for anything else.
- Produces, in `kernel::kernel::signal`: `pub fn user_fault_kill(f: UserFault) -> !`. It prints M3's report with the real `comm[pid]`, then `do_exit(signal_status(f.signal))`.

**Rules:**
- **The EL0 aborts:** a translation fault (`is_translation_fault`) first calls `page_fault(far, access)`. `true` → return to EL0 and run the instruction again. Otherwise, and for every other fault, → `user_fault`. The access: an instruction abort is `Exec`, `is_write_abort` is `Write`, and anything else is `Read`.
- **A kernel fault in a copy** (Task 4's check): if it is a translation fault, call `page_fault` first. `true` → return and retry. Otherwise → the fix-up.
- **`load_elf_binary`** stops populating. It maps only the pages its `write` calls touch, so the file bytes and the initial stack. `.bss` and the rest of the stack fill in on fault.
- **Deleted:**
  - `run_user`, `enter_user`, `__run_user`, `KERNEL_CONTEXT`, `.Lend_user_run`, `USER_EXIT`, `RUNNING`, `UserExit` and `UserError`;
  - the user window: its constants, `UserWindow`, its part of `boot_mappings` and `paging_init`;
  - the `nested-run` scenario and its feature.
  
  The EL0 sync stub becomes a plain `entry_handler`. `user.ld` drops both M3 asserts. Writable statics are allowed now.
- **`kernel_init` runs, each through `call_usermodehelper`, and prints each status:**
  - `/hello` (PID 6);
  - `/fault kernel` (PID 7);
  - `/fault stack` (PID 8);
  - `/undef` (PID 9).
- **`fault` reads `argv[1]`:**
  - `kernel` → read `0x4008_0000`, as in M3;
  - `stack` → print `"fault: overflowing the user stack\n"`, then recurse with a 1 KiB frame until it passes the stack VMA.
- **`hello` gains step 7:**
  - `static DATA: AtomicU64 = AtomicU64::new(0x1234_5678)` and `static BSS: AtomicU64 = AtomicU64::new(0)`;
  - it checks both start values, stores to both and reads them back;
  - it prints `"hello: .data and .bss work\n"`.
- **`hello`'s step 6 is aimed again.** Once `hello` is a process, `0x40_fff8` lies outside every VMA, so the step would only test an unmapped start. `user.ld` puts a symbol `__user_end` at the page-aligned end of `.bss`, and step 6 now writes 16 bytes from `__user_end - 8`.
  - The first 8 bytes are in the RW VMA; demand paging maps that page during the copy.
  - The next 8 bytes have no VMA, so the copy takes the fix-up and the call gives `-EFAULT`.
  - This is Review Focus 2's "runs off a mapped page".

- [ ] **Step 1: Make the scenario fail.** In `boot`, keep `hello`'s lines up to its `-EFAULT` and `-EBADF` steps and the EL0-interrupt line. Replace the rest of the program block with:
  - `"hello: .data and .bss work"` and `"rust_kernel: hello[6] exited with code 0"`;
  - `"fault: reading kernel memory at 0x40080000"`, `"fault[7]: unhandled exception: DABT (lower EL), ESR 0x"`, `"level 3 permission fault"`, `"rust_kernel: fault[7] killed by signal 11 (SIGSEGV)"`;
  - `"fault: overflowing the user stack"`, `"fault[8]: unhandled exception: DABT (lower EL), ESR 0x"`, `"translation fault"`, `"rust_kernel: fault[8] killed by signal 11 (SIGSEGV)"`;
  - `"undef[9]: unhandled exception: undefined instruction"`, `"rust_kernel: undef[9] killed by signal 4 (SIGILL)"`;
  - then the scheduler line and `"rust_kernel: boot OK, powering off"`, as before.
  
  Delete the `nested-run` scenario.
- [ ] **Step 2: Run and confirm it fails.** Run `cargo xtask test`. Expected: `missing (in order): "hello: .data and .bss work"`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected:
  - every scenario is `ok`;
  - `grep -rn "run_user\|KERNEL_CONTEXT\|USER_TEXT_BASE" foundation kernel klib` finds nothing.
- [ ] **Step 5: Commit**

```bash
git add foundation klib kernel vmlinux user xtask
git commit -m "feat(mm): demand-zero page faults; user faults kill the process; run_user and the user window are gone"
```

### Task 15: `clone`, `wait4`, `getpid`, `getppid` — and `forktest`

**Files:**
- Create: `kernel/src/kernel/fork.rs`, `user/src/bin/forktest.rs`
- Modify: `klib/src/{syscall.rs, uapi/{unistd.rs, errno.rs, signal.rs, mod.rs}}`, `klib/src/uapi/{wait.rs, sched.rs}` (new), `foundation/src/task.rs`, `foundation/src/arch/aarch64/process.rs`, `kernel/src/kernel/{syscall.rs, exit.rs, mod.rs}`, `kernel/src/mm/mmap.rs`, `kernel/src/usr/initramfs_data.rs`, `kernel/src/init/main.rs`, `user/src/sys.rs`, `xtask/src/{main.rs, scenarios.rs}`

**Interfaces:**
- Produces, in `klib::syscall`:
  - `Clone { flags: u64, newsp: u64, parent_tid: u64, tls: u64, child_tid: u64 }`;
  - `Wait4 { pid: i32, wstatus: u64, options: i32, rusage: u64 }`;
  - `Getpid` and `Getppid`;
  - the numbers in `uapi::unistd`, the new error numbers, `uapi::wait::WNOHANG`, `uapi::signal::SIGCHLD` and `uapi::sched::CSIGNAL`.
- Produces, in `foundation::task`: `pub fn fork_thread() -> Option<Arc<Thread>>` (`process.c:413-521`):
  - a new stack whose top frame is a copy of the current one, with `regs[0] = 0`;
  - its context: `x19 = 0`, `pc = ret_from_fork`, `sp =` the frame;
  - its TLS is the live `TPIDR_EL0`.
- Produces, in `kernel::mm::mmap`: `pub fn AddressSpace::duplicate(&self) -> Result<AddressSpace, i64>`.
- Produces, in `kernel::kernel::fork`: `pub fn sys_clone(flags: u64, newsp: u64) -> i64` (`fork.c:2727-2825`).
- Produces, in `kernel::kernel::exit`: `pub fn sys_wait4(pid: i32, wstatus: u64, options: i32, rusage: u64) -> i64`, `sys_getpid()` and `sys_getppid()`.
- Produces, in `user/src/sys.rs`:
  - `fork()`, `wait4(pid, *mut i32, options) -> i64`, `getpid()`, `getppid()`, `exit(code)`, and `syscall6`;
  - `read_cntvct() -> u64` and `read_cntfrq() -> u64`, for timed spins (Global Constraints);
  - `hello`'s spin becomes 20 ms of counter time.

**Rules:**
- **`sys_clone`** (Decision 15): `flags != SIGCHLD` or `newsp != 0` → `-EINVAL`. Then:
  1. `alloc_pid`;
  2. duplicate the `mm` under its lock → `-ENOMEM`;
  3. `fork_thread` → `-ENOMEM`;
  4. make the `Task` (`comm` copied);
  5. insert it under the caller's PID, then `wake_up_new_task`;
  6. return the child's PID.
- **`sys_wait4`** (`exit.c:1857-1898`):
  - checks first: unknown `options` bits → `-EINVAL`; `pid == 0`, `pid < -1` or `rusage != 0` → `-EINVAL` (M4 limits); `i32::MIN` → `-ESRCH`;
  - then `kernel_wait`'s loop, with `WNOHANG` returning 0 instead of sleeping;
  - after the reap and **after `TASKLIST` is unlocked**, `put_user_i32(wstatus, status)` if `wstatus != 0`. A fault gives `-EFAULT`, and the child stays reaped (`exit.c:1894`).
- **`sys_getppid`** is the tree's parent, which is 0 for PID 1.
- **`kernel_init` runs `/forktest` (PID 10).** After `kernel_wait` returns its status, it reaps leftover children with `kernel_wait(Any)` until `-ECHILD`, printing `rust_kernel: reaped orphan [{pid}] status 0x{status:04x}` for each.
- **`forktest`** steps. Each prints `forktest: <what> OK`, or `forktest: FAIL step N` and returns N:
  1. `getppid() == 1`.
  2. `clone(SIGCHLD | 0x100)` (`CLONE_VM`) → `-EINVAL`.
  3. Fork. The child checks `getppid()` is the parent, sets a `.data` static to 2, and exits 42. The parent's `wait4(child, &st, 0) == child`, `st == 42 << 8`, and its own static is still 1.
  4. `wait4(-1, ..)` with no children → `-ECHILD`, and `wait4(getpid(), ..)` → `-ECHILD`.
  5. Fork a child that spins for 50 ms of counter time. `wait4(child, &st, WNOHANG) == 0`, then a blocking `wait4` reaps it.
  6. `wait4(-1, &st, 0x4000_0000)` → `-EINVAL`.
  7. Fork a child that exits 0. Then `wait4(child, 0x40_0000 as *mut i32, 0)` → `-EFAULT`: that is read-only text, so `STTR` takes a permission fault. Then `wait4(child, ..)` → `-ECHILD`, because it was reaped.
  8. Orphan: fork C. C forks G and exits 0. G loops until `getppid() == 1`, then exits 7. The parent reaps C with status 0.
  
  `forktest` returns 0. With `argv[1] == "quiet"` (for Task 17's leak test), it prints only failures. It also skips step 13, which execs `hello`, and step 14, the 40 ms preemption spin, so the leak runs stay short and quiet.

- [ ] **Step 1: Write the failing tests** in `syscall.rs`: `decode_clone_backwards_order`, `decode_wait4_casts` (`pid` from `u64::MAX` is −1), `decode_getpid_getppid`.
- [ ] **Step 2: Make the scenario fail.** In `boot`, after `undef[9]`'s line, add:
  - the eight `forktest: ... OK` lines in order;
  - `"rust_kernel: forktest[10] exited with code 0"`;
  - `"rust_kernel: reaped orphan ["` and `"] status 0x0700"`.
- [ ] **Step 3: Run and confirm they fail.** Run `cargo test -p klib`, then `cargo xtask test`.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`.
- [ ] **Step 6: Commit**

```bash
git add klib foundation kernel user xtask
git commit -m "feat(fork): clone (fork) copies the address space; wait4, getpid, getppid; forktest"
```

### Task 16: `execve` from user space

**Files:**
- Modify: `klib/src/{syscall.rs, uapi/unistd.rs}`, `kernel/src/fs/exec.rs`, `kernel/src/kernel/syscall.rs`, `kernel/src/usr/initramfs_data.rs`, `user/src/sys.rs`, `user/src/bin/{forktest.rs, hello.rs}`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces, in `klib::syscall`: `Execve { filename: u64, argv: u64, envp: u64 }`.
- Produces, in `kernel::fs::exec`: `pub fn sys_execve(filename: u64, argv: u64, envp: u64) -> i64` (`exec.c:1897-1965`, `:2032`).
- `FILES` gains `("/junk", b"#!/bin/not-elf\n")`, from the kernel source, for `-ENOEXEC`.
- `hello` prints `hello: argv[1] {..}` and `hello: envp[0] {..}` when they exist.

**Rules:**
- **`sys_execve`**, before anything else and holding no lock:
  1. `strncpy_from_user` the filename into a 4096-byte buffer. A fault gives `-EFAULT`; no NUL gives `-ENAMETOOLONG`.
  2. Read the `argv` and `envp` pointer arrays with `get_user_u64` until 0.
  3. Copy each string. One with no NUL within `MAX_ARG_STRLEN` gives `-E2BIG`.
  
  More than 32 KiB of strings and pointers in total gives `-E2BIG`. Then `kernel_execve`. On success, return 0: the syscall path writes that 0 into the new frame's `x0`, as Linux does.
- **`forktest`** steps 9–13. In each, the old program must go on and print its OK line (Review Focus 1):
  - 9: `execve("/nope", ..)` → `-ENOENT`;
  - 10: `execve("/junk", ..)` → `-ENOEXEC`;
  - 11: `execve(0x50_0000 as *const u8, ..)` → `-EFAULT`;
  - 12: an `argv` holding a pointer to `0x50_0000` → `-EFAULT`;
  - 13: fork. The child runs `execve("/hello", ["hello", "from-exec"], ["K=V"])`. The parent's `wait4` gives status 0.

- [ ] **Step 1: Write the failing test** in `syscall.rs`: `decode_execve`.
- [ ] **Step 2: Make the scenario fail.** In `boot`, after `forktest`'s step-8 line, add:
  - the four exec-error OK lines;
  - `"hello: argv[1] from-exec"` and `"hello: envp[0] K=V"`;
  - `"forktest: fork+exec+wait OK"`.
- [ ] **Step 3: Run and confirm they fail.**
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`.
- [ ] **Step 6: Commit**

```bash
git add klib kernel user xtask
git commit -m "feat(exec): execve from user space; a failed exec leaves the caller running"
```

---

## Part 5 — init and preemption

### Task 17: `/init` is PID 1, `reboot`, and the leak self-test

**Files:**
- Create: `user/src/bin/init.rs`, `kernel/src/kernel/reboot.rs`
- Modify: `klib/src/{syscall.rs, uapi/unistd.rs}`, `klib/src/uapi/reboot.rs` (new), `kernel/src/kernel/{syscall.rs, mod.rs, sched/selftest.rs}`, `kernel/src/init/main.rs`, `kernel/src/usr/initramfs_data.rs`, `kernel/Cargo.toml`, `vmlinux/Cargo.toml`, `user/src/sys.rs`, `xtask/src/{main.rs, scenarios.rs}`

**Interfaces:**
- Produces, in `klib::syscall`: `Reboot { magic1: i32, magic2: i32, cmd: u32, arg: u64 }`, and the reboot numbers in `klib::uapi::reboot`.
- Produces, in `kernel::kernel::reboot`: `pub fn sys_reboot(magic1: i32, magic2: i32, cmd: u32, arg: u64) -> i64` (`reboot.c:738-760`). Bad magic gives `-EINVAL`. `POWER_OFF` prints `reboot: Power down` and powers off. Any other `cmd` gives `-EINVAL`.
- Produces: the `/init` program, and a kernel feature `test-init-exit`, forwarded by `vmlinux`.

**Rules:**
- **`kernel_init`** (`init/main.c:1554-1628`), in order:
  1. the exit/wait self-test (PIDs 2–5);
  2. **the leak self-test** (Review Focus 4). `call_usermodehelper(b"/forktest", &[b"forktest", b"quiet"])` once as a warm-up, then reap orphans, then record `nr_free_pages()`. Five more runs, each followed by reaping orphans. Then the count must be equal: print `rust_kernel: leak self-test OK (5 runs of forktest, free pages unchanged)`, or panic with both numbers;
  3. the scheduler self-test (Task 8);
  4. `kernel_execve(b"/init", &[b"init"], &[b"HOME=/", b"TERM=linux"])`. With `test-init-exit`, `argv` is `["init", "exit"]`;
  5. on error, panic with Linux's "No working init found." text;
  6. return, which drops into `/init` through `ret_from_fork`.
- **`/init`** runs these in order: `/hello`, `/fault kernel`, `/fault stack`, `/undef`, `/forktest`. For each:
  - fork; the child `execve`s, or exits 127;
  - then `wait4(-1, &st, 0)` until that child is reaped;
  - a child that exited prints `init: {name}[{pid}] exited with code {c}`;
  - a child that was killed prints `init: {name}[{pid}] killed by signal {n}`;
  - any other child is an orphan and prints `init: reaped orphan [{pid}]`.
  
  After the last one, `reboot(MAGIC1, MAGIC2, POWER_OFF, 0)`. If it returns, `init` prints the error and exits 1. With `argv[1] == "exit"`, it exits 3 at once.
- **`kernel_init` no longer runs the programs itself.** Its `call_usermodehelper` runs of `hello`, `fault`, `undef` and `forktest`, its "exited with code" lines and the EL0-interrupt check all go away. `init` prints the status lines now, and Task 18's preemption step replaces the EL0-interrupt check. The kill report (`fault[N]: unhandled exception…`) stays in the kernel.
- **The PIDs of `init`'s children are not pinned.** The leak test uses up a number of PIDs that depends on `forktest`. So the scenario pins each line as two strings: `"init: hello["` then `"] exited with code 0"`.

- [ ] **Step 1: Write the failing test** in `syscall.rs`: `decode_reboot`.
- [ ] **Step 2: Make the scenarios fail.**
  - Rewrite `boot`'s tail after the exit/wait self-test line:
    - the leak line, then the scheduler line;
    - `hello`'s lines, `"init: hello["`, `"] exited with code 0"`;
    - both `fault` reports with `"init: fault["`, `"] killed by signal 11"` (twice);
    - `undef`'s with `"] killed by signal 4"`;
    - `forktest`'s lines, `"init: reaped orphan ["`, `"init: forktest["`, `"] exited with code 0"`;
    - and last `"reboot: Power down"`.
  - Replace `"boot OK"` in other scenarios' `must_not_contain` lists with `"reboot: Power down"`.
  - Add `init-exit`: `must_contain` `"Kernel panic - not syncing: Attempted to kill init! exitcode=0x00000300"`.
  - Set `boot`'s timeout to 60 s. Record the measured boot time in the ledger. If a run takes more than 30 s, shorten the timed spins first.
- [ ] **Step 3: Run and confirm they fail.**
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`. Record the leak test's free-page count in the ledger.
- [ ] **Step 6: Commit**

```bash
git add klib kernel vmlinux user xtask
git commit -m "feat(init): PID 1 execs /init, which runs the tests and calls reboot(POWER_OFF); leak self-test"
```

### Task 18: Preemption on the way back to EL0, and `sched_yield`

**Files:**
- Modify: `foundation/src/user.rs`, `foundation/src/arch/aarch64/traps.rs`, `klib/src/{syscall.rs, uapi/unistd.rs}`, `kernel/src/kernel/{syscall.rs, sched/core.rs}`, `user/src/sys.rs`, `user/src/bin/forktest.rs`, `xtask/src/scenarios.rs`

**Interfaces:**
- Produces:
  - `KernelHooks` gains `pub exit_to_user: fn()`;
  - `el0t_64_sync_handler` and `el0t_64_irq_handler` call it last, in Rust, before the stub's `b ret_to_user`. The policy check on `ret_to_user`'s first instruction stays as it is;
  - `kernel::sched::exit_to_user_mode()`: `while need_resched() { schedule() }` (`kernel/entry/common.c:42-55`);
  - `Syscall::SchedYield` and `sys_sched_yield() -> i64` (`fair.c:10377-10414`): `yield_entity` on the current task under `RQ`, then `schedule()`, then return 0;
  - `sys::sched_yield()`. The step below also uses Task 15's `read_cntvct` and `read_cntfrq`.

**Rules:**
- **`forktest` step 14** (the test for this task):
  1. `sched_yield() == 0`.
  2. Fork a child that spins for about 40 ms of counter time.
  3. The parent spins for 40 ms of counter time too, reading `CNTVCT_EL0` in a loop. A gap of at least one tick period (`CNTFRQ / 250`) between two reads means it was switched out while the child ran.
  4. The parent needs at least one gap → `forktest: a spinning child preempted its parent OK`. Then it reaps the child.
  
  Before this task, nothing switches a task at EL0, so the step fails.
- A QEMU stall can also make a gap. That can only make the step pass wrongly, never fail it.

- [ ] **Step 1: Write the failing test** in `syscall.rs`: `decode_sched_yield`.
- [ ] **Step 2: Make the scenario fail.** In `boot`, add `"forktest: a spinning child preempted its parent OK"` after `"forktest: fork+exec+wait OK"`.
- [ ] **Step 3: Run and confirm it fails.** Expected: `forktest: FAIL step 14`.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run and confirm it passes.** Run `cargo test -p klib`, then `cargo xtask test`. Expected: every scenario is `ok`. Run it 3 times, and record any flake in the ledger.
- [ ] **Step 6: Commit**

```bash
git add foundation klib kernel user xtask
git commit -m "feat(sched): preempt on the way back to EL0 when the tick asks; sched_yield"
```

### Task 19: The two-process register test (Q8), and README

**Files:**
- Create: `user/src/bin/spin.rs`
- Modify: `user/src/sys.rs`, `user/src/bin/init.rs`, `kernel/src/usr/initramfs_data.rs`, `xtask/src/{main.rs, scenarios.rs}`, `README.md`

**Interfaces:**
- Produces, in `user/src/sys.rs`: `pub fn check_registers(id: u64, rounds: u64) -> u64`, the number of mismatches. One `asm!` block:
  1. save `x19`–`x28` on the stack;
  2. load `x19 + k` (k = 0..9) with `(id << 32) | (0x1900 + k)`, and `TPIDR_EL0` with `(id << 32) | 0x7e1d`;
  3. count `rounds` down with `subs`/`b.ne`;
  4. compare all eleven values and count the mismatches into `x0`;
  5. restore `x19`–`x28`.
  
  Rust may not name `x19` as an operand, which is why the block saves and restores them itself.
- `spin` reads its `id` from `argv[1]` (`1` or `2`). It runs `ROUNDS = 8` rounds of `check_registers(id, ITERATIONS)`:
  - each round prints `spin {id}: round {r} OK`, or `spin {id}: FAIL round {r}` and exits 1;
  - then it prints `spin {id}: done` and exits 0.
- `init` forks `spin 1` and `spin 2` back to back after `forktest`, then reaps both.

**Rules:**
- `ITERATIONS` must make one round take at least 3 ticks of CPU time. Measure this with `read_cntvct` in a calibration run, and record the value in the ledger.
- **The order pins prove interleaving** (Q8 A):
  - `"spin 1: round 2 OK"`, `"spin 2: round 4 OK"`, `"spin 1: round 6 OK"`, `"spin 2: round 8 OK"`;
  - each pin needs the other process to have made progress in between. Without preemption, `spin 1` would finish all its rounds first, and `"spin 1: round 6 OK"` would come before `"spin 2: round 4 OK"`;
  - `must_not_contain` gains `"spin 1: FAIL"` and `"spin 2: FAIL"`.
- **`README.md`:**
  - Status: M4 built;
  - the boot output from a real run;
  - the scenario list: `kstack-overflow` and `init-exit` added, `nested-run` gone;
  - the user programs;
  - the boot now ends in `reboot: Power down`.

- [ ] **Step 1: Make the scenario fail.** In `boot`, before `"reboot: Power down"`, add the four pins, `"spin 1: done"`, `"spin 2: done"`, `"init: spin["` and `"] exited with code 0"` twice.
- [ ] **Step 2: Run and confirm it fails.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run and confirm it passes.** Run `cargo xtask test` 3 times. Expected: every scenario is `ok` each time.

  This meets the M4 exit test: two processes interleave under preemption with their registers intact; fork+exec+wait works; the ELF parser is host-tested.
- [ ] **Step 5: Update `README.md`** as listed above.
- [ ] **Step 6: Commit**

```bash
git add user kernel xtask README.md
git commit -m "test(sched): two spinning processes keep x19-x28 and TPIDR_EL0 across preemption; README for M4"
```

---

## After M4

1. **Close step.** Update `docs/study/04-processes.md` with what really happened:
   - the boot-stack figure, and whether the fallback was needed;
   - the scheduler self-test's runtimes, the spin `ITERATIONS`, and the leak test's count;
   - the rulings made while executing;
   - the fact that cache maintenance and the TLB sequences were checked only on QEMU.
2. **Decide again before M5 and M6:**
   - copy-on-write `fork` (Q3 B), with page counts and break-before-make;
   - ASIDs instead of a full TLB flush on each switch, and lazy TLB for kernel threads;
   - moving the kernel image into the high half (Q1 B);
   - `brk`, `mmap` and `munmap`, which M6's C library needs;
   - signals: `SIGCHLD`, `-ERESTARTSYS`, and a default action for each signal;
   - FP/SIMD state per task (busybox's C library uses it);
   - wake-up preemption (`check_preempt_wakeup_fair`).
3. **M7** makes `CURRENT`, `LAST`, `NEED_RESCHED`, the run queue and the loaded-table record per CPU:
   - `current` moves into `SP_EL0` or `TPIDR_EL1`;
   - the `RQ` lock is handed across the switch as Linux does (`core.c:5229-5265`);
   - `UserPageTable::drop` must handle a table that is loaded on another CPU.
