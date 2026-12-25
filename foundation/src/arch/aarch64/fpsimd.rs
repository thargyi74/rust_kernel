// SPDX-License-Identifier: GPL-2.0-only
//! Saving and loading the FP/SIMD registers of a user program. The kernel
//! is built soft-float and never computes with them: these two routines are
//! its only code that names them, and `cargo xtask test` checks that. Linux
//! counterpart: `fpsimd_save_state` and `fpsimd_load_state`
//! (`arch/arm64/include/asm/fpsimd.h:144-154`).
//!
//! `head.rs` turns the registers on (`CPACR_EL1.FPEN`, Linux
//! `cpu_enable_fpsimd`, `arch/arm64/kernel/fpsimd.c:2097-2102`).

use core::arch::global_asm;
use core::mem::{offset_of, size_of};
use klib::arch::aarch64::fpsimd::FpState;

// The assembly stores `V0`-`V31` from offset 0 on, 16 bytes each.
const _: () = assert!(offset_of!(FpState, vregs) == 0);
const _: () = assert!(size_of::<FpState>() == 528);

global_asm!(
    ".text",
    // The soft-float target has no FP instructions, so the assembler needs
    // this to accept them.
    ".arch_extension fp",
    ".arch_extension simd",
    ".global fpsimd_save_state",
    "fpsimd_save_state:",
    "    stp     q0, q1, [x0, #16 * 0]",
    "    stp     q2, q3, [x0, #16 * 2]",
    "    stp     q4, q5, [x0, #16 * 4]",
    "    stp     q6, q7, [x0, #16 * 6]",
    "    stp     q8, q9, [x0, #16 * 8]",
    "    stp     q10, q11, [x0, #16 * 10]",
    "    stp     q12, q13, [x0, #16 * 12]",
    "    stp     q14, q15, [x0, #16 * 14]",
    "    stp     q16, q17, [x0, #16 * 16]",
    "    stp     q18, q19, [x0, #16 * 18]",
    "    stp     q20, q21, [x0, #16 * 20]",
    "    stp     q22, q23, [x0, #16 * 22]",
    "    stp     q24, q25, [x0, #16 * 24]",
    "    stp     q26, q27, [x0, #16 * 26]",
    "    stp     q28, q29, [x0, #16 * 28]",
    "    stp     q30, q31, [x0, #16 * 30]",
    "    mrs     x8, fpsr",
    "    mrs     x9, fpcr",
    "    str     w8, [x0, #{FPSR}]",
    "    str     w9, [x0, #{FPCR}]",
    "    ret",
    ".global fpsimd_load_state",
    "fpsimd_load_state:",
    "    ldp     q0, q1, [x0, #16 * 0]",
    "    ldp     q2, q3, [x0, #16 * 2]",
    "    ldp     q4, q5, [x0, #16 * 4]",
    "    ldp     q6, q7, [x0, #16 * 6]",
    "    ldp     q8, q9, [x0, #16 * 8]",
    "    ldp     q10, q11, [x0, #16 * 10]",
    "    ldp     q12, q13, [x0, #16 * 12]",
    "    ldp     q14, q15, [x0, #16 * 14]",
    "    ldp     q16, q17, [x0, #16 * 16]",
    "    ldp     q18, q19, [x0, #16 * 18]",
    "    ldp     q20, q21, [x0, #16 * 20]",
    "    ldp     q22, q23, [x0, #16 * 22]",
    "    ldp     q24, q25, [x0, #16 * 24]",
    "    ldp     q26, q27, [x0, #16 * 26]",
    "    ldp     q28, q29, [x0, #16 * 28]",
    "    ldp     q30, q31, [x0, #16 * 30]",
    "    ldr     w8, [x0, #{FPSR}]",
    "    ldr     w9, [x0, #{FPCR}]",
    "    msr     fpsr, x8",
    "    msr     fpcr, x9",
    "    ret",
    FPSR = const offset_of!(FpState, fpsr),
    FPCR = const offset_of!(FpState, fpcr),
);

unsafe extern "C" {
    /// Writes the live `V0`-`V31`, `FPSR` and `FPCR` to `state`.
    ///
    /// # Safety
    ///
    /// `state` is valid for writes and 16-byte aligned, and nothing else
    /// uses it during the call.
    pub(crate) fn fpsimd_save_state(state: *mut FpState);

    /// Loads `V0`-`V31`, `FPSR` and `FPCR` from `state`. The old values
    /// are lost. Kernel code keeps nothing in them.
    ///
    /// # Safety
    ///
    /// `state` is valid for reads and 16-byte aligned, and nothing writes
    /// it during the call.
    pub(crate) fn fpsimd_load_state(state: *const FpState);
}
