// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `drivers/firmware/psci/psci.c` (`psci_dt_init` and
//! `get_set_conduit_method`). The file is `firmware/psci.rs`, not
//! `psci/psci.rs`, because a module `psci::psci` trips clippy's
//! `module_inception`.

use crate::pr_info;
use foundation::power;
use klib::fdt::Fdt;

/// Picks the PSCI conduit from the device tree, so that power-off works.
/// On failure, power-off halts the CPU instead; boot goes on.
pub fn psci_dt_init(fdt: &Fdt<'_>) {
    pr_info!("psci: probing for conduit method from DT.");
    if let Err(e) = power::init(fdt) {
        pr_info!("{}", e);
    }
}
