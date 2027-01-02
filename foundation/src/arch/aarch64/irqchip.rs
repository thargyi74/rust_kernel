// SPDX-License-Identifier: GPL-2.0-only
//! The interrupt controller of an ARM64 machine: a GICv2. Linux counterpart:
//! `gic_of_init` and `gic_handle_irq` (`drivers/irqchip/irq-gic.c`).
//!
//! The GIC goes through four states, one after the other: unknown, probed
//! from the boot device tree (with the MMU off), mapped by `paging_init`
//! (at its `ioremap` addresses in `TTBR1`), and up. Its registers are
//! touched only once it is mapped.

use super::gic::Gic;
use super::{mmu_enabled, smp_rmb};
use crate::irq::IrqError;
use crate::per_cpu;
use crate::smp::{Ipi, PerCpu, this_cpu};
use crate::platform::Platform;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};
pub use klib::drivers::irqchip::gic::GicError as ControllerError;
use klib::drivers::irqchip::gic::{find_gicv2, intid, sgi_to_mask, sgi_to_self};
use klib::mm::addr::{PhysAddr, PhysRange, VirtAddr};

/// INTIDs with a handler slot: the 16 SGIs, the 16 PPIs and the first 32
/// SPIs. QEMU `virt` puts its timer at 27 and its UART at 33.
pub const NR_IRQS: u32 = 64;

/// Two SGIs for the tests: no device and no CPU sends them otherwise.
pub const TEST_IRQS: [u32; 2] = [15, 14];
/// What the first of [`TEST_IRQS`] is called in the log.
pub const TEST_IRQ_NAME: &str = "SGI 15";

/// The SGIs are the INTIDs below this one.
const NR_SGIS: u32 = 16;

const UNKNOWN: u8 = 0;
const PROBED: u8 = 1;
const MAPPED: u8 = 2;
const UP: u8 = 3;

/// Where the GIC is in its four states. Plain loads and stores: `probe`
/// runs with the MMU off, and only the boot CPU changes it, before it starts
/// the others.
static STATE: AtomicU8 = AtomicU8::new(UNKNOWN);
/// The distributor and CPU-interface ranges from `probe` (physical).
static GICD_BASE: AtomicUsize = AtomicUsize::new(0);
static GICD_SIZE: AtomicUsize = AtomicUsize::new(0);
static GICC_BASE: AtomicUsize = AtomicUsize::new(0);
static GICC_SIZE: AtomicUsize = AtomicUsize::new(0);
/// Where `paging_init` mapped the two blocks, from `mark_mapped`.
static GICD_VIRT: AtomicUsize = AtomicUsize::new(0);
static GICC_VIRT: AtomicUsize = AtomicUsize::new(0);

/// The bit that stands for each CPU in the GIC's masks (Linux
/// `gic_cpu_map`). The GIC's numbers need not be ours. 0 until the CPU has
/// set up its interface; it writes its own.
static GIC_MASK: PerCpu<AtomicU8> = per_cpu!(AtomicU8::new(0));

/// Finds the GICv2 in the boot device tree and remembers its ranges, for
/// `paging_init` to map. It takes the [`Platform`] because the ranges become
/// raw MMIO: a made-up device tree could aim them at any memory.
///
/// # Panics
///
/// If the MMU is already on: `paging_init` has run, so the GIC would never
/// be mapped.
pub(crate) fn probe(platform: &Platform) -> Result<(), IrqError> {
    if mmu_enabled() {
        panic!("irq::probe after paging_init: the GIC would not be mapped");
    }
    let g = find_gicv2(platform.fdt()).map_err(IrqError::NoController)?;
    let usize_of = |x: u64| usize::try_from(x).map_err(|_| IrqError::NoController(ControllerError::BadReg));
    let (dist, cpu) = (usize_of(g.dist.start().as_u64())?, usize_of(g.cpu.start().as_u64())?);
    if !dist.is_multiple_of(4) || !cpu.is_multiple_of(4) {
        return Err(IrqError::NoController(ControllerError::BadReg));
    }
    GICD_BASE.store(dist, Relaxed);
    GICD_SIZE.store(usize_of(g.dist.size())?, Relaxed);
    GICC_BASE.store(cpu, Relaxed);
    GICC_SIZE.store(usize_of(g.cpu.size())?, Relaxed);
    STATE.store(PROBED, Relaxed);
    Ok(())
}

/// The GIC's distributor and CPU-interface ranges, once [`probe`]
/// succeeded, for `paging_init` to map.
pub(crate) fn mmio_ranges() -> Option<[PhysRange; 2]> {
    if STATE.load(Relaxed) == UNKNOWN {
        return None;
    }
    let range = |base: &AtomicUsize, size: &AtomicUsize| {
        PhysRange::new(PhysAddr::new(base.load(Relaxed) as u64), size.load(Relaxed) as u64)
    };
    Some([range(&GICD_BASE, &GICD_SIZE)?, range(&GICC_BASE, &GICC_SIZE)?])
}

