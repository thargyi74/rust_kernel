// SPDX-License-Identifier: GPL-2.0-only
//! The x87 and SSE registers of one task, as `FXSAVE` writes them. The kernel
//! never computes with them: it only saves, loads and copies them. Linux
//! counterpart: `struct fxregs_state`
//! (`arch/x86/include/asm/fpu/types.h`) and `fpstate_init_fxstate`
//! (`arch/x86/kernel/fpu/core.c:537-541`).

/// The 512 bytes of `FXSAVE64`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct FpState {
    pub bytes: [u8; 512],
}

/// Where the x87 control word is.
const FCW: usize = 0;
/// Where the SSE control and status register is.
const MXCSR: usize = 24;

impl FpState {
    /// What a program starts with after `exec`: all exceptions masked, and all
    /// else 0 (`core.c:539-540`).
    pub const INITIAL: FpState = {
        let mut bytes = [0; 512];
        let (fcw, mxcsr) = (0x37f_u16.to_le_bytes(), 0x1f80_u32.to_le_bytes());
        bytes[FCW] = fcw[0];
        bytes[FCW + 1] = fcw[1];
        bytes[MXCSR] = mxcsr[0];
        bytes[MXCSR + 1] = mxcsr[1];
        FpState { bytes }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state() {
        let s = FpState::INITIAL;
        assert_eq!((size_of::<FpState>(), align_of::<FpState>()), (512, 16));
        assert_eq!(s.bytes[..2], 0x37f_u16.to_le_bytes());
        assert_eq!(s.bytes[24..28], 0x1f80_u32.to_le_bytes());
        assert_eq!(s.bytes.iter().filter(|&&b| b != 0).count(), 4);
    }
}
