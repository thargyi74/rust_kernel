# 04 — Processes, scheduling, fork/exec/exit, address spaces and page faults (ARM64)

**Linux reference:** v7.3 (`c03c1a14507d`), in `reference/linux`

**Scope:** the M4 path. A task is born (`clone`), gets a program (`execve` with the ELF loader), runs at EL0 in its own address space, takes page faults, is preempted by the timer, and dies (`exit`) until its parent reaps it (`wait4`). The scheduler is EEVDF. Signals, files and TTYs come later (M5, M6). Multi-core comes in M7.

**Citations:** Linux paths are relative to `reference/linux`. Our paths (`foundation/…`, `klib/…`, `kernel/src/…`, `user/…`, `xtask/…`) are relative to the project root, after M3. Both trees have a `kernel/` folder: `kernel/sched/…`, `kernel/fork.c` and `kernel/exit.c` are Linux; `kernel/src/…` is ours.

## Files read

- `include/linux/sched.h`:
  - `:107-122` (task states: `TASK_RUNNING`, `TASK_INTERRUPTIBLE`, `EXIT_ZOMBIE`, `EXIT_DEAD`, `TASK_DEAD`, `TASK_NEW`);
  - `:572-597` (`struct sched_entity`: `vruntime`, `deadline`, `vlag`, `slice`);
  - `:835-1190` (`struct task_struct`, the fields below), `:1684` (`thread`), `:1798`, `:1818` (`PF_EXITING`, `PF_KTHREAD`).
- `arch/arm64/kernel/process.c:413-521` (`copy_thread`), `:523-542` (`tls_thread_switch`), `:576-579` (`entry_task_switch`), `:730-778` (`__switch_to`).
- `arch/arm64/kernel/entry.S:817-844` (`cpu_switch_to`), `:850-859` (`ret_from_fork`), `:868` (`call_on_irq_stack`).
- `arch/arm64/include/asm/processor.h:56`, `:81` (`TASK_SIZE_64`, `STACK_TOP_MAX`), `:136-153` (`cpu_context`, `thread_struct`), `:339-345` (`start_thread`).
- `arch/arm64/include/asm/memory.h:115-142` (`THREAD_SIZE`, `THREAD_ALIGN`, `IRQ_STACK_SIZE`, `OVERFLOW_STACK_SIZE`).
- `arch/arm64/include/asm/mmu_context.h:226-248` (`enter_lazy_tlb`, `__switch_mm`); `arch/arm64/mm/context.c:215-271` (`check_and_switch_context`), `:349-371` (`cpu_do_switch_mm`).
- `kernel/sched/core.c`:
  - `:1195-1244` (`__resched_curr`, `resched_curr`), `:4826-4834` (`sched_fork`), `:4964-4997` (`wake_up_new_task`);
  - `:5229-5265` (`prepare_lock_switch`, `finish_lock_switch`), `:5341-5437` (`finish_task_switch`), `:5443-5468` (`schedule_tail`);
  - `:5473-5537` (`context_switch`), `:5782-5810` (`sched_tick`);
  - `:7111-7292` (`__schedule`), `:7294-7308` (`do_task_dead`), `:7366-7378` (`schedule`), `:7594-7612` (`preempt_schedule_irq`), `:10673-10682` (`sched_prio_to_weight`).
- `kernel/sched/sched.h:150-175` (`NICE_0_LOAD`); `kernel/entry/common.c:42-55` (`__exit_to_user_mode_loop`), `:137-145` (`raw_irqentry_exit_cond_resched`).
- `kernel/sched/fair.c`:
  - `:85` (`sysctl_sched_base_slice`), `:303-309` (`calc_delta_fair`), `:583-643` (`entity_key`, the lag and `V` derivation);
  - `:749` (`avg_vruntime`), `:922-970` (`vruntime_eligible`, `entity_eligible`), `:1168-1256` (`pick_eevdf`), `:1289-1312` (`update_deadline`);
  - `:2223-2272` (`update_curr`), `:6382-6528` (`place_entity`), `:15340` (`task_tick_fair`).
- `kernel/fork.c:915-930` (`dup_task_struct`), `:1527-1604` (`dup_mm`, `copy_mm`), `:2021-2557` (`copy_process`, the steps below), `:2727-2825` (`kernel_clone`), `:2862-2924` (`fork`, `clone`).
- `kernel/exit.c:647-680` (`find_new_reaper`), `:748-789` (`exit_notify`), `:906-1029` (`do_exit`), `:1094-1143` (`exit`, `exit_group`), `:1184-1291` (`wait_task_zombie`, up to its `release_task` call), `:1615-1632` (waking the parent), `:1684-1744` (`do_wait`), `:1857-1927` (`kernel_wait4`, `wait4`).
- `fs/exec.c:258-293` (`bprm_mm_init`), `:843-913` (`exec_mmap`), `:1136-1240` (`begin_new_exec`, up to `flush_thread`), `:1760-1791` (`search_binary_handler`), `:1843-1895` (`bprm_execve`), `:1897-1965` (`do_execveat_common`).
- `fs/binfmt_elf.c:164-358` (`create_elf_tables`, the stack layout), `:412-458` (`elf_load`), `:622-634` (`make_prot`), `:829-1376` (`load_elf_binary`).
- `include/linux/mm_types.h:923-991` (`struct vm_area_struct`), `:1175-1320` (`struct mm_struct`).
- `mm/mmap.c:117-216` (`brk`), `:918-924` (`find_vma`), `:1708` (`dup_mmap`).
- `mm/memory.c:1161-1201` (`__copy_present_ptes`), `:3985-4102` (`wp_page_copy`), `:4380-4473` (`do_wp_page`), `:4695-4701` (`do_pte_missing`), `:5427-5530` (`do_anonymous_page`), `:6514-6596` (`handle_pte_fault`).
- `arch/arm64/mm/fault.c:409-440` (`__do_kernel_fault`), `:605-840` (`do_page_fault`), `:842-853` (`do_translation_fault`), `:917-933` (`fault_info`).
- `arch/arm64/mm/extable.c:23-116` (`insn_may_access_user`, the fix-up handlers, `fixup_exception`); `arch/arm64/include/asm/extable.h:18-22`; `arch/arm64/lib/copy_from_user.S:24`, `:64-81`.
- Also, for the boot end and the ABI: `init/main.c:681-732`, `:1472-1484`, `:1554-1627`; `kernel/reboot.c:8`, `:721`, `:738`; `include/uapi/linux/reboot.h:9-10`, `:33`; `arch/arm64/Kconfig:111`, `:1821-1828`, `:1983-2002`; `arch/arm64/include/asm/unistd.h:5-28`; `arch/arm64/include/asm/elf.h:97`; `arch/arm64/kernel/cpufeature.c:2597-2602`.

## How Linux does it

Five flows, in the order they first run during a boot.

### Flow 1: from the boot thread to the first user process

1. `rest_init()` (`init/main.c:681`) creates PID 1 with `kernel_clone()`, giving it a kernel function, `kernel_init` (`:683-687`, `:697`). The boot thread itself becomes the idle task, PID 0: it ends in `cpu_startup_entry()` (`:732`).
2. PID 1 starts life as a kernel thread. `copy_thread()` puts the function in `x19` and its argument in `x20`, and zeroes the user frame (`process.c:500-505`). Every new task starts at `ret_from_fork` (`process.c:510`). That code calls `schedule_tail`, then calls `x19` if it is not zero (`entry.S:850-854`).
3. `kernel_init()` (`init/main.c:1554`) runs `/sbin/init` and the other names through `run_init_process()` → `kernel_execve()` (`:1472-1484`, `:1621`). If none works, it panics with "No working init found" (`:1627`).
4. Exec replaces the frame at the top of PID 1's kernel stack (Flow 3b). `kernel_init` returns. `ret_from_fork` then falls through to `ret_to_user` (`entry.S:855-858`), and PID 1 is at EL0.

