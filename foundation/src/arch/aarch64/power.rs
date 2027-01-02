// SPDX-License-Identifier: GPL-2.0-only
//! How an ARM64 machine is turned off: PSCI firmware calls. Linux
//! counterpart: `psci_dt_init` and the conduit choice of
//! `get_set_conduit_method` (`drivers/firmware/psci/psci.c:287`).

use super::{halt, psci};
use crate::platform::Platform;
use core::fmt;
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// How PSCI calls reach the firmware (Linux: `enum arm_smccc_conduit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Conduit {
    Hvc,
    Smc,
}

/// Why [`init`] set no conduit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerError {
    /// The device tree has no `/psci` node.
    NoPsciNode,
    /// `/psci` has no `method` property.
    MissingMethod,
    /// `method` is neither `"hvc"` nor `"smc"`.
    InvalidMethod,
}

/// Messages as at psci.c:294 and :303, with pr_fmt "psci: " (:7).
impl fmt::Display for PowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PowerError::NoPsciNode => "psci: no /psci node, power off will halt",
            PowerError::MissingMethod => "psci: missing \"method\" property",
            PowerError::InvalidMethod => "psci: invalid \"method\" property",
        })
    }
}

const NO_CONDUIT: u8 = 0;
const HVC: u8 = 1;
const SMC: u8 = 2;

/// The conduit, as one of the constants above. Only plain loads and stores:
/// the panic path powers off with the MMU off.
static CONDUIT: AtomicU8 = AtomicU8::new(NO_CONDUIT);

/// Reads `/psci` `method` and remembers the conduit for [`power_off`].
pub(crate) fn init(platform: &Platform) -> Result<(), PowerError> {
    let psci = platform.fdt().find_node("/psci").ok_or(PowerError::NoPsciNode)?;
    psci.property("method").ok_or(PowerError::MissingMethod)?;
    let conduit = match psci.property_str("method") {
        Some("hvc") => Conduit::Hvc,
        Some("smc") => Conduit::Smc,
        _ => return Err(PowerError::InvalidMethod),
    };
    CONDUIT.store(if conduit == Conduit::Hvc { HVC } else { SMC }, Relaxed);
    Ok(())
}

/// The conduit that [`init`] found.
pub(crate) fn conduit() -> Option<Conduit> {
    match CONDUIT.load(Relaxed) {
        HVC => Some(Conduit::Hvc),
        SMC => Some(Conduit::Smc),
        _ => None,
    }
}

/// Powers the machine off. Never returns. With no conduit set, it halts the
/// CPU instead.
pub(crate) fn power_off() -> ! {
    match conduit() {
        Some(conduit) => psci::system_off(conduit),
        None => halt(),
    }
}
