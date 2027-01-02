// SPDX-License-Identifier: GPL-2.0-only
//! What PC this is: from PVH's start info, `cpuid` and the ACPI tables. Linux
//! counterpart: `setup_arch` (`arch/x86/kernel/setup.c`),
//! `init_pvh_bootparams` (`arch/x86/platform/pvh/enlighten.c`) and
//! `arch/x86/kernel/acpi/boot.c`.
//!
//! [`Platform::probe`] copies everything out that the kernel needs. Nothing
//! reads the bootloader's or the firmware's memory later.

use super::boot::BootInfo;
use super::cpu::{control_registers, cpu_model, features, hw_cpu_id, set_control_registers};
use super::kernel_tables_loaded;
use super::paging::EARLY_MAPPED;
use core::cell::UnsafeCell;
use core::fmt;
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use klib::arch::x86_64::cpuid::{Features, family_model_stepping, maybe_meltdown, missing};
use klib::arch::x86_64::layout::PAGE_OFFSET;
use klib::arch::x86_64::start_info::{
    MEMMAP_ENTRY_SIZE, START_INFO_SIZE, StartInfoError, memmap_entry, parse_start_info,
};
use klib::cpumask::{CpuList, NR_CPUS};
use klib::firmware::acpi::{Acpi, AcpiError, PhysRead, read_acpi};
use klib::mm::addr::{PhysAddr, PhysRange};
use klib::mm::memblock::{Memblock, MemblockError};

/// The longest command line, with the 0 at its end (`COMMAND_LINE_SIZE`,
/// `arch/x86/include/asm/setup.h:7`). The rest of a longer one is cut off, as in
/// Linux.
const COMMAND_LINE_SIZE: usize = 2048;
/// The most entries of the memory map (`E820_MAX_ENTRIES_ZEROPAGE`,
/// `arch/x86/include/uapi/asm/bootparam.h:108`).
const MAX_MEMMAP: usize = 128;

/// The first MiB: the firmware's data, old video memory, and later the code that
/// starts the other CPUs. Linux reserves it as a whole, too
/// (`reserve_real_mode`, `arch/x86/realmode/init.c:47`).
const LOW_MEMORY: u64 = 1 << 20;

/// The machine. Only [`probe`](Platform::probe) makes one, from a [`BootInfo`],
/// which only `foundation` can make. So it always describes the real machine.
pub struct Platform {
    features: Features,
    /// Family, model and stepping, as `cpuid` packs them.
    model: u32,
    command_line: &'static [u8],
    memmap: &'static [(PhysRange, u32)],
    /// [`check`](Platform::check) reports an error.
    acpi: Result<Acpi, AcpiError>,
}

/// Why there is no useful start info.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformError {
    StartInfo(StartInfoError),
    /// The early page tables do not have this address.
    OutOfReach { pa: u64 },
    /// The memory map has more entries than the kernel has room for.
    MemoryMapTooLong { entries: u32 },
    /// The machine was probed before.
    Again,
}

/// Why this kernel cannot run on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// The CPU does not have this feature.
    Feature(&'static str),
    Acpi(AcpiError),
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsupported::Feature(name) => write!(f, "rust_kernel requires {name}, and this CPU does not have it"),
            Unsupported::Acpi(e) => write!(f, "rust_kernel requires good ACPI tables: {e:?}"),
        }
    }
}

/// What is copied out of the bootloader's memory. It is too big for the stack.
struct Copies {
    command_line: [u8; COMMAND_LINE_SIZE],
    memmap: [(PhysRange, u32); MAX_MEMMAP],
}

struct CopiesOnce {
    taken: AtomicBool,
    copies: UnsafeCell<Copies>,
}

// SAFETY: `take` gives out the only reference to `copies`, and only once.
unsafe impl Sync for CopiesOnce {}

static COPIES: CopiesOnce = CopiesOnce {
    taken: AtomicBool::new(false),
    copies: UnsafeCell::new(Copies {
        command_line: [0; COMMAND_LINE_SIZE],
        memmap: [(PhysRange::EMPTY, 0); MAX_MEMMAP],
    }),
};

impl CopiesOnce {
    /// The room for the copies, for the first caller only.
    #[expect(clippy::mut_from_ref, reason = "the flag lets one caller through, ever")]
    fn take(&'static self) -> Option<&'static mut Copies> {
        if self.taken.swap(true, Relaxed) {
            return None;
        }
        // SAFETY: the flag lets one caller through, ever. So this is the only
        // reference, and the static lives forever.
        Some(unsafe { &mut *self.copies.get() })
    }
}

/// Fills `out` from the physical address `pa`, through the early linear map.
/// Only while that is loaded; `None` if a byte is above it.
fn early_read(pa: u64, out: &mut [u8]) -> Option<()> {
    assert!(!kernel_tables_loaded(), "early_read: the early page tables are gone");
    if pa.checked_add(out.len() as u64)? > EARLY_MAPPED {
        return None;
    }
    let from = (PAGE_OFFSET + pa) as usize as *const u8;
    // SAFETY: the early tables map the first 4 GiB, and the range ends below.
    // Callers read what the bootloader or the firmware has left there for the
    // kernel; `out` is the kernel's own memory, so the two do not overlap. At
    // an address where nothing is, the bus gives 0xff bytes.
    unsafe { ptr::copy_nonoverlapping(from, out.as_mut_ptr(), out.len()) };
    Some(())
}

/// As [`early_read`], with the error for [`Platform::probe`].
fn read_boot_data(pa: u64, out: &mut [u8]) -> Result<(), PlatformError> {
    early_read(pa, out).ok_or(PlatformError::OutOfReach { pa })
}

/// The ranges where ACPI's tables may be: everything that the memory map names.
/// SeaBIOS, QEMU's firmware, has them in "reserved" ranges.
struct NamedMemory<'a>(&'a [(PhysRange, u32)]);

