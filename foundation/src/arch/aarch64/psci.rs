// SPDX-License-Identifier: GPL-2.0-only
//! PSCI firmware calls. Linux counterpart: `drivers/firmware/psci/psci.c`
//! (`psci_sys_poweroff`, `psci_0_2_cpu_on` at `:230`); function IDs from
//! `include/uapi/linux/psci.h`.

use crate::power::Conduit;
use core::arch::asm;
use klib::firmware::psci::{CPU_ON_64, PsciCallError, psci_result};

/// `PSCI_0_2_FN_SYSTEM_OFF` = `PSCI_0_2_FN_BASE` (0x8400_0000) + 8.
const PSCI_0_2_FN_SYSTEM_OFF: u64 = 0x8400_0008;

/// Asks the firmware to power the machine off, through the conduit the
/// device tree named. In QEMU this ends the process with exit status 0.
pub(crate) fn system_off(conduit: Conduit) -> ! {
    // SAFETY: SYSTEM_OFF takes no arguments besides the function ID in x0 and
    // accesses no kernel memory. x0–x17 may be clobbered (SMCCC), declared by
    // clobber_abi("C"). The device tree said this conduit reaches PSCI.
    unsafe {
        match conduit {
            Conduit::Hvc => {
                asm!("hvc #0", inout("x0") PSCI_0_2_FN_SYSTEM_OFF => _, clobber_abi("C"), options(nostack))
            }
            Conduit::Smc => {
                asm!("smc #0", inout("x0") PSCI_0_2_FN_SYSTEM_OFF => _, clobber_abi("C"), options(nostack))
            }
        }
    }
    // Only reached if the firmware refused; a test then times out and fails.
    super::halt()
}

/// Asks the firmware to start the CPU `hwid`: at EL1, with the MMU off, at
/// the physical address `entry`, with `context` in its `x0`. Returns before
/// the CPU has arrived there.
///
/// # Safety
///
/// `entry` must be code for a CPU in that state, and all the memory that it
/// uses must be ready and stay so.
pub(super) unsafe fn cpu_on(conduit: Conduit, hwid: u64, entry: u64, context: u64) -> Result<(), PsciCallError> {
    let x0: u64;
    // SAFETY: CPU_ON itself accesses no kernel memory, and the caller
    // vouches for what the new CPU does. x0-x17 may be clobbered (SMCCC),
    // declared by clobber_abi("C"). The device tree said this conduit
    // reaches PSCI. Without `nomem`, the compiler finishes all writes first.
    unsafe {
        match conduit {
            Conduit::Hvc => {
                asm!("hvc #0", inout("x0") CPU_ON_64 => x0, in("x1") hwid, in("x2") entry, in("x3") context, clobber_abi("C"), options(nostack))
            }
            Conduit::Smc => {
                asm!("smc #0", inout("x0") CPU_ON_64 => x0, in("x1") hwid, in("x2") entry, in("x3") context, clobber_abi("C"), options(nostack))
            }
        }
    }
    psci_result(x0)
}
