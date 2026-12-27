// SPDX-License-Identifier: GPL-2.0-only
//! Interrupts: turning them on and off on this CPU, and the interrupt
//! controller with its handler table. Linux counterpart:
//! `include/linux/irqflags.h` (`local_irq_save` and friends, built on
//! `arch/arm64/include/asm/irqflags.h`), `init_IRQ`
//! (`arch/arm64/kernel/irq.c`), `request_irq`/`enable_irq` (`kernel/irq/`)
//! and `gic_handle_irq` (`drivers/irqchip/irq-gic.c:334-372`).
//!
//! The GIC goes through four states, one after the other: unknown, probed
//! from the boot device tree (with the MMU off), mapped by `paging_init`
//! (at its `ioremap` addresses in `TTBR1`), and up. Its registers are
//! touched only once it is mapped.

use crate::arch;
use crate::boot::BootFdt;
use crate::console::Console;
use crate::drivers::irqchip::gic::Gic;
use crate::mm::MmuOn;
use crate::mm::kstack::KernelStack;
use crate::per_cpu;
use crate::smp::{self, PerCpu, this_cpu};
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use klib::drivers::irqchip::gic::{GicError, find_gicv2, intid, sgi_to_mask, sgi_to_self};
use klib::mm::addr::{PhysAddr, PhysRange, VirtAddr};

/// The interrupt state that [`local_irq_save`] saved. It is neither `Clone`
/// nor `Copy`, so a saved state is restored at most once.
#[must_use = "a saved interrupt state must be given back to local_irq_restore"]
pub struct IrqFlags(u64);

/// Unmasks interrupts on this CPU (Linux: `local_irq_enable`).
pub fn local_irq_enable() {
    arch::local_irq_enable()
}

/// Masks interrupts on this CPU (Linux: `local_irq_disable`).
pub fn local_irq_disable() {
    arch::local_irq_disable()
}

/// Saves the interrupt state, then masks interrupts (Linux:
/// `local_irq_save`). Restoring the saved state, rather than enabling, keeps
/// nesting safe: inner code never turns interrupts on early.
pub fn local_irq_save() -> IrqFlags {
    IrqFlags(arch::local_irq_save())
}

/// Puts back the state from [`local_irq_save`] (Linux: `local_irq_restore`).
pub fn local_irq_restore(flags: IrqFlags) {
    arch::local_irq_restore(flags.0)
}

/// Whether interrupts are masked on this CPU (Linux: `irqs_disabled`).
pub fn irqs_disabled() -> bool {
    arch::irqs_disabled()
}

/// Sleeps until an interrupt arrives (`wfi`). With interrupts masked, a
/// pending interrupt still wakes the CPU, but its handler does not run.
pub fn wait_for_interrupt() {
    arch::wfi()
}

/// The SGIs are the INTIDs below this one.
const NR_SGIS: u32 = 16;

/// INTIDs with a handler slot: the 16 SGIs, the 16 PPIs and the first 32
/// SPIs. QEMU `virt` puts its timer at 27 and its UART at 33.
pub const NR_IRQS: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrqError {
    /// The boot device tree has no usable GICv2.
    NoGic(GicError),
    /// The GIC was not probed before `paging_init`, so it is not mapped,
    /// or it is not up yet.
    NotProbed,
    /// The INTID has no handler slot, or is no SGI.
    BadIrq(u32),
    /// The INTID already has a handler.
    Busy(u32),
    /// No kernel stack was left for the IRQ stack.
    NoIrqStack,
}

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

/// The handlers, as `fn()` addresses; 0 means none. Only
/// [`request_irq`] writes them.
static HANDLERS: [AtomicUsize; NR_IRQS as usize] = [const { AtomicUsize::new(0) }; NR_IRQS as usize];

/// Interrupts that each CPU took from user mode. One writer, that CPU's IRQ
/// path, which runs with interrupts masked: a load and a store.
static IRQS_FROM_USER: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
/// Whether the interrupt that each CPU handles came from user mode. Written as
/// [`IRQS_FROM_USER`].
static FROM_USER: PerCpu<AtomicBool> = per_cpu!(AtomicBool::new(false));

/// Each CPU's IRQ stack, bottom and top (Linux: the per-CPU
/// `irq_stack_ptr`), both 0 until [`make_irq_stack`]. Written once, before
/// that CPU can take interrupts, and read without a lock.
static IRQ_STACK_BOTTOM: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));
static IRQ_STACK_TOP: PerCpu<AtomicU64> = per_cpu!(AtomicU64::new(0));