### Flow 2: from a timer tick to a task switch

1. The tick calls `sched_tick()` (`core.c:5782`). It takes the run-queue lock and calls the class's `task_tick` (`:5797`, `:5810`). For normal tasks that is `task_tick_fair` (`fair.c:15340`) → `entity_tick` → `update_curr`.
2. **`update_curr`** (`fair.c:2223-2272`) charges the running task. Real time `delta_exec` becomes virtual time: `vruntime += delta_exec * NICE_0_LOAD / weight` (`:2250`, `calc_delta_fair`, `:303-309`). Then `update_deadline` (`:1289-1312`) checks the request. Once `vruntime` passes `deadline`, the task has used its slice. It gets a new deadline, `vd = vruntime + slice / weight` (`:1305`), and `update_curr` asks for a reschedule (`:2268-2269`).
3. **Asking is only a flag.** `__resched_curr` sets `TIF_NEED_RESCHED` (or its lazy form) in the running task's flags (`core.c:1217`). Nothing switches yet.
4. **The switch happens on the way out to EL0.** `__exit_to_user_mode_loop` sees the flag and calls `schedule()` (`kernel/entry/common.c:53-55`). Kernel code can also be preempted, but only with `CONFIG_PREEMPT`, through `preempt_schedule_irq` on return from an EL1 interrupt (`common.c:137-145`, `core.c:7594-7612`).
5. **`__schedule()`** (`core.c:7111-7292`) masks IRQs and takes the run-queue lock (`:7137`, `:7158`). If the task is not `TASK_RUNNING` (it wants to sleep), it is taken off the queue (`:7192`). Then `pick_next_task` (`:7199`) asks the classes in turn. For normal tasks, the fair class calls `pick_eevdf`.
6. **`pick_eevdf`** (`fair.c:1187-1256`) applies EEVDF's two rules (`:1168-1186`). First, a task must be *eligible*: the system owes it service, so its lag is not negative. Of the eligible tasks, it takes the one with the earliest virtual deadline. The tree is sorted by deadline. Each node also stores the smallest `vruntime` below it, so a whole subtree with no eligible task can be skipped (`:1223-1250`).
7. **`context_switch()`** (`core.c:5473-5537`) changes the address space first (`switch_mm_irqs_off`, `:5512`). A kernel thread borrows the previous `mm` ("lazy TLB", `:5494-5501`). Then `switch_to` (`:5533`) → `__switch_to` (`process.c:730-778`). That function swaps the per-task CPU state, such as the user TLS register (`tls_thread_switch`, `:523-542`), runs `dsb(ish)` (`:756`), and calls `cpu_switch_to`.
8. **`cpu_switch_to`** (`entry.S:817-844`) saves `x19`–`x29`, `sp` and `lr` into the old task, then loads the new task's values. It also puts the new task pointer in `SP_EL0` (`:838`): at EL1, ARM64 Linux keeps `current` there.
9. **The run-queue lock crosses the switch.** The old task takes it in `__schedule`. The *new* task releases it in `finish_task_switch` (`core.c:5382`). `prepare_lock_switch` tells lockdep about this hand-off (`:5229-5251`). A brand-new task makes the same call through `schedule_tail` (`:5443-5468`).
10. **A dead task never frees its own stack.** It is still running on that stack when it calls `__schedule` for the last time. The next task frees it: `finish_task_switch` sees `TASK_DEAD` and calls `put_task_stack` (`core.c:5418-5431`).

**The EEVDF numbers** (`fair.c:583-643`). The weight of nice 0 is 1024 (`core.c:10678`). On 64-bit it is scaled up by 10 bits, so `NICE_0_LOAD = 1 << 20` (`sched/sched.h:150`, `:175`). The *virtual time* `V` is the weighted average of the queued tasks' `vruntime`. A task's lag is `w_i * (V - v_i)`, and it is eligible when `v_i <= V`. To avoid a division, Linux keeps `Σ(v_i - v0) * w_i` and `Σ w_i` relative to a moving zero point `v0`, and compares cross-multiplied, with 128-bit arithmetic (`fair.c:922-949`). A newly placed task gets `vruntime = V - lag`, and half a slice for its first deadline (`place_entity`, `fair.c:6505`, `:6522`, `:6527`). The base slice is 0.7 ms (`fair.c:85`).

**The switch of address space** (`mmu_context.h:236-248`, `context.c:215-271`, `:349-371`). The kernel lives only in `TTBR1`. A kernel thread gets a reserved, empty `TTBR0` (`mmu_context.h:226-234`). A user `mm` has an ASID with a generation number. On rollover the TLB is flushed once, not on every switch. `cpu_do_switch_mm` first points `TTBR0` at the reserved table, then writes the ASID into `TTBR1` and the new table into `TTBR0`, then runs `isb` (`context.c:349-371`).

### Flow 3a: fork (`clone`)

1. ARM64 has no `fork` system call for 64-bit programs: `__ARCH_WANT_SYS_FORK` is defined only under `CONFIG_COMPAT` (`asm/unistd.h:5-17`). The C library's `fork()` is `clone(SIGCHLD, 0, …)`. ARM64 selects `CLONE_BACKWARDS` (`Kconfig:111`), so the argument order is `clone(flags, newsp, parent_tid, tls, child_tid)` (`fork.c:2891-2894`). The low byte of `flags` is the exit signal (`:2914-2918`).
2. `kernel_clone()` (`fork.c:2727-2825`) calls `copy_process()` (`:2781`), then `wake_up_new_task()` (`:2812`), and returns the child's PID to the parent.
3. **`copy_process()`** (`fork.c:2021`) runs the copies in a fixed order:
   - `dup_task_struct` (`:2142`): a new `task_struct` and a new kernel stack (`:930`);
   - `sched_fork` (`:2289`): state `TASK_NEW`, so nothing can wake it early (`core.c:4834`);
   - `copy_files`, `copy_mm`, `copy_thread` (`fork.c:2307`, `:2321`, `:2330`);
   - `alloc_pid` (`:2337`), then `pid`/`tgid` (`:2396-2402`) and the parent links (`:2480-2482`, `:2550`).
4. **`copy_mm`** (`fork.c:1568-1603`) shares the `mm` for `CLONE_VM` (threads), or calls `dup_mm` (`:1591-1595`). `dup_mm` copies the `mm_struct` and calls `dup_mmap` (`:1543`), which copies every VMA and its page tables (`mm/mmap.c:1708`, `copy_page_range`, `memory.c:1589`).
5. **Copy-on-write.** For a private writable mapping, `__copy_present_ptes` write-protects the page table entry in *both* parent and child (`memory.c:1190-1193`). Both now share the page read-only. The first write by either one faults, and that fault makes the copy (Flow 4). Pages that a fault can fill again (no `anon_vma`) are not copied at all (`vma_needs_copy`, `:1563-1586`).
6. **`copy_thread`** (`process.c:413-521`) copies the parent's user frame to the top of the child's kernel stack and sets the child's `x0 = 0` (`:435-436`). This is why `fork` returns 0 in the child. It also copies the user TLS register (`:442`). The child's saved context gets `pc = ret_from_fork` and `sp = ` the frame (`:510-511`).
7. **`wake_up_new_task`** (`core.c:4964-4997`) sets `TASK_RUNNING` and puts the child on a run queue (`:4971`, `:4986`). The child's first run goes `cpu_switch_to` → `ret_from_fork` → `schedule_tail` → `ret_to_user` with `x0 = 0`.

