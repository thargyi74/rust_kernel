# Omarchy side study — what happens when you open a second terminal?

Press **Super+Return** in a terminal whose shell is in a project directory. Omarchy tries to open the next terminal in that directory. Focus a browser that started a helper shell in Downloads and the same shortcut should take you home. How does the desktop tell the two shells apart?

The answer connects three parts of our kernel project. A process has a working directory, belongs to a session and can have a controlling terminal. Omarchy reads those facts through Linux's `/proc` filesystem. **Keep M6 focused on the serial console and BusyBox.** We can test the distinction between a session and a terminal there. The desktop example gives us a useful test for later work on pseudoterminals and `/proc`.

## Sources and scope

- [Omarchy v4.6.2](https://github.com/omacom/omarchy/tree/ce72105dcd52e2708d291c824a55683700d11928) at `ce72105dcd52`, [released December 22, 2026](https://github.com/omacom/omarchy/releases/tag/v4.6.2). Omarchy paths below start at `reference/omarchy`. The tag identifies the source. The top-level `version` file still says `4.0.0.alpha`. On an installed system, `bin/omarchy-version:5-28` queries the package manager.
- [Omarchy's package repository](https://github.com/omacom/omarchy-pkgs/tree/69185c46704e025c279b2cd016d0543cf2c6d7de/pkgbuilds/linux-omarchy) at `69185c46704e` is a separate snapshot. I read the x86-64 kernel recipe and one scheduler patch. The exact kernel on a particular installation depends on its platform and updates.
- Linux source references use v7.3 at `c03c1a14507d` in `reference/linux`. Our Rust code is at `769aa7710642`, after M6 Part 1. The experiment used Alpine Linux in QEMU.

## 1. From an Arch package to a desktop

[Omarchy](https://github.com/omacom/omarchy/blob/v4.6.2/manual/01-welcome-to-omarchy.md) builds on Arch Linux. Hyprland manages windows and key bindings. Quickshell runs the desktop interface. Bash programs tie those pieces to system services and applications.

| Stage | What the code does | Where to read |
|---|---|---|
| Choose packages | Start with a common list. On ARM64, drop x86-only entries and add ARM64 and board-specific packages. Keep the first occurrence of each name. | `bin/omarchy-pkg-defaults:22-54` |
| Create an account | The `omarchy-settings` package supplies files under `/etc/skel`. User creation copies them into the home directory. The `omarchy` package supplies the running desktop and commands. First-time setup records which migrations the fresh account already includes. | `docs/file-layout.md:8-23`, `docs/file-layout.md:33-45`, `bin/omarchy-provision-user:114-139` |
| Prepare boot | New full-disk UEFI x86 installs default to systemd-boot. A machine trying a switch from Limine can need images for both loaders. Apple Silicon has its own boot package. | `docs/boot.md:3-7`, `bin/omarchy-boot-backend:29-48`, `install/omarchy-aarch64-apple.packages:1-11` |
| Start a session | Setup enables `greetd`. The login session starts Hyprland through the Universal Wayland Session Manager (`uwsm`). Hyprland's startup callback launches the desktop shell. | `install/login/greetd.sh:1-6`, `default/splash/login-session:1-10`, `default/hypr/autostart.lua:1-14` |
| Keep the desktop running | The launcher waits for Quickshell. A clean exit stops it. After a failure it checks that the compositor still responds and limits retries. The QML host shares plugin registries and services. | `bin/omarchy-launch-shell:27-46`, `bin/omarchy-launch-shell:102-130`, `shell/shell.qml:18-39` |

I ran the package selector with each explicit platform name. It returned **181** names for x86, **183** for generic ARM64, **190** for Apple Silicon, **189** for Qualcomm and **190** each for NVIDIA GB10 and N1x. These counts cover the default lists before dependency resolution. The ARM64 total is easy to check. Start with 181, remove `omarchy-boot-secure` and add three packages (`install/omarchy-x86_64-only.packages:1-3`, `install/omarchy-aarch64.packages:1-10`).

The CPU architecture alone cannot tell us how to boot a board. The platform detector reads NUL-separated device-tree strings and distinguishes Apple from Qualcomm. It also checks for EFI on Qualcomm hardware (`bin/omarchy-hw-platform:176-196`, `bin/omarchy-hw-platform:248-266`). An ARM64 QEMU test covers only part of what a real laptop needs.

## 2. Follow Super+Return

1. **Find the focused window.** Hyprland loads the application bindings. The callback passes the window's process ID (PID) to `omarchy-launch-terminal` when available. See `default/hypr/omarchy.lua:12-21`, `default/hypr/bindings/applications.lua:4` and `default/hypr/helpers.lua:212-226`.
2. **Choose a directory.** An explicit `--dir` wins. Otherwise [the helper](https://github.com/omacom/omarchy/blob/v4.6.2/bin/omarchy-cmd-terminal-cwd#L7-L55) handles the Folio file manager and Kitty's socket separately. For the ordinary terminal path it reads `/proc/<pid>/task/*/children` and chooses the largest child PID. See `bin/omarchy-launch-terminal:50-54` and `bin/omarchy-cmd-terminal-cwd:7-29`.
3. **Check that child.** It must lead its session, have a nonzero controlling terminal number and run an executable listed in `/etc/shells`. The helper resolves the child's `cwd` link. If it cannot establish a usable directory it prints `$HOME` (`bin/omarchy-cmd-terminal-cwd:31-55`).
4. **Launch the terminal.** The shipped preference names Foot. The launcher reads a simple desktop entry directly, passes the directory or changes into it, and runs the program through `setsid uwsm-app`. Complex entries go through `xdg-terminal-exec`. See `default/xdg-terminal-exec/hyprland-xdg-terminals.list:1-3`, `bin/omarchy-launch-terminal:64-77` and `bin/omarchy-launch-terminal:158-190`.

The highest PID is a guess about which child matters. A later helper can have a larger PID, and children can exit while the list is read. Linux documents the latter race in `fs/proc/array.c:748-779`. The launcher can fall back to home. A kernel operation that needs an exact child relationship, such as `wait4`, must use the process tree directly.

## 3. What the ARM64 experiment showed

On 2026-12-24 I booted Alpine Linux 7.3.9-0-virt on QEMU 11.1.3 (`virt`, one Cortex-A72, 512 MiB, initramfs only, networking off). I ran the unmodified [terminal test](https://github.com/omacom/omarchy/blob/v4.6.2/test/shell.d/terminal-cwd-test.sh) with Bash 5.3.9 and util-linux `script` 2.42.4. The guest used a small standalone `sleep` built for the test because it copies that executable under the name `folio`. A multicall binary selects its applet by name.

**All seven reported checks passed.** The test creates real processes and pseudoterminals (PTYs). It substitutes a focused-window query and records launcher arguments with stand-ins for `setsid`, `uwsm-app` and Foot. This tests directory selection and command construction. It leaves the graphical session and window creation untested. See `test/shell.d/terminal-cwd-test.sh:13-34`, `test/shell.d/terminal-cwd-test.sh:66-107` and `test/shell.d/terminal-cwd-test.sh:109-181`.

I then passed three different parent PIDs to the directory helper. Each parent stands in for a focused window. The first shell also acts as the parent of the second shell. These numbers come from one boot.

| Input PID | Child PID | Session ID | Terminal number | Child directory | Helper returned |
|---|---|---|---|---|---|
| 561 | 565 | 565 | 34816 | `/tmp/project dir` | `/tmp/project dir` |
| 565 | 567 | 565 | 34816 | `/tmp/Downloads` | `/root` |
| 562 | 563 | 563 | 0 | `/tmp/project dir` | `/root` |

Here `/root` was the guest's home directory. The first two shells shared a PTY. Only the first led the session. The third led a new session without a controlling terminal. **Neither condition alone identified a terminal shell.**

With `strace` 7.2 I saw the successful lookup open the parent's child list and the child's `stat`, resolve `cwd` and `exe` with `readlinkat`, then open `/etc/shells`. I covered the child list with an empty file inside the guest. The result changed to `/root`. Removing the cover restored `/tmp/project dir`. Repeating this with `/etc/shells` gave the same two results.

To repeat the upstream checks, use a disposable Linux environment with Bash 5, util-linux `script`, a standalone `sleep`, mounted procfs and devpts, and Bash listed in `/etc/shells`. Start from the project root. The first command fetches the ignored reference if needed.

```sh
[ -d reference/omarchy ] || git clone --depth 1 --branch v4.6.2 https://github.com/omacom/omarchy.git reference/omarchy
cd reference/omarchy
git describe --tags --exact-match
OMARCHY_PATH="$PWD" bin/omarchy-pkg-defaults aarch64 | wc -l
bash test/shell.d/terminal-cwd-test.sh
```

## 4. Which parts belong in our kernel?

| What the program needs | Linux v7.3 | Our Rust kernel |
|---|---|---|
| A session and a controlling terminal | `setsid` establishes a new session and clears the controlling terminal. `TIOCSCTTY` can then attach one. See `kernel/sys.c:1268-1301` and `drivers/tty/tty_jobctrl.c:365-412`. | PID 1 inherits three descriptors for the console (`kernel/src/init/main.rs:174-202`). Those descriptors alone say nothing about session ownership. [M6 Tasks 21–22](../superpowers/plans/2026-12-24-m6-busybox.md#task-21-sessions-and-process-groups) cover job control. |
| A terminal for each window | A PTY is a linked pair of terminals. Opening `/dev/ptmx` creates a pair and a devpts entry. A write puts bytes into the other end's input buffer. See `drivers/tty/pty.c:784-823` and `drivers/tty/pty.c:109-117`. | `NTty::receive` handles editing, echo and signal characters (`klib/src/drivers/tty/n_tty.rs:140-168`). At this revision nonempty console reads still return `-EIO` (`kernel/src/drivers/tty/tty_io.rs:17-21`). Wire up the serial console first. Later, a PTY could feed the same input logic. |
| Information about another process | The child list is optional (`fs/proc/Kconfig:111-120`). Fields 6 and 7 of `stat` expose the session ID and terminal number (`fs/proc/array.c:518-539`, `fs/proc/array.c:588-597`). See `fs/proc/base.c:222-234` and `fs/proc/base.c:3315-3317` for `cwd` and `exe`. | M6 plans `chdir` and `getcwd` for the calling process. Reading a different task's directory through `/proc` is separate work. [M6 decision 15](../superpowers/plans/2026-12-24-m6-busybox.md#decisions) leaves it for later. |

### A small test for M6

I checked the same distinction on Linux's serial console in a second QEMU run. A small program kept `/dev/console` open on fd 0 throughout.

1. PID 363 called `setsid()`. It became session leader and process group leader. Asking for the foreground group with `ioctl(0, TIOCGPGRP, &group)` failed with `ENOTTY` (25).
2. It attached the console with `ioctl(0, TIOCSCTTY, 0)`. The same query now returned group 363.
3. It forked. Child 364 saw session 363 and foreground group 363.

Linux checks the caller's controlling terminal in `drivers/tty/tty_jobctrl.c:466-479`. I recommend these three assertions for the planned `ttytest` in [Task 22](../superpowers/plans/2026-12-24-m6-busybox.md#task-22-the-controlling-terminal-and-ctrl-c). They need only the serial console. The Rust implementation still has to pass them.

## 5. What Omarchy changes in Linux

The [x86-64 package recipe](https://github.com/omacom/omarchy-pkgs/blob/69185c46704e025c279b2cd016d0543cf2c6d7de/pkgbuilds/linux-omarchy/PKGBUILD#L4-L53) starts from Linux 7.3.10 and includes the BORE CPU scheduler patch and ADIOS block I/O scheduler. Its [configuration](https://github.com/omacom/omarchy-pkgs/blob/69185c46704e025c279b2cd016d0543cf2c6d7de/pkgbuilds/linux-omarchy/config.x86_64#L279) enables BORE. It also enables the [optional child list](https://github.com/omacom/omarchy-pkgs/blob/69185c46704e025c279b2cd016d0543cf2c6d7de/pkgbuilds/linux-omarchy/config.x86_64#L11607) that the shortcut reads.

Linux's fair scheduler chooses the earliest virtual deadline among tasks owed CPU time (`kernel/sched/fair.c:1168-1187`). Our smaller EEVDF implementation scans a list and charges each task for runtime scaled by its weight (`klib/src/sched/fair.rs:161-192`). The [BORE patch](https://github.com/omacom/omarchy-pkgs/blob/69185c46704e025c279b2cd016d0543cf2c6d7de/pkgbuilds/linux-omarchy/0110-bore-7.0.6.patch#L392-L457) tracks how long a task runs in a burst. A growing penalty can change its effective weight. The aim is to keep short interactive tasks responsive while other tasks use the CPU heavily.

**Keep our current scheduler.** Our [two-thread test](../../kernel/src/kernel/sched/selftest.rs#L84-L106) checks that each spinner gets at least 40% of their combined CPU time. It cannot tell us how long a sleeping reader waits after a key arrives. Before trying BORE, measure time from making a reader runnable to its next execution, both idle and with two CPU-bound tasks. Report the median, 95th percentile and CPU shares. The ARM64 experiment above measured directory selection only.

## 6. Three ideas from the desktop code

- **Make configuration precedence explicit.** Hyprland loads defaults and then user overrides (`config/hypr/hyprland.lua:16-29`). Quickshell instead picks one complete valid user configuration or falls back to defaults (`shell/shell.qml:93-110`). A user editing one file needs to know which rule applies.
- **Check whether delayed work still matters.** `omarchy theme set` routes to `omarchy-theme-set` (`docs/cli-router.md:3-8`). It stages files, replaces the active directory, and records a generation identifier. Slower application updates check that identifier after taking their lock. This lets a queued update skip an obsolete color change (`bin/omarchy-theme-set:501-523`, `bin/omarchy-theme-set:601-628`).
- **Give failure a precise meaning.** The updater attempts a snapshot and updates system packages before running user migrations (`bin/omarchy-update:139-171`). A successful migration gets a marker. Exit 75 leaves the migration pending and pauses the queue. Other errors stop the run (`bin/omarchy-migrate:95-118`). The same care shows up in desktop messaging. If a request times out after it may have run, the caller avoids sending it twice (`bin/omarchy-shell:88-114`).
