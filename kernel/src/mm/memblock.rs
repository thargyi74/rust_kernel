// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `mm/memblock.c`, filled the way `arm64_memblock_init`
//! (`arch/arm64/mm/init.c`) and `early_init_dt_scan_memory`
//! (`drivers/of/fdt.c`) do. The algorithm itself is `klib::mm::memblock`;
//! `foundation::mm::BootMemblock` fills it and seals it.

use foundation::mm::BootMemblock;
use foundation::platform::Platform;

/// Builds the memblock from what the platform knows, with the kernel image and
/// the boot data reserved before anything can be allocated.
pub fn memblock_init(platform: &Platform) -> BootMemblock {
    BootMemblock::new(platform).unwrap_or_else(|e| panic!("memblock: {:?} (no usable memory?)", e))
}
