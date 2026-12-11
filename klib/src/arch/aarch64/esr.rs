// SPDX-License-Identifier: GPL-2.0-only
//! The Exception Syndrome Register: field decoding, Linux's class and fault
//! tables, and the text of its fault reports. Linux counterpart:
//! `arch/arm64/include/asm/esr.h`, `esr_class_str` in
//! `arch/arm64/kernel/traps.c` and `fault_info` / `mem_abort_decode` in
//! `arch/arm64/mm/fault.c`.

use core::fmt;

use crate::mm::addr::PAGE_SIZE;
use crate::uapi::signal::{SIGBUS, SIGKILL, SIGSEGV};

// Exception classes, ESR bits 31:26 (`esr.h:13-71`).
pub const EC_UNKNOWN: u8 = 0x00;
pub const EC_FP_ASIMD: u8 = 0x07;
pub const EC_SVC64: u8 = 0x15;
pub const EC_SYS64: u8 = 0x18;
pub const EC_IABT_LOW: u8 = 0x20;
pub const EC_IABT_CUR: u8 = 0x21;
pub const EC_PC_ALIGN: u8 = 0x22;
pub const EC_DABT_LOW: u8 = 0x24;
pub const EC_DABT_CUR: u8 = 0x25;
pub const EC_SP_ALIGN: u8 = 0x26;
pub const EC_SERROR: u8 = 0x2f;
pub const EC_BRK64: u8 = 0x3c;

// Field positions (`esr.h:78-176`).
const IL: u64 = 1 << 25;
const ISS_MASK: u64 = (1 << 25) - 1;
const ISV: u64 = 1 << 24;
const WNR: u64 = 1 << 6;
/// Cache maintenance, bit 8 (`ESR_ELx_CM`).
const CM: u64 = 1 << 8;

/// The exception class, bits 31:26 (`ESR_ELx_EC`).
pub const fn ec(esr: u64) -> u8 {
    ((esr >> 26) & 0x3f) as u8
}

/// The fault status code of an abort, bits 5:0 (`ESR_ELx_FSC`).
pub const fn fsc(esr: u64) -> u8 {
    (esr & 0x3f) as u8
}

/// Whether an abort is a translation fault, at any level: nothing is
/// mapped there (`esr_fsc_is_translation_fault`, `esr.h:463`, with
/// `ESR_ELx_FSC_TYPE` and `ESR_ELx_FSC_FAULT`, `:116`, `:122`). We have no
/// LPA2, so Linux's level -1 code (0x2b) cannot occur.
pub const fn is_translation_fault(esr: u64) -> bool {
    (esr & 0x3c) == 0x04
}

/// Whether a data abort was a write: WnR set, and not a cache-maintenance
/// instruction, which reports WnR set (`is_write_abort`, `fault.c:583-586`).
pub const fn is_write_abort(esr: u64) -> bool {
    esr & WNR != 0 && esr & CM == 0
}

/// ISS2, bits 55:32 (`ESR_ELx_ISS2`, `esr.h:82-83`).
const fn iss2(esr: u64) -> u64 {
    (esr >> 32) & 0xff_ffff
}

const fn bit(value: u64, shift: u32) -> u64 {
    (value >> shift) & 1
}

