// SPDX-License-Identifier: GPL-2.0-only
//! The FP/SIMD registers of one task. The kernel never computes with
//! them: it only saves, loads and copies them. Linux counterpart: `struct
//! user_fpsimd_state` in `arch/arm64/include/uapi/asm/ptrace.h` and
//! `arch/arm64/kernel/fpsimd.c`.

/// `V0`–`V31`, `FPSR` and `FPCR`, in the layout that the save and load code
/// uses.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct FpState {
    pub vregs: [u128; 32],
    pub fpsr: u32,
    pub fpcr: u32,
    pad: [u32; 2],
}

impl FpState {
    /// What a program starts with after `exec`: all zero.
    pub const INITIAL: FpState = FpState { vregs: [0; 32], fpsr: 0, fpcr: 0, pad: [0; 2] };
}
