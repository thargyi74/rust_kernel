// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask <command>`: build, run and test rust_kernel from the Mac.
//! Linux counterpart: `scripts/` and the top-level `Makefile`.
#![forbid(unsafe_code)]

mod arch;
mod bootlog;
mod busybox;
mod cpio;
mod initramfs;
mod policy;
mod qemu;
mod scenarios;
mod script;
#[cfg(test)]
mod temp_dir;

use arch::{Arch, Boot};
use initramfs::Archive;
use qemu::Exit;
use scenarios::{Scenario, scenarios};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

/// The user programs in the boot archive (`user/src/bin`): `init`, then
/// the programs in the order `init` runs them, then `ttytest`, `vforksmp` and
/// `loadtest`, which run alone as PID 1.
const USER_PROGRAMS: [&str; 20] = ["init", "hello", "fault", "undef", "forktest", "spin", "fstest", "cat", "pipetest", "fptest", "memtest", "pie", "vforktest", "sigtest", "smptest", "timetest", "proctest", "ttytest", "vforksmp", "loadtest"];

/// The environment variable that tells the kernel crate where the boot
/// archive is (`kernel/src/usr/initramfs_data.rs`).
const INITRAMFS_VAR: &str = "RUST_KERNEL_INITRAMFS";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match command(args.first().map(String::as_str), &rest) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("xtask: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn command(name: Option<&str>, rest: &[&str]) -> Result<(), String> {
    if name == Some("fetch-busybox") {
        return match *rest {
            [] => busybox::fetch(None),
            ["--file", path] => busybox::fetch(Some(Path::new(path))),
            _ => Err(usage()),
        };
    }
    let (chosen, rest) = arch_arg(rest)?;
    let arch = chosen.unwrap_or(Arch::Aarch64);
    let (kvm, rest) = kvm_arg(rest)?;
    // The test machine is a PC, so it can run only x86-64 code by itself.
    if kvm && (arch != Arch::X86_64 || name == Some("build")) {
        return Err(usage());
    }
    match name {
        Some("build") => {
            let image = build_image(arch, &features_arg(&rest)?, Archive::Default)?;
            println!("{}", image.display());
            Ok(())
        }
        Some("run") => run_interactive(arch, run_args(&rest)?, kvm),
        Some("test") if rest.is_empty() => test(tested(chosen), kvm),
        Some("scenario") => scenario_args(arch, &rest).and_then(|(s, times)| run_scenario(arch, s, times, kvm)),
        Some("measure") => measure(arch, cpus_arg(&rest)?, kvm),
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "usage: cargo xtask build [--features <list>] | run [--el2] [--busybox] [--smp <1-8>] | fetch-busybox [--file <path>] | test | scenario <name> [--times <n>] | measure [--smp <1-8>]; all but fetch-busybox take --arch aarch64|x86_64; with x86_64, run, test, scenario and measure take --kvm"
        .to_string()
}

/// Takes `--arch <name>` out of the arguments, wherever it is. Returns the
/// architecture, if there is one, and all other arguments.
fn arch_arg<'a>(rest: &[&'a str]) -> Result<(Option<Arch>, Vec<&'a str>), String> {
    let (mut arch, mut others) = (None, Vec::new());
    let mut rest = rest.iter();
    while let Some(&arg) = rest.next() {
        if arg != "--arch" {
            others.push(arg);
            continue;
        }
        let named = rest.next().and_then(|name| Arch::from_name(name)).ok_or_else(usage)?;
        if arch.replace(named).is_some() {
            return Err(usage());
        }
    }
    Ok((arch, others))
}

/// Takes `--kvm` out of the arguments, wherever it is: QEMU lets the PC's own CPU
/// run the kernel. Returns whether it was there, and all other arguments.
fn kvm_arg(rest: Vec<&str>) -> Result<(bool, Vec<&str>), String> {
    let (found, others): (Vec<_>, Vec<_>) = rest.into_iter().partition(|&arg| arg == "--kvm");
    if found.len() > 1 { Err(usage()) } else { Ok((found.len() == 1, others)) }
}

