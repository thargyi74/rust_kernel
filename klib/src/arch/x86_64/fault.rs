// SPDX-License-Identifier: GPL-2.0-only
//! What an exception's number and error code say. Linux counterpart:
//! `show_fault_oops` (`arch/x86/mm/fault.c:515-595`), `arch/x86/kernel/traps.c`
//! and `arch/x86/include/asm/trapnr.h`.

use core::fmt;

/// The vectors with a name in our code (`trapnr.h`).
pub const DEBUG: u8 = 1;
pub const NMI: u8 = 2;
pub const BREAKPOINT: u8 = 3;
pub const OVERFLOW: u8 = 4;
pub const DOUBLE_FAULT: u8 = 8;
pub const GENERAL_PROTECTION: u8 = 13;
pub const PAGE_FAULT: u8 = 14;
pub const MACHINE_CHECK: u8 = 18;

/// How many vectors belong to the CPU's exceptions.
pub const NR_EXCEPTIONS: usize = 32;

/// Whether the CPU pushes an error code for the exception `vector`
/// (`DECLARE_IDTENTRY_ERRORCODE`, `arch/x86/include/asm/idtentry.h`).
pub const fn has_error_code(vector: u8) -> bool {
    matches!(vector, 8 | 10..=14 | 17 | 21 | 29 | 30)
}

/// What Linux calls the exception `vector` in its messages (the strings in
/// `traps.c`; Linux has none for 7 and 18, those are ours).
pub fn vector_name(vector: u8) -> &'static str {
    match vector {
        0 => "divide error",
        1 => "debug",
        2 => "NMI",
        3 => "int3",
        4 => "overflow",
        5 => "bounds",
        6 => "invalid opcode",
        7 => "device not available",
        8 => "double fault",
        9 => "coprocessor segment overrun",
        10 => "invalid TSS",
        11 => "segment not present",
        12 => "stack segment",
        13 => "general protection fault",
        14 => "page fault",
        16 => "fpu exception",
        17 => "alignment check",
        18 => "machine check",
        19 => "simd exception",
        21 => "control protection",
        _ => "unknown exception",
    }
}

/// The error code of a page fault (`arch/x86/include/asm/trap_pf.h:21-25`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PfError(pub u64);

impl PfError {
    /// The page is mapped, and the access was not allowed.
    pub fn present(self) -> bool {
        self.0 & (1 << 0) != 0
    }

    pub fn write(self) -> bool {
        self.0 & (1 << 1) != 0
    }

    /// The access was made in user mode.
    pub fn user(self) -> bool {
        self.0 & (1 << 2) != 0
    }

    /// A table entry has a bit set that must be 0.
    pub fn reserved(self) -> bool {
        self.0 & (1 << 3) != 0
    }

    /// The CPU wanted to run code from there.
    pub fn fetch(self) -> bool {
        self.0 & (1 << 4) != 0
    }
}

/// Linux's two `#PF:` lines (`fault.c:549-560`). `from_user` says what the CPU
/// was running: a user program's own access and one that the CPU makes for
/// the kernel have different answers.
pub struct PfReport {
    pub error: PfError,
    pub from_user: bool,
}

impl fmt::Display for PfReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let e = self.error;
        let who = if e.user() { "user" } else { "supervisor" };
        let what = if e.fetch() {
            "instruction fetch"
        } else if e.write() {
            "write access"
        } else {
            "read access"
        };
        let mode = if self.from_user { "user" } else { "kernel" };
        let why = if !e.present() {
            "not-present page"
        } else if e.reserved() {
            "reserved bit violation"
        } else {
            "permissions violation"
        };
        write!(f, "#PF: {who} {what} in {mode} mode\n#PF: error_code(0x{:04x}) - {why}", e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(error: u64, from_user: bool) -> String {
        PfReport { error: PfError(error), from_user }.to_string()
    }

    #[test]
    fn page_fault_reports() {
        assert_eq!(
            report(0, false),
            "#PF: supervisor read access in kernel mode\n#PF: error_code(0x0000) - not-present page"
        );
        assert_eq!(
            report(0b111, true),
            "#PF: user write access in user mode\n#PF: error_code(0x0007) - permissions violation"
        );
        assert_eq!(
            report(0b1_0001, false),
            "#PF: supervisor instruction fetch in kernel mode\n#PF: error_code(0x0011) - permissions violation"
        );
        assert!(report(0b1001, false).ends_with("error_code(0x0009) - reserved bit violation"));
        assert!(!PfError(0).present() && PfError(8).reserved() && PfError(16).fetch());
    }

    #[test]
    fn names_and_error_codes() {
        assert_eq!(vector_name(GENERAL_PROTECTION), "general protection fault");
        assert_eq!(vector_name(BREAKPOINT), "int3");
        assert_eq!((vector_name(15), vector_name(200)), ("unknown exception", "unknown exception"));
        let with: Vec<u8> = (0..32).filter(|&v| has_error_code(v)).collect();
        assert_eq!(with, [8, 10, 11, 12, 13, 14, 17, 21, 29, 30]);
    }
}