### Flow 3b: exec (`execve`)

1. `do_execveat_common()` (`exec.c:1897-1965`) builds a `linux_binprm`. `bprm_mm_init` makes a **new, empty `mm`** with one stack VMA (`:258-293`, `:279`). The argument and environment strings are copied into that new stack *while the old program still exists* (`:1922-1947`).
2. `search_binary_handler()` (`exec.c:1760-1791`) asks each format in turn. `-ENOEXEC` means "not mine, try the next one" (`:1779-1783`).
3. **`load_elf_binary()`** (`binfmt_elf.c:829`) checks the header: magic, `ET_EXEC` or `ET_DYN`, and `e_machine == EM_AARCH64` (`elf.h:97`, `binfmt_elf.c:854-859`). It reads the program headers (`:866`), opens a `PT_INTERP` interpreter if there is one (`:879-931`), and reads `PT_GNU_STACK` (`:941`).
4. **The point of no return.** `begin_new_exec()` (`exec.c:1136`) sets `point_of_no_return` (`:1161`). Before it, an error goes back to the old program as a return value. After it, an error kills the process with `SIGSEGV` (`:1887-1888`). `exec_mmap()` (`:843-913`) installs the new `mm` (`:884`) and activates it (`:897`). The old `mm` is torn down only later, after the switch (`:907`).
5. **Mapping the segments.** For each `PT_LOAD` (`binfmt_elf.c:1049`), `make_prot` turns `PF_R/W/X` into `PROT_*` (`:622-634`, `:1052`). `elf_load` maps the file part and zero-fills the rest of the last page. A larger `p_memsz` (the `.bss`) becomes an anonymous mapping (`:412-458`, `:1188`). Each segment is checked: `p_filesz <= p_memsz`, and the end must not pass `TASK_SIZE` or overflow (`:1226-1231`). The highest end becomes the start of `brk` (`:1241-1242`, `:1330`).
6. **The new stack** (`create_elf_tables`, `binfmt_elf.c:164-358`) is, from `sp` upward: `argc`, the `argv` pointers, `NULL`, the `envp` pointers, `NULL`, then the auxiliary vector (`:300-358`). The auxiliary vector has `AT_PAGESZ`, `AT_PHDR`, `AT_PHNUM`, `AT_ENTRY`, `AT_RANDOM` (16 random bytes) and `AT_EXECFN` (`:249-273`). The C library reads it at start-up.
7. **`start_thread`** (`processor.h:339-345`) zeroes every register in the frame and sets `pc = e_entry`, `pstate = EL0t` and `sp` (`binfmt_elf.c:1376`). The system call "returns" into the new program.

### Flow 4: a page fault

1. A translation fault on a low (`TTBR0`) address goes to `do_page_fault()` (`fault.c:842-853`). Access-flag and permission faults go there directly (`fault_info`, `:917-933`).
2. **`do_page_fault()`** (`fault.c:605-840`) first sorts the fault by kind: an instruction fetch needs `VM_EXEC`, a write needs `VM_WRITE`, and a read is satisfied by any of `VM_READ/WRITE/EXEC` (`:637-661`). With no `mm`, or in an atomic context, it goes straight to `no_context` (`:625`).
3. A kernel fault on a user address is allowed only from an instruction listed in the exception table (`insn_may_access_user`, `:663-670`). Anything else dies: "access to user memory outside uaccess routines".
4. It finds the VMA (`lock_mm_and_find_vma`, `:734`). No VMA gives `SEGV_MAPERR` (`:737`). A VMA without the needed right gives `SEGV_ACCERR` (`:741-746`). Otherwise it calls `handle_mm_fault` (`:756`).
5. **`handle_pte_fault()`** (`memory.c:6514-6596`). An empty entry goes to `do_pte_missing` (`:6558`) → `do_anonymous_page` for memory with no file (`:4695-4701`). A write to a present, read-only entry goes to `do_wp_page` (`:6582`).
6. **`do_anonymous_page`** (`memory.c:5427-5530`). A read fault maps the shared zero page, read-only (`:5447-5451`). A write fault allocates a new zeroed page and maps it (`:5482`, `:5519`).
7. **`do_wp_page`** (`memory.c:4380-4473`). If the page has only one user, it is simply made writable again (`:4450-4458`). Otherwise `wp_page_copy` copies it (`:4014`). Then it uses **break-before-make**: clear the entry and flush the TLB (`ptep_clear_flush`, `:4073`), and only then set the new entry (`:4077`).
8. **The result.** For a user fault, a bad area gets a signal (`fault.c:832`). For a kernel fault, `__do_kernel_fault` (`:409`) first tries `fixup_exception` (`:418`). If the faulting instruction is in the exception table, the saved `pc` is moved to its fix-up code, and the copy returns `-EFAULT` (`extable.c:44-66`, `:95-116`).

**How `copy_from_user` uses this.** The copy loop uses `ldtrb` (`copy_from_user.S:24`). It is an *unprivileged* load: at EL1, it checks the page as if EL0 made the access. A kernel address therefore faults, even though the kernel could read it. Each such instruction has an entry `{insn, fixup}` in `__ex_table`, stored as relative offsets (`extable.h:18-22`). The fix-up returns the number of bytes not copied (`copy_from_user.S:71-81`).

### Flow 5: exit and wait

1. `exit(code)` stores `(code & 0xff) << 8` (`exit.c:1096`). `exit_group` does the same for every thread (`:1140`). A task killed by a signal stores the signal number instead. So `wait4` reports `WEXITSTATUS = status >> 8`, or `WTERMSIG = status & 0x7f`.
2. **`do_exit()`** (`exit.c:906-1029`) sets `PF_EXITING` (`:928`). If PID 1 dies, the kernel panics: "Attempted to kill init!" (`:939-940`). Then it records `exit_code` (`:955`), drops the `mm` (`exit_mm`, `:974`), releases files, and calls `exit_notify` (`:998`).
3. **`exit_notify()`** (`exit.c:748-789`) gives the dying task's children to a new parent. That is normally PID 1, the "child reaper" (`find_new_reaper`, `:647-680`, `:755`). The task becomes `EXIT_ZOMBIE` (`:760`) and signals its parent (`:767`). If nobody will wait for it, it is reaped at once (`:776-788`).
4. The task's last act is `do_task_dead()` (`exit.c:1029`, `core.c:7294-7308`). It sets `TASK_DEAD` and calls `__schedule` for the last time. The next task frees the stack (Flow 2, step 10).
5. **`wait4()`** (`exit.c:1916`) → `kernel_wait4` (`:1857-1898`) → `do_wait` (`:1721-1744`). That is the classic sleep loop: join the parent's `wait_chldexit` queue, set `TASK_INTERRUPTIBLE`, scan the children, and call `schedule()` if none is ready (`:1727-1738`). With no children at all, it returns `-ECHILD` (`:1684`). The dying child wakes the queue (`__wake_up_parent`, `:1628-1632`).
6. **`wait_task_zombie()`** (`exit.c:1184-1291`) claims the zombie with a `cmpxchg` from `EXIT_ZOMBIE` to `EXIT_DEAD` (`:1210`), so only one waiter can win. It saves the status (`:1276`) and calls `release_task` (`:1291`), which frees the PID and drops the last references. `kernel_wait4` copies the status to user memory with `put_user` (`:1894`).