/// What `test` tests: the architecture that was asked for, or all of them.
fn tested(chosen: Option<Arch>) -> Vec<Arch> {
    chosen.map_or_else(|| Arch::ALL.to_vec(), |arch| vec![arch])
}

/// Parses `--features a,b` into a list (empty when absent).
fn features_arg(rest: &[&str]) -> Result<Vec<String>, String> {
    match rest {
        [] => Ok(Vec::new()),
        ["--features", list] => Ok(list.split(',').map(str::to_string).collect()),
        _ => Err(usage()),
    }
}

/// What `cargo xtask run` boots.
#[derive(Debug, PartialEq, Eq)]
struct RunArgs {
    el2: bool,
    busybox: bool,
    cpus: u32,
}

/// Parses the options of `run`, in any order. Without `--smp` the machine has
/// 4 CPUs. The kernel uses 8 at most, and QEMU's GICv2 has no more.
fn run_args(rest: &[&str]) -> Result<RunArgs, String> {
    let mut run = RunArgs { el2: false, busybox: false, cpus: 4 };
    let mut rest = rest.iter();
    while let Some(&arg) = rest.next() {
        match arg {
            "--el2" => run.el2 = true,
            "--busybox" => run.busybox = true,
            "--smp" => run.cpus = cpus(rest.next())?,
            _ => return Err(usage()),
        }
    }
    Ok(run)
}

/// The number after `--smp`.
fn cpus(arg: Option<&&str>) -> Result<u32, String> {
    arg.and_then(|n| n.parse().ok()).filter(|n| (1..=8).contains(n)).ok_or_else(usage)
}

/// Parses the options of `measure`: 4 CPUs without `--smp`.
fn cpus_arg(rest: &[&str]) -> Result<u32, String> {
    match rest {
        [] => Ok(4),
        ["--smp", n] => cpus(Some(n)),
        _ => Err(usage()),
    }
}

/// Parses `<name> [--times <n>]`: which scenario of `arch` to boot, and how
/// often.
fn scenario_args(arch: Arch, rest: &[&str]) -> Result<(&'static Scenario, u32), String> {
    let (name, times) = match rest {
        [name] => (name, 1),
        [name, "--times", n] => (name, n.parse::<u32>().ok().filter(|&n| n > 0).ok_or_else(usage)?),
        _ => return Err(usage()),
    };
    let all = scenarios(arch);
    let known = || all.iter().map(|s| s.name).collect::<Vec<_>>().join(", ");
    let s = all.iter().find(|s| s.name == *name).ok_or_else(|| format!("no scenario {name}; there are: {}", known()))?;
    Ok((s, times))
}

/// The workspace root, so nested commands see `rust-toolchain.toml` and
/// relative paths no matter where `cargo xtask` was started.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A `cargo` command that runs in the workspace root.
fn cargo() -> Command {
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(root());
    cmd
}

/// The same for the kernel crates of `arch`, with the flags that they need.
fn kernel_cargo(arch: Arch) -> Command {
    let mut cmd = cargo();
    if !arch.rustflags().is_empty() {
        let target = arch.target().to_uppercase().replace('-', "_");
        cmd.env(format!("CARGO_TARGET_{target}_RUSTFLAGS"), arch.rustflags().join(" "));
    }
    cmd
}

/// Runs `cmd` with output shown live; any non-zero exit is an error.
fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("{what}: cannot start: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what}: failed ({status})"))
    }
}