/// Called by `paging_init` once the ranges from [`mmio_ranges`] are mapped
/// at `dist` and `cpu`. From then on the GIC is used there.
pub(crate) fn mark_mapped(dist: VirtAddr, cpu: VirtAddr) {
    if STATE.load(Relaxed) == PROBED {
        GICD_VIRT.store(dist.as_u64() as usize, Relaxed);
        GICC_VIRT.store(cpu.as_u64() as usize, Relaxed);
        STATE.store(MAPPED, Relaxed);
    }
}

/// The GIC, at its mapped addresses, if it is in `state` or later.
fn gic(state: u8) -> Option<Gic> {
    (STATE.load(Relaxed) >= state.max(MAPPED))
        .then(|| Gic { dist: GICD_VIRT.load(Relaxed), cpu: GICC_VIRT.load(Relaxed) })
}

/// Sets up the GIC's distributor and this CPU's interface (Linux
/// `gic_of_init`). The devices interrupt this CPU. Every interrupt starts
/// disabled.
pub(crate) fn init() -> Result<(), IrqError> {
    let gic = gic(MAPPED).ok_or(IrqError::NotProbed)?;
    gic.dist_init(record_gic_mask(gic));
    gic.cpu_init();
    STATE.store(UP, Relaxed);
    Ok(())
}

/// Sets up the CPU interface of another CPU than the boot CPU, on that CPU
/// (Linux `gic_starting_cpu`, `irq-gic.c:850-854`). Its own interrupts, the
/// SGIs and PPIs, start disabled.
///
/// # Panics
///
/// Before [`init`].
pub(crate) fn init_secondary() {
    let Some(gic) = gic(UP) else { panic!("irq::init_secondary before irq::init") };
    record_gic_mask(gic);
    gic.cpu_init();
}

/// Finds this CPU's bit and keeps it in [`GIC_MASK`]. A GIC with one CPU has
/// no such bits; then it is our own number.
fn record_gic_mask(gic: Gic) -> u8 {
    let mask = gic.own_mask().unwrap_or(1 << this_cpu());
    GIC_MASK.this().store(mask, Relaxed);
    mask
}

/// Lets `irq` through the distributor. An SGI or a PPI, below 32, only on
/// this CPU: each CPU has its own. The caller keeps `irq` below [`NR_IRQS`].
pub(crate) fn enable(irq: u32) -> Result<(), IrqError> {
    gic(UP).ok_or(IrqError::NotProbed)?.enable(irq);
    Ok(())
}

/// Sends the software-generated interrupt `irq` (0–15) to this CPU.
pub(crate) fn raise_self(irq: u32) -> Result<(), IrqError> {
    let sgir = u8::try_from(irq).ok().and_then(sgi_to_self).ok_or(IrqError::BadIrq(irq))?;
    gic(UP).ok_or(IrqError::NotProbed)?.send_sgi(sgir);
    Ok(())
}

/// The SGI that stands for `ipi`.
pub(crate) const fn ipi_irq(ipi: Ipi) -> u32 {
    match ipi {
        Ipi::Reschedule => 0,
        Ipi::Stop => 1,
    }
}

/// Sends `ipi` to `cpu`. Nothing happens if that CPU's interface is not set
/// up.
pub(crate) fn send_ipi(cpu: usize, ipi: Ipi) {
    let sgi = ipi_irq(ipi) as u8;
    if let (Some(gic), Some(sgir)) = (gic(UP), sgi_to_mask(GIC_MASK.of(cpu).load(Relaxed), sgi)) {
        gic.send_sgi(sgir);
    }
}

/// Acknowledges an interrupt, calls `f` with its number, then ends it, as
/// `handle_percpu_devid_irq` does in EOI mode 0 (`kernel/irq/chip.c:927-943`),
/// until the GIC reports no more (`gic_handle_irq`, `irq-gic.c:334-372`).
pub(crate) fn handle(f: &mut dyn FnMut(u32)) {
    let Some(gic) = gic(UP) else {
        // The CPU interface is off until `init`, so this cannot happen.
        panic!("IRQ before irq::init");
    };
    loop {
        let iar = gic.ack();
        let Some(id) = intid(iar) else { break };
        if id < NR_SGIS {
            // What the sender wrote before comes with the interrupt
            // (`irq-gic.c:351-358`). The barrier in `send_sgi` is its half.
            smp_rmb();
        }
        f(id);
        gic.eoi(iar);
    }
}
