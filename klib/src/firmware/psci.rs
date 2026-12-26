// SPDX-License-Identifier: GPL-2.0-only
//! PSCI's numbers: the call that starts a CPU, and the results. Linux
//! counterpart: `include/uapi/linux/psci.h`, `drivers/firmware/psci/psci.c`.

/// `CPU_ON` with 64-bit arguments (`PSCI_0_2_FN64_CPU_ON`): the CPU's
/// MPIDR, the entry address, and a value that it finds in `x0`.
pub const CPU_ON_64: u64 = 0xC400_0003;

/// Why the firmware refused (`PSCI_RET_*`, `include/uapi/linux/psci.h`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PsciCallError {
    NotSupported,
    InvalidParameters,
    Denied,
    AlreadyOn,
    OnPending,
    InternalFailure,
    NotPresent,
    Disabled,
    InvalidAddress,
    /// A value that the specification does not know.
    Unknown(i64),
}

/// What the firmware left in `x0`: 0 is success, a negative number an
/// error.
pub fn psci_result(x0: u64) -> Result<(), PsciCallError> {
    Err(match x0.cast_signed() {
        0 => return Ok(()),
        -1 => PsciCallError::NotSupported,
        -2 => PsciCallError::InvalidParameters,
        -3 => PsciCallError::Denied,
        -4 => PsciCallError::AlreadyOn,
        -5 => PsciCallError::OnPending,
        -6 => PsciCallError::InternalFailure,
        -7 => PsciCallError::NotPresent,
        -8 => PsciCallError::Disabled,
        -9 => PsciCallError::InvalidAddress,
        other => PsciCallError::Unknown(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psci_results() {
        assert_eq!(psci_result(0), Ok(()));
        assert_eq!(psci_result((-1i64).cast_unsigned()), Err(PsciCallError::NotSupported));
        assert_eq!(psci_result((-4i64).cast_unsigned()), Err(PsciCallError::AlreadyOn));
        assert_eq!(psci_result((-9i64).cast_unsigned()), Err(PsciCallError::InvalidAddress));
        assert_eq!(psci_result((-77i64).cast_unsigned()), Err(PsciCallError::Unknown(-77)));
        assert_eq!(psci_result(1), Err(PsciCallError::Unknown(1)), "no positive result is success");
    }
}