### The system calls M4 needs

| Number | Name | Linux | Note |
|---|---|---|---|
| 93, 94 | `exit`, `exit_group` | `exit.c:1094`, `:1138` | M3 already has both (`syscall.tbl:120-121`) |
| 220 | `clone` | `fork.c:2891` | `fork()` is `clone(SIGCHLD, 0, …)` (`syscall.tbl:264`) |
| 221 | `execve` | `exec.c:2032` | `syscall.tbl:265` |
| 260 | `wait4` | `exit.c:1916` | `syscall.tbl:309` |
| 172, 173 | `getpid`, `getppid` | — | `syscall.tbl:213-214` |
| 124 | `sched_yield` | — | `syscall.tbl:159` |
| 142 | `reboot` | `reboot.c:738` | magic numbers `0xfee1dead`, `672274793`; `POWER_OFF = 0x4321fedc` (`uapi/linux/reboot.h:9-10`, `:33`, `syscall.tbl:179`) |

`brk` (214), `mmap` (222) and `munmap` (215) are not needed for M4's tests. They come with M6 (busybox's C library uses them).

## Key data structures

- **`struct task_struct`** (`sched.h:835`). It is reference-counted, freed by `__put_task_struct` (`fork.c:782`). Fields M4 needs:
  - `__state` (`sched.h:843`), `stack` (`:854`) and `flags` (`:857`);
  - `se`, the scheduling entity (`:889`), and `sched_class` (`:896`);
  - `mm` and `active_mm` (`:980-981`);
  - `exit_state`, `exit_code` and `exit_signal` (`:985-987`);
  - `pid` and `tgid` (`:1080-1081`);
  - `real_parent` and `parent` (`:1094`, `:1097`), with `children` and `sibling` (`:1102-1103`);
  - `comm` (`:1190`), and `thread`, the ARM64 state (`:1684`).
- **`struct cpu_context`** (`processor.h:136-150`): `x19`–`x28`, `fp`, `sp` and `pc`, saved by `cpu_switch_to`. It is the first field of `thread_struct` (`:152-153`).
- **The kernel stack**: 16 KiB (`THREAD_SHIFT` 14, `memory.h:115`, `:124`, `:131`), aligned to 32 KiB (`THREAD_ALIGN`, `:138`). The user frame (`pt_regs`) sits at its top. The IRQ stack is 16 KiB per CPU (`:140`), and the overflow stack 4 KiB (`:142`).
- **`struct sched_entity`** (`sched.h:572-597`): `load` (the weight), `run_node`, `deadline`, `min_vruntime` (the smallest in its subtree), `on_rq`, `exec_start`, `vruntime`, `vlag` and `slice`.
- **`struct mm_struct`** (`mm_types.h:1175`). It has two counts. `mm_users` counts the tasks that use it (`:1223`); when it reaches zero, the mappings go. `mm_count` counts references to the structure (`:1189`); when it reaches zero, the structure is freed. Its other fields: `mm_mt`, the VMA tree (`:1192`), `pgd` (`:1202`), `mmap_lock` (`:1250`), the segment bounds and `brk` (`:1304-1306`) and the arch `context`, the ASID (`:1320`).
- **`struct vm_area_struct`** (`mm_types.h:923`): `[vm_start, vm_end)` (`:929-930`), `vm_mm`, `vm_page_prot` (`:939-940`), `vm_flags` (`:949`), `anon_vma` (`:983`), `vm_ops`, `vm_pgoff` and `vm_file` (`:986-991`). `find_vma` returns the first VMA that ends above an address (`mmap.c:918-924`).
- **`struct linux_binprm`**: the exec in progress. It holds the new `mm`, the stack pointer `p`, `argc`/`envc` and `point_of_no_return`.
- **`struct exception_table_entry`** (`extable.h:18-22`): `insn` and `fixup` as 32-bit offsets from the entry itself, and `type` and `data` for the handler.

## Engineering techniques worth stealing

- **Build the new thing aside, then swap.** Exec builds the whole new `mm` and stack before the point of no return. Errors before it are ordinary return values (`exec.c:1161`, `:1887-1888`). In Rust: build an `AddressSpace` value, and replace the old one only at the end.
- **Tear down the old address space after the switch** (`exec.c:897`, `:907`). The CPU must never point `TTBR0` at freed tables.
- **A task never frees its own stack.** The next task does it (`core.c:5418-5431`). In Rust: the scheduler holds the last reference to a dead task until the switch away from it has finished.
- **The switch saves only callee-saved registers** (`entry.S:817-844`). Everything else is already in the `pt_regs` frame, or the compiler treats it as clobbered by the call.
- **One "first return" path for every new task** (`ret_from_fork`). Kernel threads and forked children share it: `x19 = 0` means "go to user mode".
- **`fork` returns twice through data, not control flow.** The child's frame is a copy of the parent's, with `x0 = 0` (`process.c:435-436`).
- **"Need resched" is a flag, acted on at one safe place** (`core.c:1217`, `entry/common.c:53-55`). The interrupt handler never switches tasks itself.
- **EEVDF without a division in the hot path.** Store sums relative to a zero point, and compare cross-multiplied (`fair.c:922-949`). In `klib` this is pure integer code, easy to test on the Mac.
- **Unprivileged loads and stores for user copies** (`ldtrb`, `copy_from_user.S:24`). The hardware checks EL0 rights, so a user cannot pass a kernel address.
- **Exception-table fix-ups** (`extable.c:95-116`). A fault inside a copy becomes `-EFAULT`. Normal code pays nothing for this.
- **Break-before-make when an entry changes** (`memory.c:4073-4077`), with a TLB flush in between. Our `change_is_safe` already refuses unsafe live changes (`klib/src/arch/aarch64/pgtable.rs:143`).
- **Claim a zombie with a compare-and-swap** (`exit.c:1210`). Only one waiter wins.
- **Orphans go to PID 1** (`exit.c:679`). So every exited task has someone who will reap it.

## Our Rust design and why it differs (proposal for the M4 plan)

**What M3 left that M4 must change:**
- One program at a time. `run_user` copies a flat binary into a fixed window and runs it until it ends (`foundation/src/user.rs:186-235`). The kernel's context is saved in one static, `KERNEL_CONTEXT` (`foundation/src/arch/aarch64/entry.rs:84`). The EL0 sync stub reloads it when the program ends (`entry.rs:273-290`). A `RUNNING` flag forbids nesting (`user.rs:170`).
- The fixed user window: 64 KiB of code at `0x40_0000`, and 16 KiB of stack under `0x80_0000` (`klib/src/mm/layout.rs:80-92`). It is mapped once, at boot, in the kernel's own low table.
- `copy_from_user` checks the window, then reads through the linear map (`user.rs:254-272`). There is no `copy_to_user` yet.
- The user programs are flat binaries made by `llvm-objcopy` (`xtask/src/main.rs:129-148`). Their linker script forbids writable statics (`user/user.ld`).
- The kernel image, the DTB, the UART and the GIC are identity-mapped in `TTBR0` (`klib/src/mm/layout.rs:154-163`). Only RAM is in `TTBR1`. The upper half of `TTBR1` is kept free for later kernel mappings (`layout.rs:14-17`).
- There is one 64 KiB boot stack, aligned to 128 KiB, with a guard page below it and the `tbnz` overflow check (`foundation/src/arch/aarch64/kernel.ld:14-16`, `entry.rs:89-92`).