/// Runs `cmd` and returns its stdout; any non-zero exit is an error.
fn capture(mut cmd: Command, what: &str) -> Result<String, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("{what}: cannot start: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{what}: failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// An LLVM tool (`llvm-objcopy`, `llvm-objdump`) from the toolchain's
/// `llvm-tools` component: `<sysroot>/lib/rustlib/<host triple>/bin/<name>`.
fn llvm_tool(name: &str) -> Result<PathBuf, String> {
    let mut sysroot = Command::new("rustc");
    sysroot.current_dir(root()).args(["--print", "sysroot"]);
    let sysroot = capture(sysroot, "rustc --print sysroot")?;
    let mut version = Command::new("rustc");
    version.current_dir(root()).arg("-vV");
    let version = capture(version, "rustc -vV")?;
    let host = version
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .ok_or("rustc -vV printed no host line")?;
    let tool = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin")
        .join(name);
    if tool.exists() {
        Ok(tool)
    } else {
        Err(format!(
            "{} not found (rustup component add llvm-tools)",
            tool.display()
        ))
    }
}

/// The user programs that exist for `arch`. Those for x86-64 come with M8 Part 4.
fn user_programs(arch: Arch) -> &'static [&'static str] {
    match arch {
        Arch::Aarch64 => &USER_PROGRAMS,
        Arch::X86_64 => &[],
    }
}

/// Builds the user programs and writes the boot archive with them in it.
/// Returns the archive's path (Linux builds `usr/initramfs_data.cpio` the
/// same way, before the kernel that embeds it).
fn build_initramfs(arch: Arch, archive: Archive) -> Result<PathBuf, String> {
    let (name, busybox) = match archive {
        Archive::Default => ("initramfs.cpio", None),
        Archive::Busybox => ("initramfs-busybox.cpio", Some(busybox::load()?)),
    };
    let programs = user_programs(arch);
    if !programs.is_empty() {
        let mut build = cargo();
        build.args(["build", "-p", "user", "--bins", "--target", arch.target()]);
        run(build, "cargo build -p user")?;
    }

    let out_dir = target_dir()?.join(arch.target()).join("debug");
    // Without user programs nothing may have been built there yet.
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("cannot make {}: {e}", out_dir.display()))?;
    let path = out_dir.join(name);
    initramfs::write_if_changed(&path, &initramfs::archive(&out_dir, programs, busybox.as_deref())?)?;
    Ok(path)
}

/// Builds the boot archive, then the `vmlinux` ELF for the kernel target
/// with the archive embedded. Returns the path of what QEMU boots: for ARM64 the
/// raw `Image` made from it, for x86-64 the ELF file itself, because QEMU finds
/// the entry in its PVH note.
fn build_image(arch: Arch, features: &[String], archive: Archive) -> Result<PathBuf, String> {
    let initramfs = build_initramfs(arch, archive)?;
    let mut build = kernel_cargo(arch);
    build.env(INITRAMFS_VAR, &initramfs);
    build.args(["build", "-p", "vmlinux", "--target", arch.target()]);
    if !features.is_empty() {
        build.args(["--features", &features.join(",")]);
    }
    run(build, "cargo build -p vmlinux")?;

    let out_dir = target_dir()?.join(arch.target()).join("debug");
    let vmlinux = out_dir.join("vmlinux");
    if arch == Arch::X86_64 {
        return Ok(vmlinux);
    }
    let image = out_dir.join("Image");
    let mut objcopy = Command::new(llvm_tool("llvm-objcopy")?);
    objcopy
        .arg("-O")
        .arg("binary")
        .arg(vmlinux)
        .arg(&image);
    run(objcopy, "llvm-objcopy")?;
    Ok(image)
}

/// Cargo's build directory. It honours `CARGO_TARGET_DIR` and
/// `build.target-dir`, so it is asked from `cargo metadata` instead of assumed
/// to be `./target` (otherwise a stale kernel could be booted).
fn target_dir() -> Result<PathBuf, String> {
    let mut meta = cargo();
    meta.args(["metadata", "--no-deps", "--format-version", "1"]);
    let json = capture(meta, "cargo metadata")?;
    json_string_field(&json, "target_directory")
        .map(PathBuf::from)
        .ok_or_else(|| "cargo metadata printed no target_directory".to_string())
}