/// `esr_class_str` (`arch/arm64/kernel/traps.c:832-878`): every gap is
/// "UNRECOGNIZED EC".
const CLASS_STR: [&str; 64] = {
    let mut t = ["UNRECOGNIZED EC"; 64];
    t[0x00] = "Unknown/Uncategorized";
    t[0x01] = "WFI/WFE";
    t[0x03] = "CP15 MCR/MRC";
    t[0x04] = "CP15 MCRR/MRRC";
    t[0x05] = "CP14 MCR/MRC";
    t[0x06] = "CP14 LDC/STC";
    t[0x07] = "ASIMD";
    t[0x08] = "CP10 MRC/VMRS";
    t[0x09] = "PAC";
    t[0x0c] = "CP14 MCRR/MRRC";
    t[0x0d] = "BTI";
    t[0x0e] = "PSTATE.IL";
    t[0x11] = "SVC (AArch32)";
    t[0x12] = "HVC (AArch32)";
    t[0x13] = "SMC (AArch32)";
    t[0x15] = "SVC (AArch64)";
    t[0x16] = "HVC (AArch64)";
    t[0x17] = "SMC (AArch64)";
    t[0x18] = "MSR/MRS (AArch64)";
    t[0x19] = "SVE";
    t[0x1a] = "ERET/ERETAA/ERETAB";
    t[0x1c] = "FPAC";
    t[0x1d] = "SME";
    t[0x1f] = "EL3 IMP DEF";
    t[0x20] = "IABT (lower EL)";
    t[0x21] = "IABT (current EL)";
    t[0x22] = "PC Alignment";
    t[0x24] = "DABT (lower EL)";
    t[0x25] = "DABT (current EL)";
    t[0x26] = "SP Alignment";
    t[0x27] = "MOPS";
    t[0x28] = "FP (AArch32)";
    t[0x2c] = "FP (AArch64)";
    t[0x2d] = "Guarded Control Stack";
    t[0x2f] = "SError";
    t[0x30] = "Breakpoint (lower EL)";
    t[0x31] = "Breakpoint (current EL)";
    t[0x32] = "Software Step (lower EL)";
    t[0x33] = "Software Step (current EL)";
    t[0x34] = "Watchpoint (lower EL)";
    t[0x35] = "Watchpoint (current EL)";
    t[0x38] = "BKPT (AArch32)";
    t[0x3a] = "Vector catch (AArch32)";
    t[0x3c] = "BRK (AArch64)";
    t
};

/// The name of the exception class (`esr_get_class_string`).
pub fn class_str(esr: u64) -> &'static str {
    CLASS_STR[ec(esr) as usize]
}

/// One row of Linux's `fault_info`, without the handler and the si_code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultInfo {
    pub signal: u8,
    pub name: &'static str,
}

const fn fi(signal: u8, name: &'static str) -> FaultInfo {
    FaultInfo { signal, name }
}

/// `fault_info[]` (`arch/arm64/mm/fault.c:917-982`), indexed by FSC.
const FAULT_INFO: [FaultInfo; 64] = [
    fi(SIGKILL, "ttbr address size fault"),
    fi(SIGKILL, "level 1 address size fault"),
    fi(SIGKILL, "level 2 address size fault"),
    fi(SIGKILL, "level 3 address size fault"),
    fi(SIGSEGV, "level 0 translation fault"),
    fi(SIGSEGV, "level 1 translation fault"),
    fi(SIGSEGV, "level 2 translation fault"),
    fi(SIGSEGV, "level 3 translation fault"),
    fi(SIGSEGV, "level 0 access flag fault"),
    fi(SIGSEGV, "level 1 access flag fault"),
    fi(SIGSEGV, "level 2 access flag fault"),
    fi(SIGSEGV, "level 3 access flag fault"),
    fi(SIGSEGV, "level 0 permission fault"),
    fi(SIGSEGV, "level 1 permission fault"),
    fi(SIGSEGV, "level 2 permission fault"),
    fi(SIGSEGV, "level 3 permission fault"),
    fi(SIGBUS, "synchronous external abort"),
    fi(SIGSEGV, "synchronous tag check fault"),
    fi(SIGKILL, "unknown 18"),
    fi(SIGKILL, "level -1 (translation table walk)"),
    fi(SIGKILL, "level 0 (translation table walk)"),
    fi(SIGKILL, "level 1 (translation table walk)"),
    fi(SIGKILL, "level 2 (translation table walk)"),
    fi(SIGKILL, "level 3 (translation table walk)"),
    fi(SIGBUS, "synchronous parity or ECC error"),
    fi(SIGKILL, "unknown 25"),
    fi(SIGKILL, "unknown 26"),
    fi(SIGKILL, "level -1 synchronous parity error (translation table walk)"),
    fi(SIGKILL, "level 0 synchronous parity error (translation table walk)"),
    fi(SIGKILL, "level 1 synchronous parity error (translation table walk)"),
    fi(SIGKILL, "level 2 synchronous parity error (translation table walk)"),
    fi(SIGKILL, "level 3 synchronous parity error (translation table walk)"),
    fi(SIGKILL, "unknown 32"),
    fi(SIGBUS, "alignment fault"),
    fi(SIGKILL, "unknown 34"),
    fi(SIGKILL, "unknown 35"),
    fi(SIGKILL, "unknown 36"),
    fi(SIGKILL, "unknown 37"),
    fi(SIGKILL, "unknown 38"),
    fi(SIGKILL, "unknown 39"),
    fi(SIGKILL, "unknown 40"),
    fi(SIGKILL, "level -1 address size fault"),
    fi(SIGKILL, "unknown 42"),
    fi(SIGSEGV, "level -1 translation fault"),
    fi(SIGKILL, "unknown 44"),
    fi(SIGKILL, "unknown 45"),
    fi(SIGKILL, "unknown 46"),
    fi(SIGKILL, "unknown 47"),
    fi(SIGKILL, "TLB conflict abort"),
    fi(SIGKILL, "Unsupported atomic hardware update fault"),
    fi(SIGKILL, "unknown 50"),
    fi(SIGKILL, "unknown 51"),
    fi(SIGKILL, "implementation fault (lockdown abort)"),
    fi(SIGBUS, "implementation fault (unsupported exclusive)"),
    fi(SIGKILL, "unknown 54"),
    fi(SIGKILL, "unknown 55"),
    fi(SIGKILL, "unknown 56"),
    fi(SIGKILL, "unknown 57"),
    fi(SIGKILL, "unknown 58"),
    fi(SIGKILL, "unknown 59"),
    fi(SIGKILL, "unknown 60"),
    fi(SIGKILL, "section domain fault"),
    fi(SIGKILL, "page domain fault"),
    fi(SIGKILL, "unknown 63"),
];
const _: () = assert!(FAULT_INFO.len() == 64);