**Facts about our machine that shape the design:**
- **QEMU's `cortex-a72` is an ARMv8.0 CPU.** PAN and the hardware update of the access and dirty flags (DBM) are ARMv8.1 features (`Kconfig:1983-2002`, `cpufeature.c:2597-2602`). So the hardware cannot stop the kernel from touching user memory by mistake. User pages are mapped writable from the start, as M3 does (`pgtable.rs:128-130`), and no dirty bit is needed until a page cache writes pages back. The plan should confirm this by reading `ID_AA64MMFR1_EL1` once at boot. `LDTR`/`STTR` are ARMv8.0, so we have them.
- **A tick is longer than a slice.** `HZ = 250` gives a 4 ms tick, and the base slice is 0.7 ms (`fair.c:85`). So every tick ends the current task's slice, and EEVDF chooses again at each tick. Linux behaves the same without `hrtick`. Nobody should expect finer behaviour in our tests.
- **User code is soft-float.** We never enable FP at EL0 (M3 note), so there is no FP/SIMD state to switch. M6 changes this: busybox's C library uses FP registers.

| Linux | Ours (proposal) | Why |
|---|---|---|
| `task_struct`, refcounted, on lists | `Task` in `kernel` (safe code), held in an `Arc`. The PID table, the parent's child list, the run queue and "current" each hold an `Arc`. | Ownership is visible in the types. No raw lists. |
| `cpu_context` + `cpu_switch_to` | `foundation` owns each kernel stack and its saved context, and the switch itself (`global_asm!`, the same 13 registers). `kernel` decides *which* task runs next. | All `unsafe` stays in `foundation`. This is the split the Redox note recommends (§5). |
| `ret_from_fork` + `schedule_tail` | The same trampoline: `x19` = a kernel function or 0, then `ret_to_user` from the frame at the stack top. | One first-return path for PID 1 and for forked children. |
| rq lock released by the next task (`core.c:5229-5265`) | One CPU: mask IRQs, take the scheduler lock, pick, **drop the guard**, switch with IRQs still masked. The next task restores its own IRQ state. | A Rust guard cannot cross `cpu_switch_to`: it would be dropped on the wrong stack. M7 needs Linux's hand-off. |
| `put_task_stack` in `finish_task_switch` | The scheduler keeps the previous task's `Arc` across the switch. The next task drops it after the switch. | A task cannot free the stack it runs on. |
| EEVDF: augmented rbtree, `pick_eevdf` | EEVDF math in `klib` (weights, `vruntime`, lag, deadline, eligibility), host-tested. The run queue is a plain list (Q5). | A few tasks; the math is the part worth learning. |
| `TIF_NEED_RESCHED`, `exit_to_user_mode_loop` | A per-CPU "need resched" flag. The tick sets it. The EL0 return path and the IRQ-from-EL0 return path call `schedule()` (Q6). | One safe switch point. It also fixes M3's hang on an endless EL0 loop. |
| `tls_thread_switch` | Save and restore `TPIDR_EL0` per task. | User TLS must not leak between processes. |
| `mm_struct` + maple tree of VMAs | `AddressSpace` (in `kernel`): its root table, a `BTreeMap<start, Vma>` from `alloc`, and the segment bounds. The page-table walker and the VMA lookup live in `klib`, host-tested. | `alloc` has a B-tree; we need no maple tree. |
| ASIDs with generations; reserved `TTBR0` for kernel threads | One ASID for all user tables. On a switch between two address spaces: write `TTBR0`, then flush the TLB. Kernel threads use the kernel's own low table. ASIDs wait for M7. | Simple and correct on one CPU. User pages already set `nG` (`pgtable.rs:130`). |
| kernel only in `TTBR1` | **Q1**: keep the image low and share its entries in every `TTBR0` table, or move it high. Devices move to `TTBR1` either way. | Switching `TTBR0` while the kernel runs from `TTBR0` is safe only if every table maps the kernel at the same place. |
| demand paging, zero page, COW | Demand-zero pages on fault (no shared zero page). `fork` copies (**Q3**). | The zero page and COW both need a count of users for each page. We have no `struct page`. |
| `copy_from_user` with `ldtrb` + `__ex_table` | **Q2**: `UserPtr`/`UserSlice` in `foundation`, with `LDTR`/`STTR` copy loops and a small fix-up table, or a software page walk. | Q2 compares them. |
| `binfmt_elf`, files, `PT_INTERP` | An ELF parser in `klib`, host-tested against hostile input (bad magic, class, machine, offsets that overflow, `p_filesz > p_memsz`, segments that overlap or pass `TASK_SIZE`, W+X segments). `ET_EXEC` only, no interpreter. The bytes come from a built-in table (**Q4**). | The same checks as `load_elf_binary`. A static program needs no interpreter. |
| `create_elf_tables` | `argc`, `argv`, `envp` and a short auxv: `AT_PAGESZ`, `AT_PHDR`, `AT_PHNUM`, `AT_ENTRY`, `AT_RANDOM`, `AT_NULL`. | M6's C library needs it. It is small, so do it now. |
| `kernel_init` → `/sbin/init`; init exit panics | PID 1 starts as a kernel thread and execs `init`. The boot thread becomes idle (PID 0, `wfi`). If init exits, we panic as Linux does (**Q9**). | The same shape as Linux. |
| threads (`CLONE_VM`, `CLONE_THREAD`) | Not in M4. `clone` accepts only `SIGCHLD` with no other flags; anything else gets `-EINVAL`. `exit_group` equals `exit`. | Threads need shared address spaces and futexes (M6 or later). |
| signals: `SIGCHLD`, `-ERESTARTSYS` | `wait4` sleeps on a wait queue in the parent. No `SIGCHLD` is sent (M6). A fault still kills the task, and `wait4` reports the signal number. | M6 adds signals. |
| per-CPU IRQ stack (`call_on_irq_stack`) | **Q7**: a 16 KiB IRQ stack. The IRQ runs there; `schedule()` runs later, back on the task stack. | Linux's order. The task stack only needs room for one frame. |

**The "decide again before M4" list** from the M3 note, with where each item is answered:

| Item | Answer |
|---|---|
| Per-task kernel stacks and an IRQ stack; the overflow check moves to them | Q7 |
| `UserPtr` with fault fix-ups, replacing the window check | Q2 |
| An ELF loader and per-process address spaces, replacing the fixed window and the flat binaries | Q4, and the design table above |
| DBM or dirty tracking for user pages | Not needed. `cortex-a72` has no DBM (ARMv8.0), and no page cache writes back yet. User pages stay writable from the start. |
| Moving the kernel image into the high half | Q1 |
| The Redox note's question 2 (a register check across preemption) | Q8 |
| M3's "must also": remap the GIC | The devices move to `TTBR1` in both answers to Q1. |
| M3's "must also": preempt user code (an endless EL0 loop hangs the boot) | Q6. The tick sets "need resched", and the return to EL0 switches. |

## Open questions (decisions for the M4 plan)

The user answered on 2026-11-30: option A for all nine questions.