impl PhysRead for NamedMemory<'_> {
    fn read(&self, pa: u64, out: &mut [u8]) -> Option<()> {
        let wanted = PhysRange::new(PhysAddr::new(pa), out.len() as u64)?;
        let inside = |r: &PhysRange| r.start() <= wanted.start() && wanted.end() <= r.end();
        self.0.iter().find(|(range, _)| inside(range))?;
        early_read(pa, out)
    }
}

/// Copies the string at `pa` to `to`, up to its 0 or the end of the room.
fn copy_command_line(pa: u64, to: &mut [u8; COMMAND_LINE_SIZE]) -> Result<usize, PlatformError> {
    if pa == 0 {
        return Ok(0);
    }
    for (i, byte) in to.iter_mut().take(COMMAND_LINE_SIZE - 1).enumerate() {
        read_boot_data(pa.saturating_add(i as u64), core::slice::from_mut(byte))?;
        if *byte == 0 {
            return Ok(i);
        }
    }
    Ok(COMMAND_LINE_SIZE - 1)
}

impl Platform {
    /// Reads and copies what the bootloader passed. Works once.
    pub fn probe(boot: &BootInfo) -> Result<Platform, PlatformError> {
        let copies = COPIES.take().ok_or(PlatformError::Again)?;
        let mut bytes = [0; START_INFO_SIZE];
        read_boot_data(boot.start_info.as_u64(), &mut bytes)?;
        let info = parse_start_info(&bytes).map_err(PlatformError::StartInfo)?;

        let entries = info.memmap_entries as usize;
        let memmap = copies.memmap.get_mut(..entries);
        let memmap = memmap.ok_or(PlatformError::MemoryMapTooLong { entries: info.memmap_entries })?;
        for (i, to) in memmap.iter_mut().enumerate() {
            let mut entry = [0; MEMMAP_ENTRY_SIZE];
            read_boot_data(info.memmap.saturating_add((i * MEMMAP_ENTRY_SIZE) as u64), &mut entry)?;
            *to = memmap_entry(&entry);
        }
        let memmap: &'static [(PhysRange, u32)] = memmap;

        let length = copy_command_line(info.cmdline, &mut copies.command_line)?;
        Ok(Platform {
            features: features(),
            model: cpu_model() as u32,
            command_line: &copies.command_line[..length],
            memmap,
            acpi: read_acpi(&NamedMemory(memmap), info.rsdp, hw_cpu_id() as u32),
        })
    }

    /// Hands the architecture's first boot lines to `out`.
    pub fn describe(&self, out: &mut dyn FnMut(fmt::Arguments<'_>)) {
        let vendor = core::str::from_utf8(&self.features.vendor).unwrap_or("?");
        let (family, model, stepping) = family_model_stepping(self.model);
        out(format_args!("rust_kernel: CPU {vendor} {family}/{model}/{stepping}"));
        if maybe_meltdown(&self.features) {
            out(format_args!(
                "rust_kernel: this CPU may have Meltdown, and the kernel does not hide its memory yet"
            ));
        }
    }

    /// Hands the line about the CPU's settings to `out`.
    pub fn describe_cpu(&self, out: &mut dyn FnMut(fmt::Arguments<'_>)) {
        let (cr0, cr4, efer) = control_registers();
        out(format_args!("rust_kernel: CR0 = {cr0:#x}, CR4 = {cr4:#x}, EFER = {efer:#x}"));
    }

    /// Whether this kernel can run here: the CPU has every feature that it
    /// needs, and the ACPI tables are good. Then it turns the CPU's protections
    /// on, before anything else happens.
    pub fn check(&self) -> Result<(), Unsupported> {
        if let Some(name) = missing(&self.features) {
            return Err(Unsupported::Feature(name));
        }
        if let Err(e) = self.acpi {
            return Err(Unsupported::Acpi(e));
        }
        // SAFETY: nothing is missing (checked above). The kernel runs at the
        // top of the address space, and the early tables and its own have no
        // page there that user mode may use.
        unsafe { set_control_registers() };
        Ok(())
    }

    /// The boot command line, without the 0 at its end.
    pub fn command_line(&self) -> &[u8] {
        self.command_line
    }

    /// The CPUs that the kernel may start. The boot CPU is number 0.
    pub fn possible_cpus(&self) -> CpuList {
        match &self.acpi {
            Ok(acpi) => acpi.cpus,
            Err(_) => {
                let mut hwid = [0; NR_CPUS];
                hwid[0] = hw_cpu_id();
                CpuList { hwid, len: 1 }
            }
        }
    }

    /// The machine's RAM, with `image`, the first MiB and everything that is no
    /// RAM reserved.
    pub(crate) fn memblock(&self, image: PhysRange) -> Result<Memblock, MemblockError> {
        let low = PhysRange::new(PhysAddr::new(0), LOW_MEMORY).unwrap_or(PhysRange::EMPTY);
        Memblock::from_memmap(self.memmap.iter().copied(), &[low, image])
    }

    /// The kernel reads nothing of the bootloader's any more: `probe` has copied
    /// it.
    pub(crate) fn boot_data(&self) -> PhysRange {
        PhysRange::EMPTY
    }

    /// The I/O ports of the power registers PM1a and PM1b; 0 for none.
    pub(super) fn power_registers(&self) -> (u16, u16) {
        self.acpi.map_or((0, 0), |acpi| (acpi.pm1a, acpi.pm1b))
    }
}