/// The value of the first `"key":"value"` string field in `json`, with `\"`
/// and `\\` escapes undone. Enough for `cargo metadata` without a JSON crate.
fn json_string_field(json: &str, key: &str) -> Option<String> {
    let start = json.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let mut value = String::new();
    let mut chars = json[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(value),
            '\\' => value.push(chars.next()?),
            c => value.push(c),
        }
    }
    None
}

/// The date (UTC) at which the machine of every scenario starts, so that a test
/// knows what the kernel must print. `timetest` has it as `START`.
const RTC_BASE: &str = "2026-01-02T03:04:05";

/// QEMU for `boot`, started in the workspace root.
fn qemu(arch: Arch, boot: &Boot<'_>) -> Command {
    let mut cmd = arch.qemu(boot);
    cmd.current_dir(root());
    cmd
}

/// Boots the kernel in this terminal. With `busybox` its shell is PID 1, so
/// end it with `poweroff -f`: if PID 1 exits, the kernel panics.
fn run_interactive(arch: Arch, args: RunArgs, kvm: bool) -> Result<(), String> {
    let (archive, cmdline) =
        if args.busybox { (Archive::Busybox, "rdinit=/bin/sh") } else { (Archive::Default, "") };
    if args.el2 && arch != Arch::Aarch64 {
        return Err(usage());
    }
    if args.busybox && arch != Arch::Aarch64 {
        return Err(format!("there is no busybox for {} yet (M8 plan, Part 4)", arch.name()));
    }
    let image = build_image(arch, &[], archive)?;
    let machine = if args.el2 { "virt,virtualization=on" } else { arch.machine() };
    let boot = Boot { image: &image, machine, cpu: None, cpus: args.cpus, cmdline, rtc: None, kvm, log_resets: false };
    println!("xtask: starting QEMU (quit with Ctrl-A then X)");
    run(qemu(arch, &boot), "QEMU")
}

/// The rules about instructions (see `policy`): in the default kernel, atomic
/// read-modify-write only in `policy::ALLOWED_RMW`, no `dc zva`, exception
/// returns that mask DAIF first, and FP/SIMD registers only in
/// `policy::FP_FUNCTIONS`. They are about ARM64's instructions.
fn check_instructions(arch: Arch) -> Result<(), String> {
    build_image(arch, &[], Archive::Default)?;
    let vmlinux = target_dir()?.join(arch.target()).join("debug").join("vmlinux");
    let mut objdump = Command::new(llvm_tool("llvm-objdump")?);
    objdump.args(["-d", "--no-show-raw-insn", "-C"]).arg(&vmlinux);
    let disasm = capture(objdump, "llvm-objdump")?;
    let rmw: Vec<String> = policy::functions_using(&disasm, policy::Forbidden::Rmw)
        .into_iter()
        .filter(|f| !policy::rmw_allowed(f))
        .collect();
    if !rmw.is_empty() {
        return Err(format!(
            "atomic read-modify-write outside policy::ALLOWED_RMW (breaks with the MMU off): {rmw:?}"
        ));
    }
    let zva = policy::functions_using(&disasm, policy::Forbidden::DcZva);
    if !zva.is_empty() {
        return Err(format!("`dc zva` (faults with the MMU off) in: {zva:?}"));
    }
    println!("xtask: policy: read-modify-write only where it is allowed, no dc zva");
    for symbol in policy::EXCEPTION_RETURNS {
        match policy::first_instruction(&disasm, symbol) {
            Some((m, o)) if policy::masks_daif(m, o) => {}
            Some((m, o)) => {
                return Err(format!("{symbol} must mask DAIF first (msr daifset, #0xf), but starts with `{m} {o}`"));
            }
            None => return Err(format!("{symbol} not found in the kernel's disassembly")),
        }
    }
    println!("xtask: policy: exception returns mask DAIF first");
    // Equal, not only a subset: if the two were not found, the check would
    // not see FP instructions at all.
    let fp = policy::functions_using(&disasm, policy::Forbidden::Fp);
    if !fp.iter().map(String::as_str).eq(policy::FP_FUNCTIONS.iter().copied()) {
        return Err(format!("FP/SIMD registers must be used in {:?} only, but are used in {fp:?}", policy::FP_FUNCTIONS));
    }
    println!("xtask: policy: FP/SIMD registers only in the save and load code");
    Ok(())
}

