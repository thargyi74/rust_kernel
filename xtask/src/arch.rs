// SPDX-License-Identifier: GPL-2.0-only
//! What differs between the machines that `cargo xtask` builds for and boots.
//! Linux counterpart: `ARCH=` and `arch/<arch>/Makefile`.

use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    Aarch64,
    X86_64,
}

/// One machine to boot.
pub struct Boot<'a> {
    /// The file that QEMU loads.
    pub image: &'a Path,
    /// QEMU's `-machine`.
    pub machine: &'a str,
    /// QEMU's `-cpu`, if it is not the usual one.
    pub cpu: Option<&'a str>,
    pub cpus: u32,
    /// The kernel's boot command line; none if empty.
    pub cmdline: &'a str,
    /// Where the machine's clock starts; `None` is the real time.
    pub rtc: Option<&'a str>,
    /// Whether the guest runs on the PC's own CPU (x86-64 only).
    pub kvm: bool,
    /// Whether QEMU writes to stderr when the CPU resets, and why. With `kvm` it
    /// cannot tell.
    pub log_resets: bool,
}

impl Arch {
    pub const ALL: [Arch; 2] = [Arch::Aarch64, Arch::X86_64];

    /// The name in `--arch`, and in Linux's `uname`.
    pub fn name(self) -> &'static str {
        match self {
            Arch::Aarch64 => "aarch64",
            Arch::X86_64 => "x86_64",
        }
    }

    pub fn from_name(name: &str) -> Option<Arch> {
        Arch::ALL.into_iter().find(|arch| arch.name() == name)
    }

    /// Bare-metal target for the kernel crates and the user programs (see
    /// rust-toolchain.toml).
    pub fn target(self) -> &'static str {
        match self {
            Arch::Aarch64 => "aarch64-unknown-none-softfloat",
            Arch::X86_64 => "x86_64-unknown-none",
        }
    }

    /// What `rustc` needs besides the target to build the kernel.
    pub fn rustflags(self) -> &'static [&'static str] {
        match self {
            Arch::Aarch64 => &[],
            Arch::X86_64 => &["-Crelocation-model=static", "-Ccode-model=kernel"],
        }
    }

    /// QEMU's usual `-machine`.
    pub fn machine(self) -> &'static str {
        match self {
            Arch::Aarch64 => "virt",
            Arch::X86_64 => "q35",
        }
    }

    fn qemu_program(self) -> &'static str {
        match self {
            Arch::Aarch64 => "qemu-system-aarch64",
            Arch::X86_64 => "qemu-system-x86_64",
        }
    }

    /// QEMU's usual `-cpu`.
    fn cpu(self) -> &'static str {
        match self {
            Arch::Aarch64 => "cortex-a72",
            Arch::X86_64 => "max",
        }
    }

    /// The QEMU command line from the plans' Global Constraints.
    pub fn qemu(self, boot: &Boot<'_>) -> Command {
        let mut cmd = Command::new(self.qemu_program());
        cmd.args(["-machine", boot.machine])
            .args(["-cpu", boot.cpu.unwrap_or(self.cpu()), "-m", "512M", "-smp", &boot.cpus.to_string()])
            .args(["-nographic", "-no-reboot", "-accel", if boot.kvm { "kvm" } else { "tcg" }])
            .arg("-kernel")
            .arg(boot.image);
        if !boot.cmdline.is_empty() {
            cmd.args(["-append", boot.cmdline]);
        }
        if boot.log_resets {
            cmd.args(["-d", "cpu_reset"]);
        }
        if let Some(date) = boot.rtc {
            cmd.arg("-rtc").arg(format!("base={date}"));
        }
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(cmd: &Command) -> String {
        let args = cmd.get_args().map(|a| a.to_str().unwrap());
        [cmd.get_program().to_str().unwrap()].into_iter().chain(args).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn qemu_command_lines() {
        let image = Path::new("/t/Image");
        let boot = Boot { image, machine: "virt", cpu: None, cpus: 4, cmdline: "", rtc: None, kvm: false, log_resets: false };
        assert_eq!(
            words(&Arch::Aarch64.qemu(&boot)),
            "qemu-system-aarch64 -machine virt -cpu cortex-a72 -m 512M -smp 4 -nographic -no-reboot -accel tcg \
             -kernel /t/Image"
        );
        let boot = Boot {
            image,
            machine: "q35",
            cpu: Some("qemu64"),
            cpus: 1,
            cmdline: "a b",
            rtc: Some("2026-01-02"),
            kvm: true,
            log_resets: true,
        };
        assert_eq!(
            words(&Arch::X86_64.qemu(&boot)),
            "qemu-system-x86_64 -machine q35 -cpu qemu64 -m 512M -smp 1 -nographic -no-reboot -accel kvm \
             -kernel /t/Image -append a b -d cpu_reset -rtc base=2026-01-02"
        );
    }
}