M4 is the largest milestone so far. With the recommended answers, it is probably 5 parts. The answers that would make it bigger are Q1 B and Q3 B. Both can come later as their own steps.

1. **Where is the kernel image, now that every process has its own `TTBR0` table?** The CPU runs kernel code through `TTBR0` today. If we switch `TTBR0` to a process table that does not map the kernel at the same address, the code disappears under the CPU.
   - **A (recommended).** Keep the image low. Every process table shares the kernel's low entries as global entries: the image and the DTB, which both lie in RAM, in the 1–2 GiB slot. Move the UART and the GIC into `TTBR1`. User space is below 1 GiB, so a static program at `0x40_0000` fits. This is a small change to M2's layout.
   - **B.** Move the image into the high half now, as Linux does. Then `TTBR0` holds only user mappings. But our Rust code before `paging_init` uses absolute addresses (in vtables and `&'static` data). So the MMU must be turned on in assembly, before any Rust runs. That is a large rewrite of the M1–M2 boot. It could be its own step later, for example before M7 or M8.
   - **Answer (user, 2026-11-30): A.**
2. **How does the kernel read and write user memory (`UserPtr`)?**
   - **A (recommended).** Linux's way. Copy loops in `foundation` use `LDTR`/`STTR`, so the CPU checks EL0 rights. Each of those instructions has an entry in a small fix-up table. The kernel fault handler looks the `pc` up there: a fault on a user address in a VMA is handled as a page fault (demand paging works during a copy), and any other fault becomes `-EFAULT`. This closes M3's low-half hole: a kernel address faults, because its pages have no `PTE_USER`.
   - **B.** A software page walk, as M3 does now. Find the page in the process's table, then copy through the linear map. There is no fix-up table, but every copy must fault pages in by hand, and the walk must be repeated for each page.
   - **Answer (user, 2026-11-30): A.**