/// The `fault_info` row for this ESR's FSC (`esr_to_fault_info`).
pub fn fault_info(esr: u64) -> FaultInfo {
    FAULT_INFO[fsc(esr) as usize]
}

/// A synchronous exception, sorted by class. The caller knows which vector
/// (EL0 or EL1) it came from, so aborts from either level decode the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exception {
    Svc { imm: u16 },
    DataAbort { far: u64, fsc: u8, write: bool },
    InstrAbort { far: u64, fsc: u8 },
    Breakpoint { imm: u16 },
    Undefined,
    Other { ec: u8 },
}

/// Sorts an exception by `ESR.EC`, as the `switch` statements of
/// `el1h_64_sync_handler` and `el0t_64_sync_handler` do
/// (`arch/arm64/kernel/entry-common.c`).
pub fn decode(esr: u64, far: u64) -> Exception {
    let imm = (esr & 0xffff) as u16;
    match ec(esr) {
        EC_SVC64 => Exception::Svc { imm },
        EC_DABT_LOW | EC_DABT_CUR => Exception::DataAbort { far, fsc: fsc(esr), write: esr & WNR != 0 },
        EC_IABT_LOW | EC_IABT_CUR => Exception::InstrAbort { far, fsc: fsc(esr) },
        EC_BRK64 => Exception::Breakpoint { imm },
        EC_UNKNOWN => Exception::Undefined,
        ec => Exception::Other { ec },
    }
}

/// What a kernel fault was, as `__do_kernel_fault` words it
/// (`arch/arm64/mm/fault.c:432-452`). A permission fault counts only for an
/// abort taken from EL1 (`is_el1_permission_fault`, `fault.c:283-290`).
pub fn kernel_fault_msg(esr: u64, far: u64) -> &'static str {
    let ec = ec(esr);
    let el1_abort = ec == EC_DABT_CUR || ec == EC_IABT_CUR;
    if el1_abort && matches!(fsc(esr), 0x0c..=0x0f) {
        if esr & WNR != 0 {
            "write to read-only memory"
        } else if ec == EC_IABT_CUR {
            "execute from non-executable memory"
        } else {
            "read from unreadable memory"
        }
    } else if far < PAGE_SIZE {
        "NULL pointer dereference"
    } else {
        "paging request"
    }
}

