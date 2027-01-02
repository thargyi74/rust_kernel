// SPDX-License-Identifier: GPL-2.0-only
//! What an ARM64 machine is, from the device tree that the bootloader passed.
//! Linux counterpart: `setup_machine_fdt` (`arch/arm64/kernel/setup.c`),
//! `arm64_memblock_init` (`arch/arm64/mm/init.c`) and
//! `early_init_dt_scan_chosen` (`drivers/of/fdt.c`).

use super::boot::BootInfo;
use super::{hw_cpu_id, read_id_aa64mmfr1};
use core::fmt;
use core::ops::Range;
use klib::arch::aarch64::smp::possible_cpus;
use klib::cpumask::CpuList;
use klib::fdt::Fdt;
pub use klib::fdt::FdtError as PlatformError;
use klib::mm::addr::{PhysAddr, PhysRange};
use klib::mm::memblock::{Memblock, MemblockError};

/// The machine, as the bootloader's device tree describes it (Linux:
/// `initial_boot_params`, `drivers/of/fdt.c`).
///
/// Only [`probe`](Platform::probe) makes one, from a [`BootInfo`], which only
/// `foundation` can make. So it always describes the real machine.
/// `foundation` functions that turn device-tree values into raw device
/// accesses take this, not a plain [`Fdt`], because safe code can build an
/// `Fdt` from any bytes.
pub struct Platform {
    fdt: Fdt<'static>,
    /// The device tree, where the bootloader put it.
    bytes: &'static [u8],
    dtb_addr: usize,
    image: Range<usize>,
    current_el: u8,
}

/// Why this kernel cannot run on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// The kernel was entered at this exception level. Linux drops from EL2
    /// to EL1 in `init_kernel_el` (head.S); we do not yet.
    ExceptionLevel(u8),
    /// The device tree lies inside the kernel image.
    DeviceTreeInImage { dtb: usize, image: Range<usize> },
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsupported::ExceptionLevel(el) => write!(f, "rust_kernel requires EL1, booted at EL{el}"),
            Unsupported::DeviceTreeInImage { dtb, image } => {
                write!(f, "device tree at {:#x} overlaps kernel image {:#x}..{:#x}", dtb, image.start, image.end)
            }
        }
    }
}

impl Platform {
    /// Checks the device tree the bootloader passed.
    pub fn probe(boot: &BootInfo) -> Result<Platform, PlatformError> {
        Ok(Platform {
            fdt: Fdt::new(boot.dtb)?,
            bytes: boot.dtb,
            dtb_addr: boot.dtb_addr,
            image: boot.image.clone(),
            current_el: boot.current_el,
        })
    }

    /// The device tree, for the drivers of this architecture.
    pub(super) fn fdt(&self) -> &Fdt<'static> {
        &self.fdt
    }

    /// Hands the architecture's first boot lines to `out`.
    pub fn describe(&self, out: &mut dyn FnMut(fmt::Arguments<'_>)) {
        out(format_args!("rust_kernel: CurrentEL = EL{}", self.current_el));
        let header = self.fdt.header();
        out(format_args!(
            "rust_kernel: dtb at {:#x}, totalsize {} bytes, version {}",
            self.dtb_addr, header.totalsize, header.version
        ));
        // `power::init` comes next. The message as at psci.c:291.
        out(format_args!("psci: probing for conduit method from DT."));
    }

    /// Hands the line about the CPU's features to `out`: ARMv8.1's PAN and
    /// hardware dirty flags. Our cortex-a72 has neither (M4 study note, "Facts
    /// about our machine").
    pub fn describe_cpu(&self, out: &mut dyn FnMut(fmt::Arguments<'_>)) {
        let mmfr1 = read_id_aa64mmfr1();
        out(format_args!(
            "rust_kernel: ID_AA64MMFR1_EL1: PAN={} HAFDBS={}",
            (mmfr1 >> 20) & 0xf,
            mmfr1 & 0xf
        ));
    }

    /// Whether this kernel can run here: at EL1, and with the device tree
    /// outside the kernel image. Zeroing .bss or growing the stack would
    /// corrupt one that lies inside. An empty tree still has its address
    /// checked.
    pub fn check(&self) -> Result<(), Unsupported> {
        if self.current_el != 1 {
            return Err(Unsupported::ExceptionLevel(self.current_el));
        }
        let dtb: Range<usize> = self.dtb_addr..self.dtb_addr.saturating_add(self.bytes.len().max(1));
        if dtb.start < self.image.end && self.image.start < dtb.end {
            return Err(Unsupported::DeviceTreeInImage { dtb: self.dtb_addr, image: self.image.clone() });
        }
        Ok(())
    }

    /// The boot command line (`/chosen`, `bootargs`, as
    /// `early_init_dt_scan_chosen` reads it), without the 0 at its end. None is
    /// an empty one.
    pub fn command_line(&self) -> &[u8] {
        let bootargs = self.fdt.find_node("/chosen").and_then(|node| node.property("bootargs")).unwrap_or(&[]);
        bootargs.split(|&b| b == 0).next().unwrap_or(&[])
    }

    /// The CPUs that the kernel may start. Call it on the boot CPU, which is
    /// number 0.
    pub fn possible_cpus(&self) -> CpuList {
        possible_cpus(&self.fdt, hw_cpu_id())
    }

    /// The machine's RAM, with `image`, the device tree and every
    /// `/memreserve/` entry reserved.
    pub(crate) fn memblock(&self, image: PhysRange) -> Result<Memblock, MemblockError> {
        Memblock::from_device_tree(&self.fdt, &[image, self.boot_data()])
    }

    /// What the bootloader left in memory and the kernel still reads after
    /// `paging_init`: the device tree.
    pub(crate) fn boot_data(&self) -> PhysRange {
        match PhysRange::new(PhysAddr::new(self.bytes.as_ptr() as u64), self.bytes.len() as u64) {
            Some(range) => range,
            None => panic!("Platform: bad device tree range"),
        }
    }
}
