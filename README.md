# rust_kernel

A Linux-like kernel written in pure Rust, built as a learning project. We study Linux's code line by line and its architecture, then rebuild each part in Rust. ARM64 comes first, then x86-64 and RISC-V.

**Testing happens on a separate [Windows PC](#windows-pc-setup).** Use the Mac for editing and source review only.

- Plan and roadmap: [`docs/superpowers/plans/2026-11-25-rust-kernel.md`](docs/superpowers/plans/2026-11-25-rust-kernel.md)
- [Oakar OS — Grand Architecture Plan](docs/OAKAR-OS-GRAND-PLAN.md) follows this kernel through to a lightweight native Rust desktop.
- Study notes: [`docs/study/`](docs/study/)
- License: GPL-2.0-only, the same as Linux (see `LICENSE`).

## Goals

- **Learn:** study Linux v7.3 and rebuild it, part by part, in pure Rust with no outside crates.
- **Be safe:** prevent known classes of attacks, and limit the damage when a new attack succeeds. All kernel `unsafe` code stays in one crate, `foundation`, apart from the one-line entry glue in `vmlinux`.
- **Stay fast** for the workloads it will run.

## Roadmap

| Milestone | What it adds | Status | Read more |
|---|---|---|---|
| **M0** Toolchain | Workspace, test harness, tour of the Linux tree | Done | [study](docs/study/00-linux-tree-tour.md) |
| **M1** ARM64 boot | Boot to the serial console, panic, power-off | Done | [study](docs/study/01-arm64-boot.md) |
| **M2** Memory | Device tree, page allocator, MMU, heap, spinlocks | Done | [study](docs/study/02-memory.md), [plan](docs/superpowers/plans/2026-11-25-m2-memory.md) |
| **M3** Exceptions | Fault reports, interrupts, timer tick, first system calls | Done | [study](docs/study/03-exceptions.md), [plan](docs/superpowers/plans/2026-11-27-m3-exceptions.md) |
| **M4** Processes | Scheduler, `fork`/`exec`/`exit`/`wait`, address spaces, page faults | Done | [study](docs/study/04-processes.md), [plan](docs/superpowers/plans/2026-11-30-m4-processes.md) |
| **M5** Files | VFS, ramfs, initramfs, file descriptors, pipes, `/dev/console` | Done | [study](docs/study/05-files.md), [plan](docs/superpowers/plans/2026-12-16-m5-files.md) |
| **M6** Busybox | Signals, a basic TTY, the system calls busybox needs | Done | [study](docs/study/06-busybox.md), [plan](docs/superpowers/plans/2026-12-24-m6-busybox.md) |
| **M7** Multi-core | Secondary CPUs, per-CPU run queues; clocks, Ctrl-Z, a small `/proc` | Done | CPUs: [study](docs/study/07-smp.md), [plan](docs/superpowers/plans/2026-12-26-m7-smp.md); what M6 left over: [study](docs/study/07-leftovers.md), [plan](docs/superpowers/plans/2026-12-27-m7-leftovers.md) |
| **M8** x86-64 | Port to x86-64 | Future | |
| **M9** RISC-V | Port to RISC-V (riscv64) | Future | |

Every milestone has the same steps: study the Linux code, write a plan, build it with tests, then review and close it. The full roadmap, with the Linux files for each milestone, is in [`docs/superpowers/plans/2026-11-25-rust-kernel.md`](docs/superpowers/plans/2026-11-25-rust-kernel.md).

## What works today (M0–M7)

Everything here runs on ARM64, on 1 to 8 CPUs, in QEMU.

**Boot and console (M1)**
- A Linux-style ARM64 `Image` that QEMU boots at EL1. A start at EL2 is refused with a clear message.
- PL011 serial console, `pr_info!`, Linux's panic banner, and power-off through PSCI.

**Memory (M2)**
- A device-tree walker finds the memory, the UART and the PSCI method.
- memblock for early boot, then a buddy page allocator and a heap, so `Box`, `Vec` and `Arc` work.
- The MMU is on with our own page tables. No mapping is both writable and executable (W^X).
- `SpinLock`.

**Exceptions, interrupts and time (M3)**
- Exception vectors, and fault reports in Linux's format.
- A GICv2 driver and the virtual timer, with a 250 Hz tick.
- Programs run at EL0 and make system calls with Linux's numbers.

**Processes and scheduling (M4)**
- Each task has its own 64 KiB kernel stack with a guard page. Interrupts have a separate stack.
- An EEVDF scheduler, like Linux's. The tick preempts user code.
- Each process has its own address space, loaded from a static ELF file, with demand-zero pages.
- The kernel reads and writes user memory only with `LDTR`/`STTR`, so a bad user pointer gives `-EFAULT`.
- A user fault kills only that process. Orphans are adopted by PID 1.
- PID 1 runs `/init`, which runs the test programs and powers off.

**Files (M5)**
- The kernel unpacks its built-in cpio archive into a file tree in memory. The boot files cannot be changed.
- Each process has 64 file descriptors. PID 1 starts with `/dev/console` on 0, 1 and 2; `fork` copies them, `execve` closes the close-on-exec ones, and `exit` closes them all.
- Programs can create, write and remove scratch files in `/tmp`: at most 16 files, 64 KiB each and 256 KiB in all. An unlinked file lives until its last fd is closed.
- Pipes hold 8 KiB. They block, or return `-EAGAIN` with `O_NONBLOCK`, and a write of up to 4096 bytes is atomic.

**Busybox (M6)**
- The shell of Alpine Linux's static busybox runs as PID 1, unchanged. `echo`, `ls`, `cat`, `grep`, `wc`, `ps`, `top`, `free`, pipes, background jobs and files in `/tmp` work. Try it with `cargo xtask run --busybox`.
- Signals: handlers, masks, `SIGCHLD`, `SIGPIPE`, and calls that a signal interrupts and restarts. A process can stop and go on (`SIGSTOP`, `SIGCONT`), and `wait4` reports it.
- A terminal with line and raw mode, echo and erasing. Sessions and process groups: Ctrl-C, Ctrl-\ and Ctrl-Z reach only the group in front. A program in the background that reads stops until it is in front again. `/dev/tty` is the terminal of a program's own session.
- A child of `vfork` that is stopped before its exec keeps its parent waiting, as in Linux. So a Ctrl-Z right when a shell starts a program can hang that shell.
- `mmap`, `munmap` and `brk` for private memory, `vfork`, position-independent programs, and FP/SIMD registers for programs. The kernel keeps a small memory reserve: a program that uses up all the rest is killed alone.

**Several CPUs (M7)**
- The kernel starts up to 8 CPUs through PSCI. A CPU that does not come within 5 seconds stays out, and the kernel goes on with the others.
- Programs run on every CPU. Each CPU has its own run queue, idle thread, tick and interrupt stack. A new program goes to the CPU with the fewest tasks, a sleeper wakes up on its last CPU or on an idle one, and an idle CPU takes a waiting task from another one.
- A program can choose its CPUs with `sched_setaffinity`.
- An address space that two CPUs use after `vfork` is safe: an unmapped page goes from both.
- A panic stops all other CPUs first and then prints one report.

Known limits of the several CPUs:
- GICv2 has 8 CPU interfaces, so there are 8 CPUs at most.
- There are no threads: `clone` works only as `fork` and `vfork`.
- Only an idle CPU takes tasks from others. With more busy programs than CPUs, one CPU can keep more of them than another.
- A task that wakes up on a busy CPU waits for the next tick there, up to 4 ms or longer. So does a signal to a program that is busy on another CPU.
- Each switch to another process empties the CPU's TLB, because there are no ASIDs yet.

**What M6 left over (M7)**
- Clocks: the time of day, from the machine's clock chip, the time since the boot, and the CPU time of a program. No time ever goes back when a program changes its CPU. Without a clock chip, the time of day starts in 1970.
- `sysinfo`: the time since the boot, the load average, the memory and the number of processes. The kernel counts how long each CPU and each program runs in user mode and in the kernel.
- Files: `lseek`, `readv`, and `sendfile`, which copies inside the kernel. A `sendfile` that waits for a full pipe never keeps another program from the file.
- `/proc`: `stat`, `meminfo` and `loadavg`, and for each process a directory with `stat` and `cmdline`. `ps`, `top` and `free` read them. All of it is read-only. An open file there belongs to one process: when that is gone, it tells nothing more. One function decides who may see which process; until there are users, everybody may see all.
- Directories: `mkdir` and `rmdir` in `/tmp`, at most 64 at once, and `umask`. A program can stay in a directory that is removed, but there it finds and makes nothing.

**System calls**

| Number | Name | Notes |
|---|---|---|
| 17, 49 | `getcwd`, `chdir` | |
| 24 | `dup3` | |
| 25 | `fcntl` | |
| 29 | `ioctl` | The terminal's settings, session and front group |
| 34 | `mkdirat` | Only in `/tmp` and below |
| 35 | `unlinkat` | Files and empty directories in `/tmp` and below |
| 56 | `openat` | `O_CREAT` only in `/tmp` and below; unknown flags give `-EINVAL` |
| 57 | `close` | |
| 59 | `pipe2` | `O_CLOEXEC` and `O_NONBLOCK` |
| 61 | `getdents64` | |
| 62 | `lseek` | Files and directories; also `SEEK_DATA` and `SEEK_HOLE` |
| 63, 65 | `read`, `readv` | Files, pipes and the console |
| 64, 66 | `write`, `writev` | The console, pipes and files in `/tmp` |
| 71 | `sendfile` | From a file to any open file |
| 73 | `ppoll` | |
| 79, 80 | `newfstatat`, `fstat` | |
| 81 | `sync` | Nothing to do |
| 93, 94 | `exit`, `exit_group` | |
| 96 | `set_tid_address` | |
| 101 | `nanosleep` | |
| 113, 114 | `clock_gettime`, `clock_getres` | Clocks 0 to 7; the others give `-EINVAL` |
| 115 | `clock_nanosleep` | Clocks 0, 1 and 7; also until a point in time |
| 122, 123 | `sched_setaffinity`, `sched_getaffinity` | A process can choose CPUs only for itself |
| 124 | `sched_yield` | |
| 128 | `restart_syscall` | Only the kernel uses it: a sleep goes on after a stop |
| 129, 130 | `kill`, `tkill` | |
| 133–135, 139 | `rt_sigsuspend`, `rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn` | |
| 142 | `reboot` | |
| 154–157 | `setpgid`, `getpgid`, `getsid`, `setsid` | |
| 160 | `uname` | |
| 166 | `umask` | |
| 168 | `getcpu` | |
| 169 | `gettimeofday` | The time zone is always UTC |
| 172, 173 | `getpid`, `getppid` | |
| 174–177 | `getuid`, `geteuid`, `getgid`, `getegid` | Always 0 |
| 179 | `sysinfo` | Shared memory, buffers and swap are always 0 |
| 214, 215, 222 | `brk`, `munmap`, `mmap` | Private memory only; no file mappings |
| 220 | `clone` | As `fork` and `vfork` only; no threads |
| 221 | `execve` | Programs from the boot archive |
| 260 | `wait4` | `WNOHANG`, `WUNTRACED` and `WCONTINUED` |

Any other number gives `-ENOSYS`, and the kernel prints its name once. Of the busybox commands that the tests use, only `uptime` and `poweroff` ask for one of them, `socket`, and both work without.

## What comes next

**M8: x86-64.** Done when the same scenarios pass on `qemu-system-x86_64`. As an optional extra test, we may try to boot on the x86 model in [Rattle](https://github.com/anthropics/rattle).

**M9: RISC-V.** Done when the same scenarios pass on `qemu-system-riscv64`.

**Beyond M9.** The [Oakar OS plan](docs/OAKAR-OS-GRAND-PLAN.md) proposes persistent storage, networking, a desktop and real hardware support. Booting at EL2 and RCU remain open kernel topics.

**The language stays Rust.** We will look at Rattle again only when it is maintained, supports freestanding kernels, and has ARM64, x86-64 and RISC-V targets.

## Known limits

- **QEMU only.** Real hardware needs more work first. For example, new executable pages need an instruction-cache sync, which QEMU does not show.
- **Files live only in memory,** and programs can write only in `/tmp` and below.
- **No users or permissions yet.** Any process may call `reboot`.
- **`fork` copies every page in use** (no copy-on-write), and each switch of address space flushes the TLB (no ASIDs).
- This is a learning project. Don't use it for real work.

## Windows PC setup

Run the following steps on the separate Windows PC. The recommended setup uses Ubuntu under [WSL 2](https://learn.microsoft.com/en-us/windows/wsl/install). The host tests use the Unix commands `sh` and `sleep`. [QEMU](https://www.qemu.org/docs/master/system/target-arm.html) emulates the ARM64 guest even on an Intel or AMD PC. The current kernel boots inside QEMU and needs no changes to Windows boot settings or disk partitions.

### 1. Set up Ubuntu

If Ubuntu is already installed under WSL 2, skip installation. Otherwise open PowerShell as Administrator and run

```powershell
wsl --install -d Ubuntu
```

Restart Windows if prompted. Open Ubuntu and finish creating your Linux user. In PowerShell, `wsl --list --verbose` should show version 2 for Ubuntu. Run the remaining commands in **Ubuntu**.

### 2. Install the build tools

```bash
sudo apt update
sudo apt install -y build-essential ca-certificates curl git qemu-system-arm unzip
qemu-system-aarch64 --version
```

If the Linux version of Rust is missing, install [rustup for WSL](https://rust-lang.org/tools/install/) inside Ubuntu.

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
source "$HOME/.cargo/env"
```

`rust-toolchain.toml` selects stable Rust, Clippy, rustfmt, LLVM tools and the targets `aarch64-unknown-none-softfloat` and `x86_64-unknown-none` (M8; the x86-64 kernel is not complete yet). Rustup installs them on first use in the project.

### 3. Get the source

Keep the project in [Ubuntu's home directory](https://learn.microsoft.com/en-us/windows/wsl/filesystems). To test a local snapshot, copy `oakar-source.zip` to `C:\Oakar\oakar-source.zip` on the PC. The commands below extract it into a fresh directory and print its location.

```bash
work=$(mktemp -d "$HOME/oakar.XXXXXXXX") &&
  unzip -q /mnt/c/Oakar/oakar-source.zip -d "$work" &&
  cd "$work/oakar" &&
  pwd
```

Alternatively, for a revision already pushed to GitHub, use a fresh checkout in Ubuntu. A clone only includes published commits.

```bash
git clone https://github.com/thargyi74/rust_kernel.git "$HOME/rust_kernel"
cd "$HOME/rust_kernel"
git rev-parse --short HEAD
```

### 4. Run the suite on the PC

From the directory containing `Cargo.toml`, run

```bash
set -o pipefail
cargo xtask test 2>&1 | tee "$HOME/oakar-test.log"
```

Look for a successful exit and the final line `xtask: all checks passed`. For an interactive boot, run `cargo xtask run`. The current guest uses one emulated Cortex-A72, 512 MiB RAM and a serial console. The normal boot runs its checks and powers off.

### 5. Connect the Mac over SSH

Code is written on the Mac, and every build and test runs on the PC. With SSH, the Mac can send its source to Ubuntu and start the tests there. Do this once. It needs Windows 11 22H2 or newer, and both computers on the same private network.

**On the Mac**, make a key for this one purpose. Copy the line that the last command prints.

```sh
ssh-keygen -t ed25519 -f ~/.ssh/oakar_pc
ssh-add --apple-use-keychain ~/.ssh/oakar_pc
cat ~/.ssh/oakar_pc.pub
```

**In Ubuntu**, install the SSH server on port 2222. It accepts keys only, no passwords. Put the copied line in place of `PASTE THE LINE HERE`.

```bash
sudo apt install -y openssh-server rsync python3
printf 'Port 2222\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n' |
  sudo tee /etc/ssh/sshd_config.d/10-oakar.conf
mkdir -p ~/.ssh && chmod 700 ~/.ssh
echo 'PASTE THE LINE HERE' >> ~/.ssh/authorized_keys
chmod 600 ~/.ssh/authorized_keys
whoami
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
```

Keep the last two results: your Ubuntu user name, and the server's fingerprint.

**In Windows**, add these lines to the file `.wslconfig` in your user folder (`notepad "$env:USERPROFILE\.wslconfig"`). They turn on [mirrored networking](https://learn.microsoft.com/en-us/windows/wsl/networking#mirrored-mode-networking), so that the Mac can reach Ubuntu.

```ini
[wsl2]
networkingMode=mirrored
```

Then, in PowerShell as Administrator, open the port and restart WSL. `ipconfig` shows the PC's IPv4 address.

```powershell
New-NetFirewallHyperVRule -Name "Oakar-SSH" -DisplayName "Oakar SSH" -Direction Inbound -VMCreatorId '{40E0AC32-46A5-438A-A0B2-2B479E8F2E90}' -Protocol TCP -LocalPorts 2222
wsl --shutdown
ipconfig
```

Open Ubuntu again and **keep its window open** while you work, because WSL stops when it is idle. `ss -ltn` should list port 2222. Never forward this port to the internet in your router.

**On the Mac**, add this to `~/.ssh/config`, with your own address and user name. Keep them out of this repository, because it is public.

```
Host oakar-pc
    HostName <the PC's IPv4 address>
    Port 2222
    User <your Ubuntu user name>
    IdentityFile ~/.ssh/oakar_pc
    IdentitiesOnly yes
```

Now test it from the Mac. The first time, compare the fingerprint with the one from Ubuntu before you answer `yes`.

```sh
ssh oakar-pc '. "$HOME/.cargo/env" && uname -sm && rustc --version && qemu-system-aarch64 --version'
```

The tests run in `~/oakar-work` on the PC. That folder is a copy of the Mac's source. Don't edit files there: the next run replaces them.

### Optional Linux reference

Only source study needs `reference/linux`. Git ignores that folder. The build and tests use the fixtures included in the project.

```sh
git clone https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git reference/linux
git -C reference/linux checkout v7.3
```

## Build, run, test

Run these commands in Ubuntu on the Windows PC.

| Command | What it does |
|---|---|
| `cargo xtask test` | Runs every check: host unit tests, then each QEMU boot scenario (a hang counts as a failure). Without `--arch` it tests both architectures; `--arch aarch64` or `--arch x86_64` tests one. The other commands take `--arch` too, except `fetch-busybox`, and mean ARM64 without it |
| `cargo xtask test --arch x86_64 --kvm` | The same checks on the PC's own CPU, which is faster and stricter than QEMU's. Only for x86-64, and only if `/dev/kvm` exists. `scenario`, `run` and `measure` take `--kvm` too |
| `cargo xtask scenario smp --times 20` | Boots one of the scenarios below, here 20 times. The first failure ends it |
| `cargo xtask run` | Builds the kernel and boots it in QEMU in your terminal (quit with Ctrl-A, then X) |
| `cargo xtask run --busybox` | Boots into the shell of a real Linux program, Alpine's busybox (end it with `poweroff -f`) |
| `cargo xtask run --smp 8` | Boots a machine with 8 CPUs (1 to 8; without the option there are 4). It goes with the other options |
| `cargo xtask measure --smp 4` | Boots a kernel that measures task switches, wake-ups and locks, and prints the times. It is no test |
| `cargo xtask fetch-busybox` | Downloads that program once and checks its hash. `--file <path>` takes a copy you have already |
| `cargo xtask build` | Builds the user programs and the cpio archive, then `target/aarch64-unknown-none-softfloat/debug/Image` (the file QEMU boots). For x86-64 that is `target/x86_64-unknown-none/debug/vmlinux` |
| `cargo test` | Runs only the host unit tests (`xtask`, `klib`) |

### Busybox

The tests need `cargo xtask fetch-busybox` once. The program is Alpine Linux's static busybox, under GPL-2.0. It is not part of this repository: Git ignores `third_party/busybox/`. It only ever runs inside QEMU, never on the PC itself.

**Check the signature** before the first fetch, and again before the hash in `xtask/src/busybox.rs` ever changes. The hash proves that the file is the one we chose. Alpine's signature proves that it came from Alpine. In Ubuntu:

```bash
mkdir -p ~/oakar-busybox && cd ~/oakar-busybox
curl -fLO --proto '=https' https://dl-cdn.alpinelinux.org/alpine/edge/main/aarch64/busybox-static-1.38.0-r13.apk
python3 - <<'EOF'
import hashlib, io, tarfile, zlib

# The package is three gzip streams: the signature, the control data, the files.
data, parts = open("busybox-static-1.38.0-r13.apk", "rb").read(), []
while data:
    stream = zlib.decompressobj(31)
    stream.decompress(data)
    parts.append(data[:len(data) - len(stream.unused_data)])
    data = stream.unused_data
assert len(parts) == 3, len(parts)
tars = [tarfile.open(fileobj=io.BytesIO(part), mode="r:gz") for part in parts]
name = tars[0].getnames()[0]
open("signature", "wb").write(tars[0].extractfile(name).read())
open("control", "wb").write(parts[1])
info = tars[1].extractfile(".PKGINFO").read().decode()
datahash = [line.split(" = ")[1] for line in info.splitlines() if line.startswith("datahash")]
print("signed with:", name)
print("datahash:", "OK" if datahash == [hashlib.sha256(parts[2]).hexdigest()] else "WRONG")
print("program:", hashlib.sha256(tars[2].extractfile("bin/busybox.static").read()).hexdigest())
EOF
```

The first line names the key: `.SIGN.RSA.<key>`. Take that key from [Alpine's own source](https://gitlab.alpinelinux.org/alpine/aports/-/tree/master/main/alpine-keys), not from the package. If it is not there, stop.

```bash
key='<the name after .SIGN.RSA.>'
curl -fL --proto '=https' -o "$key" "https://gitlab.alpinelinux.org/alpine/aports/-/raw/master/main/alpine-keys/$key"
openssl dgst -sha1 -verify "$key" -signature signature control
```

Use `-sha256` in place of `-sha1` if the name starts with `.SIGN.RSA256.`. The results must be `datahash: OK`, `Verified OK`, and the same hash as in `xtask/src/busybox.rs`. Then keep this copy: `cargo xtask fetch-busybox --file ~/oakar-busybox/busybox-static-1.38.0-r13.apk`.

Build the kernel only through `cargo xtask`. The kernel embeds one cpio archive with the user programs and the boot files. xtask writes it and passes its path in `RUST_KERNEL_INITRAMFS`, so a plain `cargo build -p vmlinux` stops with an `env!` error.

`cargo xtask test` boots 37 scenarios on ARM64 and 9 on x86-64. These are ARM64's; x86-64's come after them. In each one, the machine's clock starts at 2026-01-02 03:04:05 UTC; with `cargo xtask run` it shows the real time. All have one CPU, but for `gate`, `load`, `tty-load`, `tty-race` and those with `smp` in their name. The ordinary kernel runs in `boot`, `el2`, `rdinit`, `tty`, `busybox`, `busybox-ctrl-c`, their `-smp` forms, `load` and `tty-load`. The others are built with a cargo feature `test-<name>` (`smp-8` with `test-smp`, `gate` with `test-smp-gate`, `reserve-smp` with `test-smp-reserve`):
- `boot`: a normal boot. It runs the memory, kernel-stack, user-page-table, user-copy, interrupt, tick and context-switch self-tests. Then PID 1 unpacks the root file system and runs the path-walk self-test, the exit/wait self-test, the leak self-test (five runs of `forktest`, `fstest`, `pipetest`, `vforktest`, `vforksmp`, `memtest`, `sigtest`, `proctest` and `smptest` must leave the counts of free pages, open files, pipes, scratch files, tasks, address spaces and sleepers unchanged) and the scheduler self-test. Then it execs `/init`, which runs the user programs below, and the boot ends with `reboot: Power down`.
- `boot-smp`, `tty-smp`, `busybox-smp` and `busybox-ctrl-c-smp`: the same as `boot`, `tty`, `busybox` and `busybox-ctrl-c`, but with 4 CPUs. In `boot-smp`, `smptest` really has several CPUs.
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
- `sched-locked`: a kernel thread calls `schedule()` with a spinlock held; it must panic with `BUG: scheduling while atomic: 1 spinlock held`.
- `smp` and `smp-8`: a machine with 4 and with 8 CPUs. The kernel starts them all, and each one must take its own timer ticks and 100 interrupts from CPU 0. Then threads on different CPUs wake each other 80,000 times. Three races of a wake-up are forced 100 times each: during the switch away from the sleeper, during its move to another CPU, and with a CPU number that is old by then. After that the threads wake each other again while they change their CPU all the time. Then eight busy threads start on CPU 0, and every idle CPU must take one. Last, a thread on each CPU takes the same sleeping lock 5,000 times. No user program runs.
- `smp-late`: CPU 2 comes after the kernel has given it up. It must stay out, and the kernel must not try CPU 3.
- `smp-panic`: CPU 2 panics while the others print. They must stop first; one complete report, and nothing after it.
- `smp-panic-two`: CPUs 1 and 2 panic at the same time. Only one of them may report.
- `smp-panic-console`: CPU 2 panics while CPU 1 is inside a message that never ends. The report comes all the same, on a new line.
- `smp-panic-off`: CPU 1 panics while CPU 0 powers the machine off. The report must still come.
- `gate`: `vforksmp` runs as PID 1 on two of four CPUs. After `vfork`, parent and child share their memory, and each one runs on its own CPU. A page that one of them unmaps must be gone on both CPUs (100 and 50 rounds), and a parent that is killed must not keep the old page tables in use (20 rounds). The kernel holds the processes at the right places, and counts only rounds in which every step had its place and its order.
- `reserve-smp`: two programs with much memory `fork` at the same time on two CPUs, and there is not enough for both. The kernel must keep its memory reserve, both parents must live on, and all pages must come back.
- `load`: `loadtest` runs as PID 1. Eight lanes run the test programs of M4 to M7 at the same time, ten rounds each.
- `tty-load`: `ttytest` with six busy programs beside it.
- `tty-race`: in this kernel, a read of the terminal waits 50 ms between its check and the taking of the line. In this time another program puts the reader into the background. The reader must not get a line that is typed afterwards.
- `proc-hidden`: in this kernel, a program with the `umask` 707 may not see PID 1 in `/proc`. It must find nothing about it, also in the files that it opened before, when it still could see it.
- `sea`: a bus error before the MMU is on; it must die with `synchronous external abort`, as Linux's `do_sea` does.
- `rdinit`: the boot command line `rdinit=` chooses the first program and its arguments.
- `no-rtc`: the kernel finds no clock chip. It must boot all the same, and the time of day starts in 1970.
- `tty`: `ttytest` runs as PID 1, and the test types its answers: lines and their editing, raw mode, `ppoll`, Ctrl-C and Ctrl-Z, and programs in the background that use the terminal.
- `busybox`: M6's exit test. The shell of Alpine's busybox is PID 1. The test types commands, among them `echo`, `ls /`, `cat`, `ps`, `top` and `free`, and checks what they print.
- `busybox-ctrl-c`: the same shell in a session of its own. Ctrl-C and Ctrl-\\ must end the program that runs, and not the shell. Ctrl-Z must stop it, and `jobs`, `bg` and `fg` must work.

The x86-64 kernel starts, reports faults and powers off. It has no interrupts and no user programs yet, so a normal boot ends with a panic that says what is missing. Its scenarios (QEMU's machine `q35`, one CPU):
- `panic`, `recursive-panic` and `oom`: as on ARM64.
- `old-cpu`: a CPU without SMEP and SMAP. The kernel must say what is missing, and stop.
- `fault`: a breakpoint (`int3`) in the kernel; it must print Linux's `Oops: int3` report.
- `nested-fault`: as on ARM64.
- `unmapped`: a read of an unmapped address; it must print `BUG: unable to handle page fault for address` and the two `#PF:` lines.
- `stack-overflow`: endless recursion runs into the guard page below the boot stack; the double fault must be reported from a stack of its own.
- `noncanonical`: a read of an address that no x86-64 CPU can use; it must be a `general protection fault`, not a page fault.

The user programs are ELF files built into the kernel (`user/src/bin`):
- `init`: PID 1. It runs each program below as its child, reaps it and any orphan it adopts, prints how each one ended, then calls `reboot(POWER_OFF)`.
- `hello`: prints its `argv` and `envp`, and checks the `-ENOSYS`, `-EFAULT`, `-EBADF` and `-EIO` errors and its own `.data` and `.bss`.
- `fault`: reads kernel memory (`fault kernel`), or overflows its 64 KiB stack (`fault stack`); each is killed by SIGSEGV.
- `undef`: runs an undefined instruction and is killed by SIGILL.
- `forktest`: `fork`, `wait4`, `getpid`, `getppid`, `execve` and their errors, an orphan adopted by `init`, and a child that preempts its spinning parent.
- `fstest`: `openat`, `read`, `readv`, `lseek`, `sendfile`, `close`, `dup3`, `mkdirat`, `unlinkat`, `umask` and their errors, the 64-fd limit, what `fork` and `execve` do with fds, and scratch files and directories in `/tmp` with their limits.
- `pipetest`: `pipe2`, blocking and nonblocking pipes, end of file, `-EPIPE`, atomic writes, `readv` and `sendfile` with a pipe, and M5's exit test: it runs `cat /etc/message` with its output on a pipe and checks every byte.
- `cat`: copies files to its standard output. `init` does not run it; `fstest` and `pipetest` exec it, also to see which fds `execve` closed.
- `fptest`: each process keeps its own FP/SIMD registers.
- `memtest`: `brk`, `mmap`, `munmap`, their errors, and what happens when memory runs out.
- `pie`: a static PIE program, which the kernel loads at another address than the one it was linked for.
- `vforktest`: `vfork`, with an exec, a failed exec and a child that dies.
- `vforksmp`: `vfork` on two CPUs, for the scenario `gate`. The leak self-test runs it with `quiet`. `init` does not run it.
- `smptest`: what two programs on two CPUs must not break: pipes and files that they share, moves between CPUs, and signals. With one CPU it does nothing. `smptest measure` prints how long some things take.
- `timetest`: the time of day, the clock numbers and the CPU time. No time may go back, on whatever CPU a program reads it. Then sleeps, also with a stop in the middle.
- `proctest`: `sysinfo` and `/proc`: its list, the states and times of a process, its arguments, and what an open file says when the process is gone. No file may hold an address of the kernel.
- `loadtest`: runs the other test programs, many at the same time, for the scenario `load`. `init` does not run it.
- `sigtest`: `kill`, signal handlers, interrupted calls, `SIGCHLD`, `SIGPIPE`, process groups and sessions, and stopping and continuing a process.
- `ttytest`: the terminal. It runs only in the scenarios `tty`, `tty-smp`, `tty-load` and `tty-race`, because somebody must type.
- `spin`: two copies (`spin 1`, `spin 2`) run at once; each checks that `x19`-`x28` and `TPIDR_EL0` survive preemption.

It also checks that the kernel depends on no outside crates, that `unsafe` appears in the user programs only in `user/src/sys.rs` and the file of each architecture in `user/src/sys/`, and it runs clippy on every kernel crate and the user crate. It disassembles the default kernel, too: no atomic read-modify-write outside an allowlist (`SpinLock`, `Arc`), and no `dc zva`, because neither is reliable with the MMU off; and both exception-return paths must mask all of DAIF first. It prints one `xtask: policy:` line for each of these rules.

The busybox shell at work is in the [M6 study note](docs/study/06-busybox.md#what-really-happened-m6-built-and-tested-2026-12-24-to-2026-12-26). This is the output of a real `cargo xtask run`, from the end of M5:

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
Memory: 514564K/524288K available (592K kernel code, 84K rwdata, 6312K rodata, 9724K reserved)
rust_kernel: page allocator self-test OK (128641 pages)
rust_kernel: heap self-test OK
rust_kernel: kernel stack self-test OK
rust_kernel: user page table self-test OK
rust_kernel: uaccess self-test OK
rust_kernel: irq self-test OK (SGI 15, on the IRQ stack)
arch_timer: cp15 timer running at 62.50MHz (virt).
rust_kernel: tick self-test OK (HZ=250, 25 jiffies in 101 ms)
rust_kernel: context switch self-test OK (4 switches, TLS kept)
rust_kernel: boot stack: 46320 of 65536 bytes used
rust_kernel: rootfs: 15 entries unpacked from the built-in initramfs
rust_kernel: path walk self-test OK
exit-a (2) used greatest stack depth: 55872 bytes left
exit-c (4) used greatest stack depth: 55344 bytes left
rust_kernel: exit/wait self-test OK (4 children reaped, 1 orphan adopted by init)
forktest (7) used greatest stack depth: 54848 bytes left
forktest (10) used greatest stack depth: 53056 bytes left
forktest (12) used greatest stack depth: 52856 bytes left
rust_kernel: leak self-test OK (5 runs of forktest, fstest and pipetest; pages, files, pipes and scratch unchanged): 128592 pages free
rust_kernel: scheduler self-test OK (sched-a 96 ms, sched-b 100 ms)
Hello from EL0!
hello: argc 1, argv[0] hello
hello: envp[0] HOME=/
rust_kernel: unknown system call 18446744073709551615
hello: unknown system call gives -ENOSYS
hello: write from a kernel address gives -EFAULT
hello: write to fd 3 gives -EBADF
hello: write from an unmapped address gives -EFAULT
hello: write running off a mapped page gives -EFAULT
hello: read from the console gives -EIO, a zero-length read 0
hello: close of fd 3 gives -EBADF
hello: a zero-length write from a kernel address gives -EFAULT
hello: .data and .bss work
init: hello[122] exited with code 0
fault: reading kernel memory at 0x40080000
fault[123]: unhandled exception: DABT (lower EL), ESR 0x000000009200000f, level 3 permission fault
pc : 00000000004006a0
lr : 000000000040069c
sp : 000000003ffffe80
init: fault[123] killed by signal 11
fault: overflowing the user stack
fault[124]: unhandled exception: DABT (lower EL), ESR 0x0000000092000007, level 3 translation fault
pc : 0000000000400220
lr : 00000000004002a0
sp : 000000003ffefc90
init: fault[124] killed by signal 11
undef: running an undefined instruction
undef[125]: unhandled exception: undefined instruction
pc : 0000000000400008
lr : 000000000040013c
sp : 000000003ffffee0
init: undef[125] killed by signal 4
forktest: getppid is 1 OK
forktest: clone with CLONE_VM gives -EINVAL OK
forktest: fork, exit 42 and wait OK
forktest: wait4 with no child gives -ECHILD OK
forktest: wait4 WNOHANG OK
forktest: wait4 with unknown options gives -EINVAL OK
forktest: wait4 into read-only text gives -EFAULT, child reaped OK
forktest: orphan adopted by init OK
forktest: execve of a missing file gives -ENOENT OK
init: reaped orphan [131]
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
hello: read from the console gives -EIO, a zero-length read 0
hello: close of fd 3 gives -EBADF
hello: a zero-length write from a kernel address gives -EFAULT
hello: .data and .bss work
forktest: fork+exec+wait OK
forktest: a spinning child preempted its parent OK
init: forktest[126] exited with code 0
fstest: open and read /etc/message OK
fstest: a second open has its own position OK
fstest: read to EOF OK
fstest: read into a bad buffer gives -EFAULT, position kept OK
fstest: path lookup errors OK
fstest: directories and open flags OK
fstest: openat relative to a directory fd OK
fstest: close, and the lowest free fd is reused OK
fstest: dup3 shares a position and replaces the target OK
fstest: 64 fds, then -EMFILE OK
fstest: fork shares the open file, not the table OK
fstest: a failed exec keeps every fd OK
fstest: exec closes close-on-exec fds only OK
fstest: create, write and read back /tmp/a OK
fstest: the boot files cannot be changed OK
fstest: an unlinked file lives while it is open OK
fstest: /tmp limits give -ENOSPC and -EFBIG OK
init: fstest[134] exited with code 0
pipetest: pipe2 gives a read end and a write end OK
pipetest: read with a bad buffer keeps the data OK
pipetest: nonblocking empty and full OK
pipetest: EOF after the writer closes OK
pipetest: write with no reader gives -EPIPE OK
pipetest: pipe2 with a bad pointer leaks no fd OK
pipetest: pipe2 with one free slot gives -EMFILE OK
pipetest: a blocked reader wakes at EOF OK
pipetest: a blocked writer gets -EPIPE when the reader goes OK
pipetest: cat /etc/message through a pipe: 12288 bytes, then EOF OK
pipetest: two writers' 4096-byte records stay whole OK
init: pipetest[139] exited with code 0
spin 2: round 1 OK
spin 1: round 1 OK
spin 2: round 2 OK
spin 1: round 2 OK
spin 1: round 3 OK
spin 2: round 3 OK
spin 2: round 4 OK
spin 1: round 4 OK
spin 2: round 5 OK
spin 1: round 5 OK
spin 2: round 6 OK
spin 1: round 6 OK
spin 2: round 7 OK
spin 1: round 7 OK
spin 2: round 8 OK
spin 2: done
spin 1: round 8 OK
spin 1: done
init: spin[145] exited with code 0
init: spin[146] exited with code 0
reboot: Power down
```

The PIDs, the stack depths, the free-page count and the scheduler times change from run to run. So do the order of the `spin` lines and where the orphan line falls.

## Crate map

| Crate | Builds for | `unsafe`? | Linux counterpart |
|---|---|---|---|
| `xtask` | test host | forbidden (host tool) | `scripts/`, `Makefile` |
| `klib` | test host + kernel | forbidden | `lib/` and the algorithms of `mm/` that can be tested on the host: device-tree walker, memblock, buddy allocator, the memory layout, slab size classes, tick math, the EEVDF run queue, the process tree, the ELF parser, VMAs and the exec stack, the cpio parser, paths, file-descriptor slots and the pipe ring, system-call decoding, Linux's user-visible numbers (`uapi`). Also pure CPU data formats in `klib/src/arch/<arch>/` (page-table descriptors, MAIR/TCR values, ESR decoding and Linux's fault tables) and device facts (GIC, arch timer) |
| `foundation` | kernel | **only here** (and `user/src/sys.rs`, `user/src/sys/`) | `arch/*` (exception entry, the GIC, the timer, the context switch, user copies); the low-level parts of `mm/` (MMU on, page allocator, `GlobalAlloc` heap, kernel stacks, user page tables); locking (`SpinLock`) |
| `kernel` | kernel | forbidden | `init/`, `kernel/`, `mm/`, `fs/`, `drivers/`, `usr/` (the embedded user programs) |
| `vmlinux` | kernel | entry glue only | `vmlinux` (the final linked image) |
| `user` | EL0 programs (ELF files) | only in `user/src/sys.rs` and `user/src/sys/` (the system calls) | `tools/include/nolibc` |

**Path rule:** Linux path `X` corresponds to our `kernel/src/X`. For example, `kernel/sched/core.c` becomes `kernel/src/kernel/sched/core.rs`. CPU-specific code goes in `foundation/src/arch/<arch>/`.
