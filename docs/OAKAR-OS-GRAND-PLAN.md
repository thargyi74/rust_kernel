# Oakar OS — Grand Architecture Plan

**First desktop goal.** On the separate Windows PC, boot our own kernel in a **512 MiB** virtual machine, open a terminal and an editor side by side, save a file, reboot, and read the same file back. The entire demonstration should work from the keyboard.

**[Windows PC setup and testing](#8-windows-pc-setup-and-testing)** covers the source ZIP, WSL 2, Ubuntu, Rust, QEMU and the test log.

Oakar is a lightweight operating system for ARM64, x86-64 and RISC-V computers. We will build its kernel, system services, desktop and applications in Rust. We want a developer to be able to boot into a useful environment, learn its shortcuts quickly and change its behavior through plain-text files.

**Starting point, 2026-12-24.** M0–M5 are complete on ARM64 in QEMU. Part 1 of M6 is complete. The [kernel roadmap](superpowers/plans/2026-11-25-rust-kernel.md) and [M6 implementation plan](superpowers/plans/2026-12-24-m6-busybox.md) guide that work. M10–M23 below are proposed milestones. The desktop, hardware support and performance budgets describe future work.

## 1. Design principles

| Reference | What we will take from it |
|---|---|
| [Linux](study/00-linux-tree-tour.md) | A monolithic kernel, a common file interface, per-architecture ports and a measurable path toward Linux system-call compatibility. |
| [Redox](study/redox-overview.md) | Explicit ownership of memory and resources. Use process boundaries to contain failures in desktop programs and services. |
| [Omarchy](study/omarchy-overview.md) | Keyboard-first workflows, tiling, coherent themes, useful defaults and a command-line equivalent for desktop actions. |

### Language and dependencies

- **Rust first.** Write all native Oakar components ourselves. Use the Rust toolchain's `core` and `alloc` on the target. Keep external crates out of the kernel, user libraries, desktop, services and apps. Host tools can use `std`.
- **Small, auditable boundaries.** Keep kernel `unsafe` code in `foundation` apart from the existing `vmlinux` entry glue. Use assembly only where the CPU interface requires it. Keep raw user-space system-call stubs behind safe Rust wrappers.
- **Independent user space.** BusyBox is a [compatibility test](study/06-busybox.md). Native Oakar images will boot our own init, shell and utilities. Existing Linux applications require individual compatibility tests before we claim support.
- **Optional Rattle research.** [Anthropic's Rattle](https://github.com/anthropics/rattle) is a research preview. Start with an isolated algorithm such as the pipe ring. Specify its bounds and ordering rules, prove them for the Rattle version and compare its behavior with Rust on the same inputs. A proof applies to the implementation it covers. Keep Rust builds independent of Rattle. Reconsider target use only after maintenance, freestanding support and all three CPU targets are established.

## 2. System architecture

The kernel provides processes, virtual memory, files, devices, networking and access checks. User processes decide how to launch programs, arrange windows and manage a session. The desktop can restart while the serial console stays usable.

```mermaid
flowchart TD
    Apps["Terminal · Editor · Files · Settings"]
    Desktop["Desktop shell · Launcher · Bar · Workspaces"]
    Compositor["Tiling compositor · Focus · Input · Display"]
    Services["Init · Session · Network · Audio · Packages"]
    Libraries["Rust runtime · IPC · Graphics · Fonts · UI"]
    ABI["System calls · File descriptors · Shared memory"]
    Kernel["Kernel · Scheduler · Memory · VFS · Network · Drivers"]
    Machine["Foundation · CPU entry · MMU · Interrupts · Device access"]
    Targets["ARM64 · x86-64 · RISC-V"]

    Apps --> Libraries
    Desktop --> Libraries
    Compositor --> Libraries
    Services --> Libraries
    Libraries --> ABI
    ABI --> Kernel
    Kernel --> Machine
    Machine --> Targets
```

### Proposed Rust workspace

Keep the current kernel layout. Add user-space components as the milestones need them. Each row describes who owns a responsibility. Future directories are proposals.

| Component | Responsibility |
|---|---|
| `foundation/` and `vmlinux/` | Hardware access, entry, address-space changes and final kernel image. |
| `klib/` | Algorithms and data formats that can run in host tests, including scheduling, ELF parsing and terminal input. |
| `kernel/` | Process lifetime, permissions, memory policy, VFS, networking, drivers and system-call dispatch. |
| `user/` | Keep the small kernel test programs and their system-call probes. |
| `libs/` | Native runtime, system-call wrappers, IPC, drawing, fonts, text layout and widgets. |
| `services/` | PID 1, session startup, device management, network configuration, audio and updates. |
| `desktop/` and `apps/` | Compositor, desktop shell, launcher, status bar, terminal, editor, file manager and settings. |
| `xtask/` | Host builds, image creation, QEMU scenarios, policy checks and performance reports. |

### Interfaces and ownership

| Boundary | Contract |
|---|---|
| Program to kernel | Follow each architecture's Linux calling convention, numbers, argument layouts and error values for implemented calls. Translate errors into Rust results in the runtime. Unsupported calls return `-ENOSYS`. |
| Service to service | Start with pipes for simple streams. Add local sockets, peer credentials and descriptor passing for session services. Version messages, bound their sizes and reject invalid requests before acting. |
| App to compositor | The app draws into its own shared buffers and submits changed regions. The compositor validates dimensions and lengths, presents the frame and releases buffers for reuse. Reclaim resources on disconnect. |
| Kernel to hardware | CPU-specific code handles entry, address translation and interrupts. Shared drivers use checked device access. Select drivers from the devices discovered at boot. |
| Desktop to system tools | The settings UI and `oakar` command use the same service operations. Enforce permissions in the service and kernel so a client cannot bypass them. |

### Boot and recovery

This is the target boot sequence for an installed Oakar system. The current QEMU kernel still runs the test suite through `/init`.

```mermaid
sequenceDiagram
    participant B as Boot loader
    participant K as Oakar kernel
    participant I as Native init
    participant S as User session
    participant D as Desktop
    B->>K: Load kernel, boot data and initial filesystem
    K->>K: Initialize memory, interrupts, scheduler and devices
    K->>I: Start PID 1 with a console
    I->>I: Mount storage and start essential services
    alt System volume is usable
        I->>S: Start an authenticated session
        S->>D: Start compositor and desktop shell
        alt Desktop accepts input
            D-->>S: Report ready
        else Display unavailable or repeated startup failure
            S-->>I: Request text session
            I->>S: Provide a console shell
        end
    else System volume failed to mount
        I->>I: Start recovery from the initial filesystem
    end
```

PID 1 reaps orphaned processes, starts only required services and limits restart attempts. A failed panel can restart independently. If the compositor repeatedly fails, preserve a text login and diagnostics. The recovery environment must work without networking or the installed desktop.

## 3. The Oakar desktop

The first desktop uses a software renderer, an original bitmap font and a small Rust widget library. Start with a single display, predictable tiling and visible keyboard focus. Add GPU acceleration after profiling drawing and presentation costs.

| Action | Proposed default | Expected behavior |
|---|---|---|
| Open a terminal | `Super+Return` | Open alongside the focused window. Use the active terminal's directory when available, otherwise use the home directory. |
| Launch an application | `Super+Space` | Search installed commands and apps by name. |
| Change workspace | `Super+1` through `Super+9` | Return to the last focused window on that workspace. |
| Move a window | `Super+Shift+1` through `Super+Shift+9` | Move the focused window and recompute its tile. |
| Change appearance | `oakar theme set <name>` | Use one palette for the desktop, terminal, editor and widgets. |

**Input path.** A keyboard or pointer driver delivers events to the compositor. The compositor handles global shortcuts and forwards other input to the focused client. The terminal translates keys to bytes for a pseudoterminal (PTY). The kernel's line discipline handles editing and signals. The shell reads from the other end. A signal generated by Ctrl-C must reach the foreground process group of the correct terminal.

**Drawing path.** The application updates its back buffer. The compositor combines changed regions and presents them through the framebuffer or VirtIO GPU. Idle windows wait for events. At 1280 × 720, two full-screen 32-bit buffers consume about 7 MiB before application surfaces. Count every allocation against the desktop budget.

**Configuration.** Load system defaults, then per-user overrides from `~/.config/oakar/`. Keep generated state separately. Validate edits before applying them. If an edit is invalid, retain the last working configuration and report the setting that failed. Expose status, application launching, themes, packages and updates through the `oakar` command.

## 4. Platform strategy

**Test host.** Use this Mac for editing, source review and preparing source archives only. Run builds, host tests, QEMU sessions and performance measurements on the separate Windows PC. Follow the [Windows workflow in section 8](#8-windows-pc-setup-and-testing). When the PC is unavailable, leave testing pending. Earlier Mac runs are historical results.

**Guest architecture.** The current kernel targets ARM64. QEMU can emulate this CPU on an x86-64 Windows PC. The x86-64 kernel port remains M8. Booting a physical PC also needs firmware and device support.

A CPU port establishes instruction-set and system-call support. Each physical model also needs a tested boot path, memory map, interrupt controller, storage, input and display drivers.

| Platform | First environment | Physical target |
|---|---|---|
| ARM64 | QEMU `virt`, the reference platform | A named Raspberry Pi model or another documented ARM64 board |
| x86-64 | QEMU with a UEFI boot path | Selected UEFI desktops and laptops |
| RISC-V 64 | QEMU `virt` | Selected development boards |
| Apple Silicon | Deferred platform research | A future native port would need a separate test device and dedicated drivers |

Keep the kernel interfaces and desktop source common across platforms. Build separate images for each target. Record the board, firmware, boot method and working peripherals for every supported physical machine. Phones, tablets and embedded editions remain longer-term extensions.

## 5. Milestones and dependencies

Work through the milestones in order. Each new milestone starts with a study, followed by a detailed plan, implementation, tests and review. The exit checks below define what we should be able to demonstrate. Later plans will refine the interfaces against the code that exists at that point.

### Kernel foundation · M0–M9

| Milestone | Deliverable | Exit check |
|---|---|---|
| M0–M5 · Complete | Workspace, ARM64 boot, memory, exceptions, processes and files | [Current QEMU scenarios](../README.md#build-run-test) cover boot, faults, scheduling, file descriptors, pipes and resource cleanup. |
| M6 · In progress | BusyBox, signals, terminal input and job control | Boot a static shell, run `echo`, `ls /` and `cat`, then interrupt a foreground job while the shell survives. |
| M7 | Multicore scheduling | Boot four CPUs and repeat process, file and terminal tests under load. |
| M8 | x86-64 port | Pass the architecture-independent scenarios in x86-64 QEMU. |
| M9 | RISC-V port | Pass the same scenarios in RISC-V QEMU. |

### From kernel to usable system · M10–M14

| Milestone | Build on | Deliverable and exit check |
|---|---|---|
| M10 · Storage | M5 VFS and device discovery | Add VirtIO block I/O, a cache and ext2. Write, sync, reboot and read identical bytes. Reject a malformed filesystem safely. |
| M11 · Protection | Processes and persistent files | Add users, groups, file modes and privilege checks. A second user cannot open a private file, control another session or reboot the machine. |
| M12 · Networking | Drivers and permissions | Build VirtIO networking, sockets, IPv4, TCP, UDP, DHCP and DNS. Acquire an address, resolve a local name and transfer a file on a private test network. |
| M13 · Native user space | M6 and M10–M11 | Boot a Rust init, runtime, shell and basic utilities. Run a pipeline and restart a failed service without BusyBox in the image. |
| M14 · Sessions and IPC | M11 and M13 | Add PTYs, a minimal `/proc`, local sockets, descriptor passing, shared memory and service supervision. Run two isolated shells. Verify session ownership, directory lookup and cleanup after a client dies. |

### Native desktop · M15–M19

| Milestone | Build on | Deliverable and exit check |
|---|---|---|
| M15 · Devices | Memory mappings and device access | Present a test pattern with the framebuffer or VirtIO GPU. Receive keyboard and pointer events while the serial console remains available. |
| M16 · Graphics | M15 | Implement software drawing, clipping, fonts, text layout and widgets. Compare rendered test scenes with expected pixels, including boundaries and empty regions. |
| M17 · Compositor | M14–M16 | Tile two clients, change focus, resize and close them. A malformed frame or crashed client leaves the other client usable. |
| M18 · Desktop shell | M17 | Add workspaces, launcher, bar, shortcuts and themes. Complete a keyboard-only session and recover from a bad configuration. |
| M19 · Applications | M10 and M14–M18 | Deliver the terminal, editor, file manager and settings. Pass the 512 MiB desktop demonstration below. |

### Installation and release · M20–M23

| Milestone | Build on | Deliverable and exit check |
|---|---|---|
| M20 · Packages and updates | M10–M13 and a bootable desktop | Build versioned system images and packages. Reject invalid updates and recover the previous system after an interrupted installation. |
| M21 · Hardware services | Drivers and service supervision | Add audio, further device drivers and power management. Play a test stream, suspend and resume on supported hardware, then verify input, storage and audio. |
| M22 · Installation and recovery | M20–M21 | Install to a disposable disk, boot without the installer, recover a failed update and repeat on each physical model we intend to support. |
| M23 · Oakar 1.0 | All prior milestones | Pass compatibility, resource, recovery and security reviews. Publish reproducible build instructions, measured results, supported devices and known limits. |

## 6. Security, updates and recovery

- **Memory.** Preserve separate process address spaces, checked user copies and the rule that writable memory cannot also be executable. Bound buffers, handles and queued work per client. Test exhaustion and recovery.
- **Permissions.** Run desktop apps as the signed-in user. Give services only the files and device access they require. Restrict raw input and display ownership to the active session. Keep privileged installation work outside the desktop UI.
- **Updates.** Verify signed metadata and image contents before activation. Use established signature formats and published test vectors. Require independent review of the verification code before enabling remote updates. Keep the previous bootable image until the new one passes its startup checks.
- **Recovery.** Keep user data separate from the replaceable system image. Record successful migrations, make retries safe and test rollback with existing user files. A failed update must leave a bootable system or a working recovery console.

## 7. Performance and acceptance

These are **proposed targets**. Measurements will begin as the corresponding components become available. Establish the baseline on the Windows PC with a release build, a 512 MiB ARM64 QEMU `virt` guest, one virtual CPU and a 1280 × 720 display. Record the host CPU, Windows version, QEMU version, acceleration mode, build revision and image size with each result. Report other architectures separately.

| Metric | Target | Measurement |
|---|---:|---|
| Graphical VM memory | 512 MiB | Complete the desktop demonstration with swapping disabled. |
| Idle desktop memory | ≤ 128 MiB | Count guest memory in use after 60 seconds idle, including the kernel and graphics buffers. Count shared pages once. |
| Base system image | ≤ 256 MiB | Measure the uncompressed bootable base image, excluding user data and recovery media. |
| Desktop startup | ≤ 5 s | Time from kernel entry to the first frame that accepts a shortcut. |
| Terminal launch | ≤ 100 ms | Time from the shortcut event to the first visible shell prompt. |
| Idle CPU | < 1% | Measure guest CPU time outside the idle task over 60 seconds without input. |

Collect repeated timing samples and report the median and 95th percentile. Track interactive latency while CPU-bound jobs run. Keep the existing EEVDF scheduler as the baseline for any future comparison with Omarchy's scheduler changes.

### Test strategy

1. **Host tests.** Use `cargo test` for pure algorithms, data formats and host tooling. Extend coverage to parsers, drawing and layout as the libraries arrive.
2. **Kernel tests.** Keep `cargo xtask test` as the regression entry point. Run boot, fault, resource exhaustion, process and file tests on every supported virtual platform.
3. **Graphical tests.** Inject keyboard and pointer events into a disposable VM. Wait for visible results or explicit readiness signals. Check focus, rendering, clipboard isolation between sessions, application crashes and console fallback.
4. **Hardware tests.** Record boot, storage, input, display, network, audio, power and recovery results per supported model. Document missing features.

### First complete desktop demonstration · M19

1. Boot the 512 MiB VM from a clean Oakar image with a writable data disk.
2. Start a user session and open a terminal with `Super+Return`.
3. Launch the editor from the keyboard. Confirm that both windows are visible and that focus moves between them.
4. Save `Hello from Oakar` to `~/hello.txt`. Read it in the terminal and locate it in the file manager.
5. Change the theme in Settings. Confirm that both apps adopt it.
6. Reboot using the same disk. Verify the file contents and theme, then return to the text console.

The demonstration succeeds when every step works on our kernel with the native Oakar user space. The M20–M23 release work then makes the system installable, recoverable and measurable on the machines we support.

## 8. Windows PC setup and testing

**Run every command in this section on the separate Windows PC.** The recommended environment is Ubuntu under WSL 2. Ubuntu supplies the Unix tools the test runner uses, including `sh` and `sleep`. [QEMU](https://www.qemu.org/docs/master/system/target-arm.html) emulates the ARM64 machine even on an Intel or AMD PC. Windows stays installed. This workflow requires no bootable USB drive or disk repartitioning.

| Where | Responsibility |
|---|---|
| Development Mac | Edit and review source. Prepare `target/oakar-source.zip` with source, project configuration, documentation and test fixtures. Leave out build artifacts, local settings and reference repositories. |
| Windows PC | Receive the ZIP and host WSL 2. |
| Ubuntu in WSL 2 | Compile Rust, run the host checks, build the kernel image, launch QEMU and save logs. |
| QEMU guest | Boot Oakar. The current configuration uses the `virt` machine, one Cortex-A72 CPU, 512 MiB RAM, software emulation (`tcg`) and a serial console. |

### Step 1. Enable WSL 2 and Ubuntu

If Ubuntu already runs under WSL 2, skip installation. Otherwise open **PowerShell as Administrator** and follow [Microsoft's WSL installation guide](https://learn.microsoft.com/en-us/windows/wsl/install).

```powershell
wsl --install -d Ubuntu
```

Restart Windows if prompted. Open Ubuntu to create the Linux user account. Back in PowerShell, run `wsl --list --verbose` and confirm that Ubuntu shows version `2`.

### Step 2. Install the tools inside Ubuntu

Run all remaining commands in **Ubuntu Bash** on the Windows PC.

```bash
sudo apt update
sudo apt install -y build-essential ca-certificates curl git qemu-system-arm unzip
qemu-system-aarch64 --version
```

If Ubuntu lacks Rust, install [rustup for WSL](https://rust-lang.org/tools/install/).

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
source "$HOME/.cargo/env"
```

On first use in the project, rustup reads `rust-toolchain.toml` and installs stable Rust, Clippy, rustfmt, LLVM tools and the `aarch64-unknown-none-softfloat` target.

### Step 3. Transfer the source

**For local changes**, copy the prepared `oakar-source.zip` to `C:\Oakar\oakar-source.zip` on the PC. Extract it into a new directory in [Ubuntu's Linux filesystem](https://learn.microsoft.com/en-us/windows/wsl/filesystems). This keeps earlier runs and their build products separate.

```bash
work=$(mktemp -d "$HOME/oakar.XXXXXXXX") &&
  unzip -q /mnt/c/Oakar/oakar-source.zip -d "$work" &&
  cd "$work/oakar" &&
  pwd &&
  cat SNAPSHOT.txt
```

**For published commits**, a fresh Git checkout is an alternative. Check the revision before running the suite. A clone omits changes that exist only on the Mac.

```bash
git clone https://github.com/thargyi74/rust_kernel.git "$HOME/rust_kernel" &&
  cd "$HOME/rust_kernel" &&
  git rev-parse HEAD
```

### Step 4. Run the suite and record the result

From the folder containing `Cargo.toml`, run the full suite. The log includes host tests, project policy checks, Clippy, kernel builds and QEMU scenarios.

```bash
set -o pipefail
cargo xtask test 2>&1 | tee "$HOME/oakar-test.log"
```

**Pass** requires both a successful exit and the final line `xtask: all checks passed`. If a check fails or times out, keep the log and record the failing scenario. Save the snapshot identifier or Git revision, Windows version, host CPU, `rustc -Vv` and `qemu-system-aarch64 --version` with the result. Preserve the log before the next run overwrites it.

| Other command | Purpose |
|---|---|
| `cargo test` | Run host unit tests only. |
| `cargo xtask build` | Build the user programs, boot archive and ARM64 kernel image. |
| `cargo xtask run` | Watch a normal boot on the serial console. Press Ctrl-A, then X to quit QEMU early. |

The current image runs its boot checks and powers off. The graphical demonstration belongs to M19. A successful emulated boot establishes guest behavior only. Physical PC boot and driver support require separate hardware tests.
