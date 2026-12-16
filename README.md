# rust_kernel

A Linux-like kernel written in pure Rust, built as a learning project. We study Linux's code line by line and its architecture, then rebuild each part in Rust. ARM64 comes first, then x86-64 and RISC-V.

- Plan and roadmap: [`docs/superpowers/plans/2026-11-25-rust-kernel.md`](docs/superpowers/plans/2026-11-25-rust-kernel.md)
- Study notes: [`docs/study/`](docs/study/)
- License: GPL-2.0-only, the same as Linux (see `LICENSE`).

## Status

- **M0** (toolchain, workspace, test harness): done.
- **M1** (ARM64 boot to the serial console): done.
- **M2** (memory): done. See [`docs/superpowers/plans/2026-11-25-m2-memory.md`](docs/superpowers/plans/2026-11-25-m2-memory.md) and [`docs/study/02-memory.md`](docs/study/02-memory.md).
- **M3** (exceptions, interrupts, timer, first system calls): done. Kernel faults get Linux's reports; a GICv2 and the virtual timer give a 250 Hz tick; three Rust programs run at EL0, call `write` and `exit` by Linux's numbers, and a user fault kills only its program. See [`docs/superpowers/plans/2026-11-27-m3-exceptions.md`](docs/superpowers/plans/2026-11-27-m3-exceptions.md) and [`docs/study/03-exceptions.md`](docs/study/03-exceptions.md).
- **M4** (processes, scheduling, `fork`/`exec`/`exit`, address spaces, page faults): built (all five parts); the close step comes next. Each task has its own vmapped kernel stack with a guard page. An EEVDF scheduler preempts user code on the tick. Each process has its own address space, loaded from an ELF file, with demand-zero pages. User memory is read and written only through `LDTR`/`STTR` copies. `clone`, `execve`, `wait4`, `exit`, `getpid`, `getppid`, `sched_yield` and `reboot` work by Linux's numbers. PID 1 execs `/init`, which runs the tests and powers off. See [`docs/superpowers/plans/2026-11-30-m4-processes.md`](docs/superpowers/plans/2026-11-30-m4-processes.md) and [`docs/study/04-processes.md`](docs/study/04-processes.md).

