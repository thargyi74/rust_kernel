# rust_kernel

A Linux-like kernel written in pure Rust, built as a learning project. We study Linux's code line by line and its architecture, then rebuild each part in Rust. ARM64 comes first, then x86-64 and RISC-V.

- Plan and roadmap: [`docs/superpowers/plans/2026-11-25-rust-kernel.md`](docs/superpowers/plans/2026-11-25-rust-kernel.md)
- Study notes: [`docs/study/`](docs/study/)
- License: GPL-2.0-only, the same as Linux (see `LICENSE`).

## Status

- **M0** (toolchain, workspace, test harness): done.
- **M1** (ARM64 boot to the serial console): done.
- **M2** (memory): done. See [`docs/superpowers/plans/2026-11-25-m2-memory.md`](docs/superpowers/plans/2026-11-25-m2-memory.md) and [`docs/study/02-memory.md`](docs/study/02-memory.md).
- **M3** (exceptions, interrupts, timer, first system calls): built. Kernel faults get Linux's reports; a GICv2 and the virtual timer give a 250 Hz tick; three Rust programs run at EL0, call `write` and `exit` by Linux's numbers, and a user fault kills only its program. See [`docs/superpowers/plans/2026-11-27-m3-exceptions.md`](docs/superpowers/plans/2026-11-27-m3-exceptions.md) and [`docs/study/03-exceptions.md`](docs/study/03-exceptions.md).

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

`cargo xtask test` boots twelve scenarios. All but `boot` and `el2` are built with the cargo feature `test-<name>`:
- `boot`: a normal boot, through the memory, page-allocator and heap self-tests, the interrupt self-test (SGI 15), the timer banner and the tick self-test. Then it runs three user programs at EL0: `hello` (its `write` calls, and the `-ENOSYS`, `-EFAULT` and `-EBADF` errors), `fault` (killed by SIGSEGV) and `undef` (killed by SIGILL), and the boot still ends with `boot OK`.
- `panic`: it must print Linux's panic banner and power off.
- `el2`: QEMU started at EL2; the kernel must refuse with a clear panic message.
- `fault`: a breakpoint before the MMU is on; it must print Linux's `Internal error: Oops - BRK` report and panic with `Oops - BRK: Fatal exception`.
- `nested-fault`: the console is broken, then a breakpoint; the fault report itself faults, and that must not loop.
- `unmapped`: a read of an unmapped address after the MMU is on; it must print Linux's `Unable to handle kernel paging request` report with the `Mem abort info:` lines, then `Oops: Fatal exception`.
- `early-lock`: a `SpinLock` taken before the MMU is on must panic.
- `recursive-panic`: the panic message itself panics; the guard must stop the second panic.
- `oom`: a `Box` before the heap exists; Rust's out-of-memory handler must panic with `memory allocation of 8 bytes failed`.
- `stack-overflow`: endless recursion runs into the guard page below the boot stack; Linux's overflow check must print `Insufficient stack space to handle exception!` from the overflow stack.
- `sea`: a bus error before the MMU is on; it must die with `synchronous external abort`, as Linux's `do_sea` does.
- `nested-run`: the system-call handler tries to start a second user program while `hello` runs; `run_user` must refuse with `Busy`, and the boot goes on.

It also checks that the kernel depends on no outside crates, that `unsafe` appears in the user programs only in `user/src/sys.rs`, and it runs clippy on every kernel crate and the user crate. It disassembles the default kernel, too: no atomic read-modify-write outside an allowlist (`SpinLock`, `Arc`), and no `dc zva`, because neither is reliable with the MMU off; and both exception-return paths must mask all of DAIF first. It prints one `xtask: policy:` line for each of these rules.

Expected `cargo xtask run` output:

```
rust_kernel: booting on aarch64
rust_kernel: CurrentEL = EL1
rust_kernel: dtb at 0x48000000, totalsize 1048576 bytes, version 17
psci: probing for conduit method from DT.
Early memory node ranges
  node   0: [mem 0x0000000040000000-0x000000005fffffff]
rust_kernel: MMU on
rust_kernel: spinlock self-test OK
Memory: 521144K/524288K available (216K kernel code, 84K rwdata, 48K rodata, 3144K reserved)
rust_kernel: page allocator self-test OK (130286 pages)
rust_kernel: heap self-test OK
rust_kernel: irq self-test OK (SGI 15)
arch_timer: cp15 timer running at 62.50MHz (virt).
rust_kernel: tick self-test OK (HZ=250, 25 jiffies in 100 ms)
Hello from EL0!
rust_kernel: unknown system call 18446744073709551615
hello: unknown system call gives -ENOSYS
hello: write from a kernel address gives -EFAULT
hello: write to fd 3 gives -EBADF
rust_kernel: hello[1] exited with code 0
rust_kernel: timer interrupts taken from EL0: 85
fault: reading kernel memory at 0x40080000
fault[2]: unhandled exception: DABT (lower EL), ESR 0x000000009200000f, level 3 permission fault
pc : 000000000040018c
lr : 0000000000400188
sp : 00000000007fffb0
rust_kernel: fault[2] killed by signal 11 (SIGSEGV)
undef: running an undefined instruction
undef[3]: unhandled exception: undefined instruction
pc : 000000000040000c
lr : 000000000040011c
sp : 00000000007fffe0
rust_kernel: undef[3] killed by signal 4 (SIGILL)
rust_kernel: boot OK, powering off
```

The tick and EL0-interrupt counts change a little from run to run.

## Crate map

| Crate | Builds for | `unsafe`? | Linux counterpart |
|---|---|---|---|
| `xtask` | the Mac | forbidden (host tool) | `scripts/`, `Makefile` |
| `klib` | the Mac + kernel | forbidden | `lib/` and the algorithms of `mm/` that can be tested on the host: device-tree walker, memblock, buddy allocator, boot memory layout and the user window, slab size classes, tick math, system-call decoding, Linux's user-visible numbers (`uapi`). Also pure CPU data formats in `klib/src/arch/<arch>/` (page-table descriptors, MAIR/TCR values, ESR decoding and Linux's fault tables) and device facts (GIC, arch timer) |
| `foundation` | kernel | **only here** (and `user/src/sys.rs`) | `arch/*` (exception entry, the GIC, the timer, entering EL0); the low-level parts of `mm/` (MMU on, page allocator, `GlobalAlloc` heap); locking (`SpinLock`) |
| `kernel` | kernel | forbidden | `init/`, `kernel/`, `mm/`, `fs/`, `drivers/`, `usr/` (the embedded user programs) |
| `vmlinux` | kernel | entry glue only | `vmlinux` (the final linked image) |
| `user` | EL0 programs (flat binaries) | only in `user/src/sys.rs` (the `svc` stubs) | `tools/include/nolibc` |

**Path rule:** Linux path `X` corresponds to our `kernel/src/X`. For example, `kernel/sched/core.c` becomes `kernel/src/kernel/sched/core.rs`. CPU-specific code goes in `foundation/src/arch/<arch>/`.