/// The user files that may use `unsafe`, relative to the root.
const USER_UNSAFE_FILES: &[&str] = &["user/src/sys.rs", "user/src/sys/aarch64.rs", "user/src/sys/x86_64.rs"];

/// Every `.rs` file under `dir`, as (path relative to the root with `/`
/// separators, text), sorted by path.
fn rust_files(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("cannot read {}: {e}", d.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("cannot read {}: {e}", d.display()))?.path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                let rel = path.strip_prefix(root()).unwrap_or(&path);
                let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.push((rel.join("/"), text));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Builds the kernel for scenario `s` and boots it `times` times. The first
/// run that fails ends it: with several CPUs, one failure in many runs is a
/// failure.
fn run_scenario(arch: Arch, s: &Scenario, times: u32, kvm: bool) -> Result<(), String> {
    let features: Vec<String> = s.features.iter().map(|f| f.to_string()).collect();
    let image = build_image(arch, &features, s.archive)?;
    for run in 1..=times {
        boot_scenario(arch, s, &image, kvm).map_err(|e| format!("run {run} of {times}: {e}"))?;
    }
    println!("xtask: scenario {}: ok{}", s.name, if times == 1 { String::new() } else { format!(" ({times} times)") });
    Ok(())
}

/// What `measure` boots: the program, as the kernel's command line, and the
/// line that it prints when it has done its work.
const MEASURED: [(&str, &str); 2] =
    [("rdinit=/smptest -- measure", "smptest: measured OK"), ("rdinit=/loadtest", "loadtest: 8 lanes OK")];

/// How long one of them may take: with one CPU `loadtest` needs much longer.
const MEASURE_LIMIT: Duration = Duration::from_secs(1200);

/// Boots a kernel that takes times (`kernel/src/kernel/sched/measure.rs`), first
/// with single operations and then with `loadtest`, and prints their numbers. It
/// is no test: a slow machine gives other numbers, and no error.
fn measure(arch: Arch, cpus: u32, kvm: bool) -> Result<(), String> {
    let image = build_image(arch, &["measure".to_string()], Archive::Default)?;
    for (cmdline, done) in MEASURED {
        println!("xtask: measure: {cpus} CPUs, {cmdline}");
        let boot = Boot { image: &image, machine: arch.machine(), cpu: None, cpus, cmdline, rtc: None, kvm, log_resets: false };
        let out = qemu::run_with_timeout(qemu(arch, &boot), MEASURE_LIMIT)
            .map_err(|e| format!("measure: cannot start QEMU: {e}"))?;
        if out.exit != Exit::Exited(Some(0)) || !out.output.contains(done) {
            return Err(format!("measure: {:?}, and no {done:?}?\n--- log ---\n{}", out.exit, out.output));
        }
        let numbers = ["measure: ", "smptest: ", "loadtest: "];
        for line in out.output.lines().filter(|line| numbers.iter().any(|name| line.contains(name))) {
            println!("{line}");
        }
    }
    Ok(())
}

/// Boots `image` once and checks what it prints.
fn boot_scenario(arch: Arch, s: &Scenario, image: &Path, kvm: bool) -> Result<(), String> {
    let Scenario { machine, cpu, cpus, cmdline, .. } = *s;
    let log_resets = s.expect.must_not_contain.contains(&scenarios::TRIPLE_FAULT);
    let boot = Boot { image, machine, cpu, cpus, cmdline, rtc: Some(RTC_BASE), kvm, log_resets };
    let qemu = qemu(arch, &boot);
    let out = if s.script.is_empty() {
        qemu::run_with_timeout(qemu, s.timeout)
    } else {
        script::run_script(qemu, s.script, s.timeout)
    }
    .map_err(|e| format!("scenario {}: cannot start QEMU: {e}", s.name))?;
    if let Some(step) = out.stuck_at {
        return Err(format!(
            "scenario {}: QEMU ended with {:?} while step {} of {} waited for {:?}\n--- the last lines ---\n{}",
            s.name,
            out.exit,
            step + 1,
            s.script.len(),
            s.script[step].wait,
            script::last_lines(&out.output, 40)
        ));
    }
    if out.exit != Exit::Exited(Some(0)) {
        return Err(format!(
            "scenario {}: QEMU ended with {:?}, expected a clean power-off\n--- log ---\n{}",
            s.name, out.exit, out.output
        ));
    }
    bootlog::check(&out.output, &s.expect).map_err(|e| format!("scenario {}: {e}", s.name))?;
    if let Some(allowed) = s.allowed_unknown {
        let mut calls = scenarios::unknown_calls(&out.output);
        calls.retain(|call| !allowed.contains(&call.as_str()));
        if !calls.is_empty() {
            return Err(format!("scenario {}: system calls that the kernel does not have: {calls:?}", s.name));
        }
    }
    Ok(())
}

fn test(archs: Vec<Arch>, kvm: bool) -> Result<(), String> {
    // Without busybox a scenario cannot run. Say so now, not after minutes.
    if archs.contains(&Arch::Aarch64) {
        busybox::load()?;
    }

    // Plain `cargo test` at the root covers exactly the host crates listed in
    // default-members; it must keep working (Review Focus 5).
    let mut host = cargo();
    host.arg("test");
    run(host, "host tests (cargo test)")?;

    // No crates.io or git packages anywhere in the workspace. `cargo test`
    // above has just brought Cargo.lock up to date.
    let lock_path = root().join("Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path)
        .map_err(|e| format!("cannot read {}: {e}", lock_path.display()))?;
    let outside = policy::outside_packages(&lock);
    if !outside.is_empty() {
        return Err(format!("Cargo.lock has outside packages (not allowed): {outside:?}"));
    }
    println!("xtask: policy: no outside crates");

    // `unsafe` in the user crate only in its system-call files (M3 plan,
    // Decision 4).
    let user_files = rust_files(&root().join("user/src"))?;
    let outside = policy::unsafe_outside(&user_files, USER_UNSAFE_FILES);
    if !outside.is_empty() {
        return Err(format!("`unsafe` outside {USER_UNSAFE_FILES:?}: {outside:?}"));
    }
    println!("xtask: policy: unsafe only in {}", USER_UNSAFE_FILES.join(", "));

    for arch in archs {
        test_arch(arch, kvm)?;
    }
    println!("xtask: all checks passed");
    Ok(())
}

/// The checks of one architecture: lints, instructions, and every scenario.
fn test_arch(arch: Arch, kvm: bool) -> Result<(), String> {
    println!("xtask: testing {}", arch.name());

    // Lints for every kernel crate and the user programs, including
    // clippy::undocumented_unsafe_blocks. The kernel embeds the boot
    // archive, so it is built first.
    let initramfs = build_initramfs(arch, Archive::Default)?;
    let mut clippy = kernel_cargo(arch);
    clippy.env(INITRAMFS_VAR, &initramfs);
    clippy.args(["clippy", "-p", "vmlinux", "-p", "foundation", "-p", "kernel", "-p", "klib"]);
    if !user_programs(arch).is_empty() {
        clippy.args(["-p", "user"]);
    }
    clippy.args(["--target", arch.target(), "--", "-D", "warnings"]);
    run(clippy, "cargo clippy (kernel crates and user programs)")?;

    if arch == Arch::Aarch64 {
        check_instructions(arch)?;
    }

    for s in scenarios(arch) {
        run_scenario(arch, s, 1, kvm)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_target_directory_from_cargo_metadata() {
        let json = r#"{"packages":[],"target_directory":"/tmp/my target","version":1,"workspace_root":"/r"}"#;
        assert_eq!(json_string_field(json, "target_directory").as_deref(), Some("/tmp/my target"));
    }

    #[test]
    fn unescapes_quotes_and_backslashes() {
        let json = r#"{"target_directory":"/a\\b\"c"}"#;
        assert_eq!(json_string_field(json, "target_directory").as_deref(), Some("/a\\b\"c"));
    }

    #[test]
    fn run_options() {
        let default = RunArgs { el2: false, busybox: false, cpus: 4 };
        assert_eq!(run_args(&[]), Ok(default));
        let all = RunArgs { el2: true, busybox: true, cpus: 1 };
        assert_eq!(run_args(&["--smp", "1", "--busybox", "--el2"]), Ok(all));
        for wrong in [&["--smp"][..], &["--smp", "0"], &["--smp", "9"], &["--smp", "x"], &["--fast"]] {
            assert!(run_args(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn measure_options() {
        assert_eq!(cpus_arg(&[]), Ok(4));
        assert_eq!(cpus_arg(&["--smp", "2"]), Ok(2));
        for wrong in [&["2"][..], &["--smp"], &["--smp", "0"], &["--smp", "9"], &["--smp", "2", "2"]] {
            assert!(cpus_arg(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn scenario_options() {
        let parse = |rest: &[&str]| scenario_args(Arch::Aarch64, rest).map(|(s, times)| (s.name, times));
        assert_eq!(parse(&["smp"]), Ok(("smp", 1)));
        assert_eq!(parse(&["smp", "--times", "20"]), Ok(("smp", 20)));
        for wrong in [&["no-such"][..], &[], &["smp", "20"], &["smp", "--times"], &["smp", "--times", "0"]] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn arch_option() {
        assert_eq!(arch_arg(&["smp", "--arch", "x86_64", "--times", "2"]), Ok((Some(Arch::X86_64), vec!["smp", "--times", "2"])));
        assert_eq!(arch_arg(&["--arch", "aarch64"]), Ok((Some(Arch::Aarch64), vec![])));
        assert_eq!(arch_arg(&["smp"]), Ok((None, vec!["smp"])));
        for wrong in [&["--arch"][..], &["--arch", "arm"], &["--arch", "x86_64", "--arch", "x86_64"]] {
            assert!(arch_arg(wrong).is_err(), "{wrong:?}");
        }
        // Without the option `test` means all, and every other command ARM64.
        assert_eq!(tested(None), [Arch::Aarch64, Arch::X86_64]);
        assert_eq!(tested(Some(Arch::X86_64)), [Arch::X86_64]);
    }

    #[test]
    fn kvm_option() {
        assert_eq!(kvm_arg(vec!["panic", "--kvm", "--times", "2"]), Ok((true, vec!["panic", "--times", "2"])));
        assert_eq!(kvm_arg(vec!["panic"]), Ok((false, vec!["panic"])));
        assert!(kvm_arg(vec!["--kvm", "--kvm"]).is_err());
        // Not for ARM64, and not where nothing runs. Neither gets as far as a build.
        for (name, rest) in [("run", &["--kvm"][..]), ("build", &["--kvm", "--arch", "x86_64"])] {
            assert_eq!(command(Some(name), rest), Err(usage()));
        }
    }

    #[test]
    fn missing_field_is_none() {
        assert_eq!(json_string_field(r#"{"version":1}"#, "target_directory"), None);
    }
}