## Prerequisites (macOS, Apple Silicon)

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
source "$HOME/.cargo/env"
brew install qemu
```

`rust-toolchain.toml` selects Rust `stable` (tested with 1.100.0), plus the components and the bare-metal target the kernel needs. rustup installs them the first time you run `cargo` here.

The Linux source we study goes in `reference/linux`. Git ignores that folder, and it's for reading only:

```sh
git clone https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git reference/linux
git -C reference/linux checkout v7.3
```

## Build, run, test

| Command | What it does |
|---|---|
| `cargo xtask test` | Runs every check: host unit tests, then each QEMU boot scenario (a hang counts as a failure) |
| `cargo xtask run` | Builds the kernel and boots it in QEMU in your terminal (quit with Ctrl-A, then X) |
| `cargo xtask build` | Builds the user programs, then `target/aarch64-unknown-none-softfloat/debug/Image` (the file QEMU boots) |
| `cargo test` | Runs only the host unit tests (`xtask`, `klib`) |

Build the kernel only through `cargo xtask`. The kernel embeds the user programs, and xtask passes their directory in `RUST_KERNEL_USER_DIR`, so a plain `cargo build -p vmlinux` stops with an `env!` error.

`cargo xtask test` boots fourteen scenarios. All but `boot` and `el2` are built with the cargo feature `test-<name>`:
- `boot`: a normal boot. It runs the memory, kernel-stack, user-page-table, user-copy, interrupt, tick and context-switch self-tests. Then PID 1 runs the exit/wait self-test, the leak self-test (five runs of `forktest` must leave the free-page count unchanged) and the scheduler self-test. Then it execs `/init`, which runs the user programs below, and the boot ends with `reboot: Power down`.
- `panic`: it must print Linux's panic banner and power off.
- `el2`: QEMU started at EL2; the kernel must refuse with a clear panic message.
- `fault`: a breakpoint before the MMU is on; it must print Linux's `Internal error: Oops - BRK` report and panic with `Oops - BRK: Fatal exception`.
- `nested-fault`: the console is broken, then a breakpoint; the fault report itself faults, and that must not loop.
- `unmapped`: a read of an unmapped address after the MMU is on; it must print Linux's `Unable to handle kernel paging request` report with the `Mem abort info:` lines, then `Oops: Fatal exception`.
- `early-lock`: a `SpinLock` taken before the MMU is on must panic.
- `recursive-panic`: the panic message itself panics; the guard must stop the second panic.
- `oom`: a `Box` before the heap exists; Rust's out-of-memory handler must panic with `memory allocation of 8 bytes failed`.
- `stack-overflow`: endless recursion runs into the guard page below the boot stack; Linux's overflow check must print `Insufficient stack space to handle exception!` from the overflow stack.
- `kstack-overflow`: the same overflow on a kernel thread's vmapped stack; the guard is the unmapped space below it.
- `init-exit`: `/init` exits at once; the kernel must panic with Linux's `Attempted to kill init! exitcode=0x00000300`.
- `switch-in-irq`: an interrupt handler tries to switch threads; `switch_to` must panic with `BUG: scheduling while atomic`.
- `sea`: a bus error before the MMU is on; it must die with `synchronous external abort`, as Linux's `do_sea` does.

The user programs are ELF files built into the kernel (`user/src/bin`):
- `init`: PID 1. It runs each program below as its child, reaps it and any orphan it adopts, prints how each one ended, then calls `reboot(POWER_OFF)`.
- `hello`: prints its `argv` and `envp`, and checks the `-ENOSYS`, `-EFAULT` and `-EBADF` errors and its own `.data` and `.bss`.
- `fault`: reads kernel memory (`fault kernel`), or overflows its 64 KiB stack (`fault stack`); each is killed by SIGSEGV.
- `undef`: runs an undefined instruction and is killed by SIGILL.
- `forktest`: `fork`, `wait4`, `getpid`, `getppid`, `execve` and their errors, an orphan adopted by `init`, and a child that preempts its spinning parent.
- `spin`: two copies (`spin 1`, `spin 2`) run at once; each checks that `x19`-`x28` and `TPIDR_EL0` survive preemption.

It also checks that the kernel depends on no outside crates, that `unsafe` appears in the user programs only in `user/src/sys.rs`, and it runs clippy on every kernel crate and the user crate. It disassembles the default kernel, too: no atomic read-modify-write outside an allowlist (`SpinLock`, `Arc`), and no `dc zva`, because neither is reliable with the MMU off; and both exception-return paths must mask all of DAIF first. It prints one `xtask: policy:` line for each of these rules.

Output of a real `cargo xtask run`:

```
rust_kernel: booting on aarch64
rust_kernel: CurrentEL = EL1
rust_kernel: dtb at 0x48000000, totalsize 1048576 bytes, version 17
psci: probing for conduit method from DT.
Early memory node ranges
  node   0: [mem 0x0000000040000000-0x000000005fffffff]