/// What Linux's `do_mem_abort` (`fault.c:984-1001`) makes of a kernel abort,
/// chosen by the `fault_info` row's handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelFault {
    /// `die_kernel_fault(msg, …)`: `Unable to handle kernel {msg} at virtual
    /// address …`, the ESR decode, then `die("Oops", …)`.
    Oops { msg: &'static str },
    /// `do_sea` → `arm64_notify_die(inf->name, …)` → `die(name, …)`
    /// (`fault.c:896`, `traps.c:302`): no "Unable to handle kernel" line.
    Die { name: &'static str },
}

/// Sorts a kernel abort by its `fault_info` handler:
/// - `do_sea` rows (FSC 0x10, 0x13–0x18, 0x1b–0x1f) die with the row's name;
/// - `do_bad` rows return 1, so `do_mem_abort` calls `die_kernel_fault` with
///   the row's name (`fault.c:993`);
/// - translation, access-flag, permission, tag-check and alignment rows reach
///   `__do_kernel_fault`, whose message is [`kernel_fault_msg`].
pub fn kernel_fault(esr: u64, far: u64) -> KernelFault {
    let name = fault_info(esr).name;
    match fsc(esr) {
        0x10 | 0x13..=0x18 | 0x1b..=0x1f => KernelFault::Die { name },
        0x04..=0x11 | 0x21 | 0x2b => KernelFault::Oops { msg: kernel_fault_msg(esr, far) },
        _ => KernelFault::Oops { msg: name },
    }
}

/// Linux's `mem_abort_decode` and, for a data abort, `data_abort_decode`
/// (`arch/arm64/mm/fault.c:65-118`): one line per `pr_alert`, joined with
/// `\n`, with no trailing newline.
pub struct MemAbortInfo(pub u64);

impl fmt::Display for MemAbortInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let esr = self.0;
        writeln!(f, "Mem abort info:")?;
        writeln!(f, "  ESR = 0x{esr:016x}")?;
        let il = if esr & IL != 0 { 32 } else { 16 };
        writeln!(f, "  EC = 0x{:02x}: {}, IL = {il} bits", ec(esr), class_str(esr))?;
        writeln!(f, "  SET = {}, FnV = {}", (esr >> 11) & 3, bit(esr, 10))?;
        writeln!(f, "  EA = {}, S1PTW = {}", bit(esr, 9), bit(esr, 7))?;
        write!(f, "  FSC = 0x{:02x}: {}", fsc(esr), fault_info(esr).name)?;

        let ec = ec(esr);
        if ec != EC_DABT_LOW && ec != EC_DABT_CUR {
            return Ok(());
        }
        let iss2 = iss2(esr);
        write!(f, "\nData abort info:")?;
        if esr & ISV != 0 {
            write!(f, "\n  Access size = {} byte(s)", 1u32 << ((esr >> 22) & 3))?;
            write!(f, "\n  SSE = {}, SRT = {}", bit(esr, 21), (esr >> 16) & 0x1f)?;
            write!(f, "\n  SF = {}, AR = {}", bit(esr, 15), bit(esr, 14))?;
            write!(f, "\n  Xs = {}", iss2 & 0x1f)?;
        } else {
            write!(f, "\n  ISV = 0, ISS = 0x{:08x}, ISS2 = 0x{iss2:08x}", esr & ISS_MASK)?;
        }
        write!(
            f,
            "\n  CM = {}, WnR = {}, TnD = {}, TagAccess = {}",
            bit(esr, 8),
            bit(esr, 6),
            bit(iss2, 10),
            bit(iss2, 9)
        )?;
        write!(f, "\n  GCS = {}, Overlay = {}, DirtyBit = {}", bit(iss2, 8), bit(iss2, 6), bit(iss2, 5))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uapi::signal::{SIGBUS, SIGKILL, SIGSEGV};

    #[test]
    fn translation_and_write_helpers() {
        let dabt = 0x9200_0000; // EC_DABT_LOW, IL
        assert!(is_translation_fault(dabt | 0x07)); // level 3 translation
        assert!(is_translation_fault(dabt | 0x04)); // level 0 translation
        assert!(!is_translation_fault(dabt | 0x0f)); // level 3 permission
        assert!(!is_translation_fault(dabt | 0x0b)); // level 3 access flag
        assert!(!is_write_abort(dabt | 0x07));
        assert!(is_write_abort(dabt | WNR | 0x0f));
        assert!(!is_write_abort(dabt | WNR | CM | 0x0f));
    }

    #[test]
    fn class_strings_match_linux() {
        assert_eq!(class_str(0x9600_0004), "DABT (current EL)");
        assert_eq!(class_str(0x5600_0000), "SVC (AArch64)");
        assert_eq!(class_str(0xf200_0123), "BRK (AArch64)");
        assert_eq!(class_str(0x0200_0000), "Unknown/Uncategorized");
        assert_eq!(class_str(0x3f << 26), "UNRECOGNIZED EC");
    }

    #[test]
    fn fault_info_matches_linux() {
        let f = |fsc: u64| fault_info(0x9200_0000 | fsc);
        assert_eq!(f(0x04), FaultInfo { signal: SIGSEGV, name: "level 0 translation fault" });
        assert_eq!(f(0x0f), FaultInfo { signal: SIGSEGV, name: "level 3 permission fault" });
        assert_eq!(f(0x10), FaultInfo { signal: SIGBUS, name: "synchronous external abort" });
        assert_eq!(f(0x21), FaultInfo { signal: SIGBUS, name: "alignment fault" });
        assert_eq!(f(0x3f), FaultInfo { signal: SIGKILL, name: "unknown 63" });
    }

    #[test]
    fn decode_sorts_the_classes() {
        assert_eq!(decode(0x5600_0000, 0), Exception::Svc { imm: 0 });
        assert_eq!(
            decode(0x9200_000f, 0x4008_0000),
            Exception::DataAbort { far: 0x4008_0000, fsc: 0x0f, write: false }
        );
        assert_eq!(decode(0x9600_0046, 0x8), Exception::DataAbort { far: 0x8, fsc: 0x06, write: true });
        assert_eq!(decode(0x8200_0007, 0x1234), Exception::InstrAbort { far: 0x1234, fsc: 0x07 });
        assert_eq!(decode(0xf200_0123, 0), Exception::Breakpoint { imm: 0x123 });
        assert_eq!(decode(0x0200_0000, 0), Exception::Undefined);
        assert_eq!(decode(0x1e00_0000, 0), Exception::Other { ec: EC_FP_ASIMD });
    }

    #[test]
    fn mem_abort_info_text_matches_linux() {
        assert_eq!(
            MemAbortInfo(0x9600_0004).to_string(),
            "Mem abort info:
  ESR = 0x0000000096000004
  EC = 0x25: DABT (current EL), IL = 32 bits
  SET = 0, FnV = 0
  EA = 0, S1PTW = 0
  FSC = 0x04: level 0 translation fault
Data abort info:
  ISV = 0, ISS = 0x00000004, ISS2 = 0x00000000
  CM = 0, WnR = 0, TnD = 0, TagAccess = 0
  GCS = 0, Overlay = 0, DirtyBit = 0"
        );
    }

    #[test]
    fn instruction_abort_has_no_data_abort_lines() {
        let text = MemAbortInfo(0x8600_000f).to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[5], "  FSC = 0x0f: level 3 permission fault");
    }

    #[test]
    fn isv_data_abort_prints_access_size() {
        let text = MemAbortInfo(0x9300_0047).to_string();
        assert!(text.contains("  Access size = 1 byte(s)"), "{text}");
        assert!(!text.contains("ISV = 0"), "{text}");
    }

    #[test]
    fn kernel_faults_follow_do_mem_abort() {
        // `do_sea`: `die(inf->name)`, with no "Unable to handle kernel" line.
        assert_eq!(kernel_fault(0x9600_0010, 0x1_0000_0000), KernelFault::Die { name: "synchronous external abort" });
        assert_eq!(kernel_fault(0x9600_0015, 0), KernelFault::Die { name: "level 1 (translation table walk)" });
        // `do_bad`: `die_kernel_fault(inf->name)`.
        assert_eq!(kernel_fault(0x9600_0000, 0x1000), KernelFault::Oops { msg: "ttbr address size fault" });
        assert_eq!(kernel_fault(0x9600_0030, 0x1000), KernelFault::Oops { msg: "TLB conflict abort" });
        // Translation, access flag, permission and alignment faults reach
        // `__do_kernel_fault`.
        assert_eq!(kernel_fault(0x9600_0004, 0xffff_ff00_0000_0000), KernelFault::Oops { msg: "paging request" });
        assert_eq!(kernel_fault(0x9600_0021, 0x8), KernelFault::Oops { msg: "NULL pointer dereference" });
        assert_eq!(kernel_fault(0x8600_000f, 0x8), KernelFault::Oops { msg: "execute from non-executable memory" });
    }

    #[test]
    fn kernel_fault_messages_match_linux() {
        assert_eq!(kernel_fault_msg(0x9600_0004, 0xffff_ff00_0000_0000), "paging request");
        assert_eq!(kernel_fault_msg(0x9600_0006, 0x8), "NULL pointer dereference");
        assert_eq!(kernel_fault_msg(0x9600_004f, 0x8), "write to read-only memory");
        assert_eq!(kernel_fault_msg(0x8600_000f, 0x8), "execute from non-executable memory");
        assert_eq!(kernel_fault_msg(0x9600_000f, 0x4008_0000), "read from unreadable memory");
    }
}