3. **What does `fork` do with the parent's memory?**
   - **A (recommended).** Copy every present user page at fork time. Each page has exactly one owner, the address space that maps it. No page counts are needed.
   - **B.** Copy-on-write, as Linux does. Both processes share the pages read-only, and the first write makes the copy. This needs a count for every physical page (an array like Linux's `mem_map`). It also needs break-before-make and a TLB flush in the page-table code. It is the most interesting part of `fork`, but it adds about one plan part. It could come with M6, when busybox forks a lot.
   - **Answer (user, 2026-11-30): A.**
4. **Where does `execve` find a program before we have files (M5)?**
   - **A (recommended).** A built-in table of named ELF files. The user crate builds ELF files (no more `llvm-objcopy`). The kernel embeds them, and `execve("/hello")` looks the name up. An unknown name gives `-ENOENT`. M5 replaces the table with an initramfs.
   - **B.** Bring M5's cpio initramfs forward. This brings M5 work into M4.
   - **Answer (user, 2026-11-30): A.**
5. **How much of the scheduler?**
   - **A (recommended).** EEVDF's math in `klib`, host-tested, on a plain list (pick by scanning, O(n)). The weight table is there, but every task is nice 0 until a `nice` call exists.
   - **B.** The full Linux structure: a red-black tree with the `min_vruntime` value in each node. That is much more code for a handful of tasks.
   - **C.** Plain round-robin. This is simpler, but the roadmap asks for EEVDF.
   - **Answer (user, 2026-11-30): A.**
6. **Where can a task be preempted?**
   - **A (recommended).** Only when returning to EL0 (after a system call or an interrupt from user mode). Kernel code runs until it sleeps or returns. This is Linux's `PREEMPT_NONE` behaviour.
   - **B.** Also on return from an interrupt that came from EL1. This needs a preempt count, and every lock must raise it. It fits better with M7, where per-CPU data needs the same count.
   - **Answer (user, 2026-11-30): A.**
7. **Kernel stacks: how big, and with a guard page?**
   - **A (recommended).** 16 KiB per task, as Linux. Each stack is mapped in a stack area in the free upper half of `TTBR1`. An unmapped page sits below it, and it is aligned to 32 KiB, so our `tbnz` overflow check keeps working (Linux's `VMAP_STACK`). The check then tests bit 14, so the boot stack (the idle task's) must follow the same rule. Add one 16 KiB IRQ stack the same way.
   - **B.** Stacks straight from the buddy allocator, through the linear map. This is simpler, but there is no guard: the linear map uses 2 MiB blocks, so an overflow silently overwrites the next block. The `tbnz` check fires only at the next exception, which may be too late. We would lose the protection the boot stack has had since M3.
   - **Answer (user, 2026-11-30): A.**
8. **The two-process preemption test (the Redox note's question 2): what does it check?**
   - **A (recommended).** Each of two spinning programs fills `x19`–`x28` and `TPIDR_EL0` with its own values, spins across many ticks, and checks the values after each round. Both print progress lines, so the output shows that they interleave. Any mismatch fails the test. This catches a switch that restores the wrong task's registers.
   - **B.** Only check that the output of the two programs interleaves. This could pass even if one task got the other task's registers.
   - **Answer (user, 2026-11-30): A.**
9. **How does the boot end, now that `init` runs the tests?**
   - **A (recommended).** As in Linux. `init` forks and execs each test program, waits for each, and prints the status. Then it calls `reboot(POWER_OFF)` with the magic numbers, as busybox's `poweroff` does. The kernel prints Linux's `reboot: Power down` (`reboot.c:8`, `:721`) and powers off. If `init` itself exits, the kernel panics: "Attempted to kill init!" (`exit.c:939-940`).
   - **B.** When `init` exits with code 0, the kernel powers off cleanly. This is simpler, but Linux never does it.
   - **Answer (user, 2026-11-30): A.**

**Smaller choices the plan will make** (the user did not object, 2026-11-30):
- PIDs count up from 1 and are not reused in M4. Linux reuses them after `pid_max`.
- The M3 programs `hello`, `fault` and `undef` become ELF programs that `init` runs. The `nested-run` scenario goes away with `run_user`.
- ELF segments that are both writable and executable are refused (`-ENOEXEC`): our page tables have no W+X mapping.
- The file part of each `PT_LOAD` is copied in at exec time (the files are tiny). The rest (`.bss`) and the stack are demand-zero.
- The user stack is a fixed-size VMA (for example 64 KiB) below the top of user space. It does not grow.
- `wait4` supports `pid = -1` and `pid > 0`, `options = 0` or `WNOHANG`, and `rusage = NULL`.

## What really happened (M4 built 2026-12-08 to 2026-12-16)

**The real boot log** (QEMU 11.1.3 `virt`, `cortex-a72`, 512 MiB, debug build), from the boot stack line on. Only the lines of the `hello` that `forktest` execs are cut. `README.md` has the whole log.

```
rust_kernel: boot stack: 46320 of 65536 bytes used
exit-a (2) used greatest stack depth: 64144 bytes left
exit-c (4) used greatest stack depth: 61792 bytes left
rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)
forktest (7) used greatest stack depth: 61176 bytes left
forktest (10) used greatest stack depth: 59704 bytes left
forktest (12) used greatest stack depth: 53064 bytes left
rust_kernel: leak self-test OK (5 runs of forktest, free pages unchanged): 129237 pages free
rust_kernel: scheduler self-test OK (sched-a 96 ms, sched-b 98 ms)
Hello from EL0!
hello: argc 1, argv[0] hello
hello: envp[0] HOME=/
rust_kernel: unknown system call 18446744073709551615
hello: unknown system call gives -ENOSYS
hello: write from a kernel address gives -EFAULT
hello: write to fd 3 gives -EBADF
hello: write from an unmapped address gives -EFAULT
hello: write running off a mapped page gives -EFAULT
hello: .data and .bss work
init: hello[56] exited with code 0
fault: reading kernel memory at 0x40080000
fault[57]: unhandled exception: DABT (lower EL), ESR 0x000000009200000f, level 3 permission fault
pc : 00000000004006a0
lr : 000000000040069c
sp : 000000003ffffe80
init: fault[57] killed by signal 11
fault: overflowing the user stack
fault[58]: unhandled exception: DABT (lower EL), ESR 0x0000000092000007, level 3 translation fault
pc : 0000000000400220
lr : 00000000004002a0
sp : 000000003ffefc90
init: fault[58] killed by signal 11
undef: running an undefined instruction
undef[59]: unhandled exception: undefined instruction
pc : 0000000000400008
lr : 000000000040013c
sp : 000000003ffffee0
init: undef[59] killed by signal 4
forktest: getppid is 1 OK
forktest: clone with CLONE_VM gives -EINVAL OK
forktest: fork, exit 42 and wait OK
forktest: wait4 with no child gives -ECHILD OK
forktest: wait4 WNOHANG OK
forktest: wait4 with unknown options gives -EINVAL OK
forktest: wait4 into read-only text gives -EFAULT, child reaped OK
forktest: orphan adopted by init OK
init: reaped orphan [65]
forktest: execve of a missing file gives -ENOENT OK
forktest: execve of a file that is not ELF gives -ENOEXEC OK
forktest: execve with a bad filename gives -EFAULT, a long one -ENAMETOOLONG OK
forktest: execve with a bad argv string gives -EFAULT, too many gives -E2BIG OK
...  (the exec'd hello prints its lines here)
forktest: fork+exec+wait OK
forktest: a spinning child preempted its parent OK
init: forktest[60] exited with code 0
spin 1: round 1 OK
spin 2: round 1 OK
spin 2: round 2 OK
spin 1: round 2 OK
spin 2: round 3 OK
spin 1: round 3 OK
spin 2: round 4 OK
spin 1: round 4 OK
spin 1: round 5 OK
spin 2: round 5 OK
spin 1: round 6 OK
spin 2: round 6 OK
spin 2: round 7 OK
spin 1: round 7 OK
spin 2: round 8 OK
spin 2: done
spin 1: round 8 OK
spin 1: done
init: spin[68] exited with code 0
init: spin[69] exited with code 0
reboot: Power down
```

**The numbers:**
- **The boot stack:** 46,320 of 65,536 bytes used (46,720 when Part 1 measured it). Most of it is `memblock_init`, before the MMU is on. Decision 3's 16 KiB boot stack hung, and its 32 KiB fallback was too small too. On 2026-12-08 the user chose 64 KiB stacks (`THREAD_SHIFT = 16`) for every kernel stack and the IRQ stack.
- **A process's kernel stack:** the deepest task left 53,064 bytes unused, so about 12 KiB of the 64 KiB is used.
- **The scheduler self-test:** sched-a and sched-b each get 96–101 ms of a 200 ms run.
- **The leak self-test:** the free-page count stays the same over five runs of `forktest` (129,429 after Task 17; 129,237 after Task 19, because the image grew). A mutation that leaks 64 KiB in each `fork` made it panic (129,349 before, 128,949 after).
- **`spin`:** `ITERATIONS = 16_000_000`. One round takes about 19 ms of CPU, about 5 ticks (the plan asks for at least 3). While both copies run, a round takes about 39 ms of counter time.
- **The whole default boot** takes about 2 s in QEMU (M3: 0.7 s). Every scenario still uses a fixed timeout; `boot` and `init-exit` get 60 s.

**How it was built.** Five parts, 19 tasks, and a fresh Opus review at the end of each part.
- Part 1 (devices in `TTBR1`, vmapped stacks, the IRQ stack, `LDTR`/`STTR` copies): no Critical or Important issue.
- Part 2 (threads and the switch, EEVDF, the run queue, exit/wait): one Important issue. Safe code in an interrupt handler could call `switch_to` and leave a stopped thread's frames on the shared IRQ stack. `switch_to` now panics with `BUG: scheduling while atomic` (new scenario `switch-in-irq`).
- Part 3 (the ELF parser, VMAs and the exec stack, `UserPageTable`, ELF programs): no Critical or Important issue. The reviewer fuzzed the ELF parser, the stack builder and the VMA set (about 400,000 inputs): no panic and no wrong accept.
- Part 4 (exec, demand paging and kills, `clone`/`wait4`, `execve`): no Critical or Important issue.
- Part 5 (`/init` and `reboot`, preemption, the register test): one Important issue. The leak test's five runs had no successful `execve` from user space (the `hello` exec ran only in loud mode, and the helper thread's exec has no old address space). So a leak of the old address space on exec went unseen: the reviewer showed it with `forget(old)` in `kernel_execve`. `forktest` step 13 now runs in quiet mode too, and execs `forktest exit`. With the same mutation, the leak test now panics.

**Changes made while building** (the full list, with what each costs if wrong, is in the plan's ledger, `.superpowers/sdd/2026-11-30-m4-processes/progress.md`, which git ignores):
- **Stacks.** Every kernel stack and the IRQ stack are 64 KiB (above). The slot bitmap hands out the lowest free slot, so a slot's level-3 table is reused.
- **Page tables.** A new table is zeroed, then `dmb ishst`, then published (Linux `smp_wmb` in `__pte_alloc_kernel`). User tables have their own table memory type, whose safety rests on the owning `UserPageTable`. `activate` skips the `TTBR0` write when that table is already loaded, as `switch_mm_irqs_off` does. Freeing a loaded table is tested.
- **The user link script** puts `.bss` on its own page, so its zeros are not file bytes that exec would copy in.
- **Exceptions.** EL0 aborts unmask DAIF before the page-fault and kill hooks, as Linux's `el0_da` does. The hooks are one `Copy` struct in a `SpinLock<Option<…>>`. The exit-to-user hook runs `schedule()` with DAIF still masked. Linux enables interrupts around it, because its other work may sleep; ours has no other work.
- **The scheduler.** `schedule()` resets `exec_start` at every charge, so a task that keeps the CPU is not charged twice. A placement before 0 is clamped (our times are `u64` and never wrap). `sched_yield` charges the task first, as `yield_task_fair` does.
- **Processes.** `call_usermodehelper` passes its request through a keyed map (the thread function takes only a `usize`). `exec` refuses `e_entry >= TASK_SIZE` (`-EINVAL`, Linux's `BAD_ADDR`). An empty `argv` gets `""` as `argv[0]`, as in Linux. `execve` takes at most 32 KiB of strings and pointers.
- **`init`.** `/init` reaps orphans until `-ECHILD` before it calls `reboot`. `reboot` has no `CAP_SYS_BOOT` check: M4 has no credentials, so any process may power off.
- **The scenarios.** `bootlog` has a list of lines that may appear anywhere. `/init` reaps as it goes, so forktest's orphan line can come before or after forktest's own line. `spin 1` may end before or after `spin 2`'s last round. Real runs showed both orders, so these lines are not pinned in order. The PIDs of `init`'s children are not pinned either: the leak test uses up a number of them that depends on `forktest`.
- **`forktest` step 14** counts a gap of half a tick between two counter reads as a switch (the plan said a full tick). The gap is one tick period plus the difference of two interrupt latencies, which can be a little under one period.
- **`cargo xtask test` now boots fourteen scenarios.** `kstack-overflow`, `switch-in-irq` and `init-exit` are new; `nested-run` went with `run_user`.
- **Mutation checks** showed that the tests can fail: the leak test (a leak in `fork`; after the Part 5 fix, a leak in `exec`), `forktest` step 14 (no exit-to-user hook), `spin` (`TPIDR_EL0` or the saved `x28` changed after a switch), and the EL1 copy path (the page-fault hook off in `el1h_64_sync_handler`).

**Checked only on QEMU** (limits on real hardware):
- **Cache maintenance for user code.** QEMU models no caches. Demand-zero executable pages skip the I-cache sync, so on a core with `CTR_EL0.DIC = 0` a jump there could run the page's old code (Part 4 minor). Fix it before real hardware.
- **The TLB sequences:** the `TTBR0` change (with `tlbi vmalle1`, no ASIDs), the per-page `tlbi vaae1is` when a mapping goes, and the table publish barrier. QEMU TCG does not keep stale entries the way hardware can.
- **The boot-stack paint** runs with the MMU off; we rely on the boot protocol for the caches.
- **Preemption timing.** The tick and the spins use QEMU's 62.5 MHz counter, and a QEMU stall can make step 14 pass wrongly (never fail).

**Before later milestones:**
- **Decide again before M5 and M6** (the plan's list):
  - copy-on-write `fork` (Q3 B), with page counts and break-before-make;
  - ASIDs instead of a full TLB flush on each switch, and lazy TLB for kernel threads;
  - moving the kernel image into the high half (Q1 B);
  - `brk`, `mmap` and `munmap`, which M6's C library needs;
  - signals: `SIGCHLD`, `-ERESTARTSYS`, and a default action for each signal (EL0 `brk` gives SIGILL today; Linux gives SIGTRAP);
  - FP/SIMD state per task (busybox's C library uses it);
  - wake-up preemption (`check_preempt_wakeup_fair`);
  - credentials, then `CAP_SYS_BOOT` for `reboot`;
  - kernel threads run with SError (and debug) masked: boot clears only I and F. Decide whether they should run with all of DAIF clear.
- **M7** makes `CURRENT`, `LAST`, `NEED_RESCHED`, the run queue and the loaded-table record per CPU. `current` moves into `SP_EL0` or `TPIDR_EL1`; the `RQ` lock is handed across the switch as Linux does (`core.c:5229-5265`); `UserPageTable::drop` must handle a table that is loaded on another CPU; the IRQ stack becomes per CPU.

**Small issues the reviews found and we did not fix (minors):**
- Part 1:
  - `access_ok(addr, 0)` is true for any address; Linux still needs `addr <= TASK_SIZE`, so `write(1, kernel_addr, 0)` gives 0 here and `-EFAULT` in Linux.
  - The EL1 fix-up is taken for any data-abort FSC below `TASK_SIZE`, a synchronous external abort included (Linux's `do_sea` dies).
  - Test gaps: no scenario does an `-EFAULT` copy and then a real oops; `sys_write`'s partial-write branch never runs; `kstack_selftest` checks only `bottom - 4096`.
  - No budget check on the boot stack's use (an overflow before the MMU is on is silent); a panic above about 56 KiB would catch growth.
  - Stale plan text: Task 2's fallback and Decision 3 still say 16 KiB; the dated 2026-12-08 note supersedes them.
  - Citations: `irq.rs` cites `entry-common.c:174-182` (it is `:172-183`); `uaccess.rs` cites `strncpy_from_user.c:113-152` (it ends at `:155`). A SAFETY comment in `paging.rs` says "nothing runs" where it means "nothing prints or can fail".
- Part 2:
  - Wake-ups place a task against a stale average: `wake_up_new_task` and `wake_up_process` do not charge `curr` first (Linux calls `update_curr` before `place_entity`), so a woken task can get up to one tick of credit.
  - The bad-stack report can name `next`'s stack if an overflow hits in the middle of `__cpu_switch_to` (report text only).
  - The `kstack-overflow` pin matches any slot's stack, not the thread's own.
  - A `SpinLock` held across `schedule()` hangs silently; a held-lock count checked in `switch_to` would report it.
  - Test gaps: the kernel's wake-init path on an orphan's exit runs only in a host test; no scenario for a kernel thread that returns without exec (Decision 14).
  - Citations: `init/main.rs` cites `init/main.c:681-732` (it ends at `:733`); `process.rs` cites `tls_thread_switch` as `process.c:528-542` (it starts at `:530`).
- Part 3:
  - `elf::parse` can overflow `end + PAGE_MASK` for a caller's `task_size` near `u64::MAX` (a debug panic); document or assert the limit.
  - `free_page_at` is a safe `pub(crate)` function that can free any order-0 page; it should be an `unsafe fn` with an ownership contract.
  - `map_zeroed` turns every map error but `OutOfTables` into `AlreadyMapped`; impossible errors should panic.
  - The `UserTables` SAFETY comments say a `&mut Table` needs the owner's `&mut self`, but `new()` and `duplicate(&self)` write a table they own by value.
  - `AT_PHDR` is 0 for every program (the headers are in no `PT_LOAD`). That is faithful to Linux, but a C library reading it would break.
  - Citations: `smp_wmb` is `mm/memory.c:471` (the comment says `:470`); arm64 `pgd_alloc` copies nothing (`pgd.c:31-39`); `create_elf_tables` ends at `binfmt_elf.c:361`, not `:358`.
- Part 4:
  - Demand-zero executable pages skip I-cache maintenance (above).
  - `execve` checks the argument arrays before it looks for the file; Linux opens the file first, so `execve("/nope", <bad argv>)` is `-ENOENT` there and `-EFAULT` here.
  - `Strings::copy_string` zero-fills the arena by the whole remaining budget for every string: about 3,300 one-byte strings cost about 53 MB of memset in kernel time that cannot be preempted.
  - `AddressSpace::populate` has had no caller since Task 14.
  - The real lock order (`mm` → the loaded table → the buddy allocator; nothing the page-fault path takes may be held across a user copy) lives only in code comments, not in the plan's Global Constraints.
  - Test gaps: `wait4` with `pid == 0`, `pid < -1`, `INT_MIN` and `rusage != 0`; `execve` with a bad `envp` string or a NULL `argv`.
  - `fork_thread`'s SAFETY note says the parent frame came from the EL0 stub, which is not so when a kernel thread calls it (still sound).
  - A future `TTBR0` mismatch would hang, not panic: `handle_mm_fault` counts `AlreadyMapped` as handled.
  - Citation: `traps.rs` cites `fault.c:560-713` for `do_page_fault`; it is `:605-840`.
- Part 5:
  - Slab-sized leaks are unseen by the leak test: slab pages never go back to the page allocator, so a leak of small objects (up to 1024 bytes) shows only when it needs a new slab page. `Task` and `Thread` leaks are caught, because each holds a 64 KiB stack. A follow-up: count allocations minus frees in the heap, and compare that too.
  - `ret_from_fork` goes straight to `ret_to_user` without the exit-to-user check (Linux goes through `syscall_exit_to_user_mode`). Harmless today; revisit with signals.
  - `check_registers`'s SAFETY comment gives the wrong reason for its registers: what makes it safe is that they are declared operands.
  - `foundation::irq::irqs_from_user` has no caller since `init` took over the programs.