rust_kernel: MMU on
rust_kernel: ID_AA64MMFR1_EL1: PAN=0 HAFDBS=0
rust_kernel: spinlock self-test OK
Memory: 517124K/524288K available (472K kernel code, 84K rwdata, 3884K rodata, 7164K reserved)
rust_kernel: page allocator self-test OK (129281 pages)
rust_kernel: heap self-test OK
rust_kernel: kernel stack self-test OK
rust_kernel: user page table self-test OK
rust_kernel: uaccess self-test OK
rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)
arch_timer: cp15 timer running at 62.50MHz (virt).
rust_kernel: tick self-test OK (HZ=250, 25 jiffies in 101 ms)
rust_kernel: context switch self-test OK (4 switches, TLS kept)
rust_kernel: boot stack: 46320 of 65536 bytes used
exit-a (2) used greatest stack depth: 64144 bytes left
exit-c (4) used greatest stack depth: 61792 bytes left
rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)
forktest (7) used greatest stack depth: 61176 bytes left
forktest (10) used greatest stack depth: 59704 bytes left
forktest (6) used greatest stack depth: 54824 bytes left
rust_kernel: leak self-test OK (5 runs of forktest, free pages unchanged): 129237 pages free
rust_kernel: scheduler self-test OK (sched-a 98 ms, sched-b 96 ms)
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
hello (50) used greatest stack depth: 53064 bytes left
init: hello[50] exited with code 0
fault: reading kernel memory at 0x40080000
fault[51]: unhandled exception: DABT (lower EL), ESR 0x000000009200000f, level 3 permission fault
pc : 00000000004006a0
lr : 000000000040069c
sp : 000000003ffffe80
init: fault[51] killed by signal 11
fault: overflowing the user stack
fault[52]: unhandled exception: DABT (lower EL), ESR 0x0000000092000007, level 3 translation fault
pc : 0000000000400220
lr : 00000000004002a0
sp : 000000003ffefc90
init: fault[52] killed by signal 11
undef: running an undefined instruction
undef[53]: unhandled exception: undefined instruction
pc : 0000000000400008
lr : 000000000040013c
sp : 000000003ffffee0
init: undef[53] killed by signal 4
forktest: getppid is 1 OK
forktest: clone with CLONE_VM gives -EINVAL OK
forktest: fork, exit 42 and wait OK
forktest: wait4 with no child gives -ECHILD OK
forktest: wait4 WNOHANG OK
forktest: wait4 with unknown options gives -EINVAL OK
forktest: wait4 into read-only text gives -EFAULT, child reaped OK
forktest: orphan adopted by init OK
forktest: execve of a missing file gives -ENOENT OK
init: reaped orphan [59]
forktest: execve of a file that is not ELF gives -ENOEXEC OK
forktest: execve with a bad filename gives -EFAULT, a long one -ENAMETOOLONG OK
forktest: execve with a bad argv string gives -EFAULT, too many gives -E2BIG OK
Hello from EL0!
hello: argc 2, argv[0] hello
hello: argv[1] from-exec
hello: envp[0] K=V
rust_kernel: unknown system call 18446744073709551615
hello: unknown system call gives -ENOSYS
hello: write from a kernel address gives -EFAULT
hello: write to fd 3 gives -EBADF
hello: write from an unmapped address gives -EFAULT
hello: write running off a mapped page gives -EFAULT
hello: .data and .bss work
forktest: fork+exec+wait OK
forktest: a spinning child preempted its parent OK
init: forktest[54] exited with code 0
spin 2: round 1 OK
spin 1: round 1 OK
spin 2: round 2 OK
spin 1: round 2 OK
spin 1: round 3 OK
spin 2: round 3 OK
spin 1: round 4 OK
spin 2: round 4 OK
spin 2: round 5 OK
spin 1: round 5 OK
spin 2: round 6 OK
spin 1: round 6 OK
spin 2: round 7 OK
spin 1: round 7 OK
spin 1: round 8 OK
spin 1: done
init: spin[62] exited with code 0
spin 2: round 8 OK
spin 2: done
init: spin[63] exited with code 0
reboot: Power down
```

The PIDs, the stack depths, the free-page count and the scheduler times change from run to run. So do the order of the `spin` lines and where the orphan line falls.

## Crate map

| Crate | Builds for | `unsafe`? | Linux counterpart |
|---|---|---|---|
| `xtask` | the Mac | forbidden (host tool) | `scripts/`, `Makefile` |
| `klib` | the Mac + kernel | forbidden | `lib/` and the algorithms of `mm/` that can be tested on the host: device-tree walker, memblock, buddy allocator, the memory layout, slab size classes, tick math, the EEVDF run queue, the process tree, the ELF parser, VMAs and the exec stack, system-call decoding, Linux's user-visible numbers (`uapi`). Also pure CPU data formats in `klib/src/arch/<arch>/` (page-table descriptors, MAIR/TCR values, ESR decoding and Linux's fault tables) and device facts (GIC, arch timer) |
| `foundation` | kernel | **only here** (and `user/src/sys.rs`) | `arch/*` (exception entry, the GIC, the timer, the context switch, user copies); the low-level parts of `mm/` (MMU on, page allocator, `GlobalAlloc` heap, kernel stacks, user page tables); locking (`SpinLock`) |
| `kernel` | kernel | forbidden | `init/`, `kernel/`, `mm/`, `fs/`, `drivers/`, `usr/` (the embedded user programs) |
| `vmlinux` | kernel | entry glue only | `vmlinux` (the final linked image) |
| `user` | EL0 programs (ELF files) | only in `user/src/sys.rs` (the `svc` stubs) | `tools/include/nolibc` |

**Path rule:** Linux path `X` corresponds to our `kernel/src/X`. For example, `kernel/sched/core.c` becomes `kernel/src/kernel/sched/core.rs`. CPU-specific code goes in `foundation/src/arch/<arch>/`.