/// The bit that stands for each CPU in the GIC's masks (Linux
/// `gic_cpu_map`). The GIC's numbers need not be ours. 0 until the CPU has
/// set up its interface; it writes its own.
static GIC_MASK: PerCpu<AtomicU8> = per_cpu!(AtomicU8::new(0));

/// Finds the GICv2 in the boot device tree and remembers its ranges, for
/// `paging_init` to map. It takes a [`BootFdt`] because the ranges become
/// raw MMIO: a made-up device tree could aim them at any memory.
///
/// # Panics
///
/// If the MMU is already on: `paging_init` has run, so the GIC would never
/// be mapped.
pub fn probe(fdt: &BootFdt) -> Result<(), IrqError> {
    if arch::mmu_enabled() {
        panic!("irq::probe after paging_init: the GIC would not be mapped");
    }
    let g = find_gicv2(fdt).map_err(IrqError::NoGic)?;
    let usize_of = |x: u64| usize::try_from(x).map_err(|_| IrqError::NoGic(GicError::BadReg));
    let (dist, cpu) = (usize_of(g.dist.start().as_u64())?, usize_of(g.cpu.start().as_u64())?);
    if !dist.is_multiple_of(4) || !cpu.is_multiple_of(4) {
        return Err(IrqError::NoGic(GicError::BadReg));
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

/// Allocates the IRQ stack of `cpu` (Linux `init_irq_stacks`). It is never
/// freed, as in Linux.
pub(crate) fn make_irq_stack(cpu: usize) -> Result<(), IrqError> {
    let stack = KernelStack::new().ok_or(IrqError::NoIrqStack)?;
    IRQ_STACK_BOTTOM.of(cpu).store(stack.bottom(), Relaxed);
    IRQ_STACK_TOP.of(cpu).store(stack.top(), Relaxed);
    core::mem::forget(stack);
    Ok(())
}

/// Allocates the boot CPU's IRQ stack, then sets up the GIC's distributor
/// and this CPU's interface (Linux `init_IRQ` → `gic_of_init`). The devices
/// interrupt this CPU. Every interrupt starts disabled, except those that
/// CPUs send each other.
pub fn init(_mmu: &MmuOn) -> Result<(), IrqError> {
    let gic = gic(MAPPED).ok_or(IrqError::NotProbed)?;
    make_irq_stack(this_cpu())?;
    gic.dist_init(record_gic_mask(gic));
    gic.cpu_init();
    STATE.store(UP, Relaxed);
    smp::init_ipis()
}

/// Sets up the CPU interface of another CPU than the boot CPU, on that CPU
/// (Linux `gic_starting_cpu`, `irq-gic.c:850-854`). Its own interrupts, the
/// SGIs and PPIs, start disabled, except those from other CPUs.
///
/// # Panics
///
/// Before [`init`].
pub(crate) fn init_secondary() {
    let Some(gic) = gic(UP) else { panic!("irq::init_secondary before irq::init") };
    record_gic_mask(gic);
    gic.cpu_init();
    smp::enable_ipis().unwrap_or_else(|e| panic!("irq::init_secondary: {e:?}"));
}

/// Finds this CPU's bit and keeps it in [`GIC_MASK`]. A GIC with one CPU has
/// no such bits; then it is our own number.
fn record_gic_mask(gic: Gic) -> u8 {
    let mask = gic.own_mask().unwrap_or(1 << this_cpu());
    GIC_MASK.this().store(mask, Relaxed);
    mask
}

/// Installs `handler` for `intid`, on every CPU (Linux `request_irq`). Call
/// it before [`enable_irq`], and only on the boot CPU: with the interrupt
/// still off, a load and a store are enough.
///
/// The handler runs in interrupt context, with interrupts masked, on the
/// CPU's IRQ stack. It must not take a `SpinLock` (the code it interrupted
/// may hold it), allocate, unmask interrupts, or switch threads
/// (`schedule()`, `task::switch_to`; `switch_to` panics there).
pub fn request_irq(intid: u32, handler: fn()) -> Result<(), IrqError> {
    let slot = HANDLERS.get(intid as usize).ok_or(IrqError::BadIrq(intid))?;
    if slot.load(Relaxed) != 0 {
        return Err(IrqError::Busy(intid));
    }
    slot.store(handler as usize, Relaxed);
    Ok(())
}

/// Lets `intid` through the distributor (Linux `enable_irq`). An SGI or a
/// PPI, below 32, only on this CPU: each CPU has its own.
pub fn enable_irq(intid: u32) -> Result<(), IrqError> {
    if intid >= NR_IRQS {
        return Err(IrqError::BadIrq(intid));
    }
    gic(UP).ok_or(IrqError::NotProbed)?.enable(intid);
    Ok(())
}

/// Sends software-generated interrupt `sgi` (0–15) to this CPU.
pub fn raise_sgi_self(sgi: u8) -> Result<(), IrqError> {
    let sgir = sgi_to_self(sgi).ok_or(IrqError::BadIrq(u32::from(sgi)))?;
    gic(UP).ok_or(IrqError::NotProbed)?.send_sgi(sgir);
    Ok(())
}

/// Sends software-generated interrupt `sgi` (0–15) to `cpu`. Nothing
/// happens if there is no such SGI or if that CPU's interface is not set up.
pub(crate) fn send_sgi(cpu: usize, sgi: u8) {
    if let (Some(gic), Some(sgir)) = (gic(UP), sgi_to_mask(GIC_MASK.of(cpu).load(Relaxed), sgi)) {
        gic.send_sgi(sgir);
    }
}

/// How many interrupts were taken from user mode, on all CPUs.
pub fn irqs_from_user() -> u64 {
    IRQS_FROM_USER.iter().map(|n| n.load(Relaxed)).sum()
}

/// In an interrupt handler: whether the interrupt came while this CPU was in
/// user mode (Linux `user_mode(get_irq_regs())`). Anywhere else the answer says
/// nothing.
pub fn interrupted_user() -> bool {
    FROM_USER.this().load(Relaxed)
}

/// This CPU's IRQ stack as `(bottom, top)`; `(0, 0)` before it has one.
pub fn irq_stack() -> (u64, u64) {
    (IRQ_STACK_BOTTOM.this().load(Relaxed), IRQ_STACK_TOP.this().load(Relaxed))
}

/// The current stack pointer, so a test can tell which stack it runs on.
pub fn current_sp() -> u64 {
    arch::current_sp()
}

/// The interrupt entry from both vectors (Linux `do_interrupt_handler`,
/// `entry-common.c:174-182`): [`handle_irq`] on the IRQ stack, unless this
/// already runs there, or there is no IRQ stack yet.
pub(crate) fn do_interrupt_handler(from_user: bool) {
    let (bottom, top) = irq_stack();
    let sp = arch::current_sp();
    if top == 0 || (bottom..top).contains(&sp) {
        handle_irq(from_user);
        return;
    }
    // SAFETY: `top` is the top of this CPU's IRQ stack, a `KernelStack` that
    // `make_irq_stack` made and never frees: mapped, `THREAD_SIZE` long,
    // `THREAD_ALIGN` aligned, and used by nothing else: no other CPU uses
    // it, and this CPU does only here, from the IRQ vectors, with all of
    // DAIF masked (no nesting) and `sp` not on it.
    unsafe { arch::call_on_irq_stack(u64::from(from_user), irq_on_stack, top) }
}

/// [`handle_irq`] in the shape `call_on_irq_stack` calls.
extern "C" fn irq_on_stack(from_user: u64) {
    handle_irq(from_user != 0)
}

/// The handler installed for `intid`, if any.
fn handler(intid: u32) -> Option<fn()> {
    let addr = HANDLERS.get(intid as usize)?.load(Relaxed);
    if addr == 0 {
        return None;
    }
    // SAFETY: a nonzero slot was written only by `request_irq`, from
    // `handler as usize` of a valid `fn()`, so `addr` is that function's
    // address. `fn()` and `usize` have the same size on this target.
    Some(unsafe { core::mem::transmute::<usize, fn()>(addr) })
}

/// The interrupt path, from the IRQ vectors (`gic_handle_irq`,
/// `irq-gic.c:334-372`): acknowledge, run the handler, then end the
/// interrupt, as `handle_percpu_devid_irq` does in EOI mode 0
/// (`kernel/irq/chip.c:927-943`), until the GIC reports no more.
///
/// It runs with all of DAIF masked, as the exception left it, and never
/// unmasks: `kernel_exit` relies on that. It takes no lock and allocates
/// nothing, so it cannot wait on the code it interrupted.
fn handle_irq(from_user: bool) {
    FROM_USER.this().store(from_user, Relaxed);
    if from_user {
        let n = IRQS_FROM_USER.this();
        n.store(n.load(Relaxed) + 1, Relaxed);
    }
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
            arch::smp_rmb();
        }
        match handler(id) {
            Some(h) => h(),
            // This cannot deadlock: if the interrupted code was writing to the
            // console, this goes in between; if another CPU is, it ends soon.
            None => {
                let _ = writeln!(Console, "rust_kernel: unexpected IRQ {id}");
            }
        }
        gic.eoi(iar);
    }
}
