// SPDX-License-Identifier: GPL-2.0-only
//! GICv2 registers: distributor and CPU-interface setup, acknowledge, end
//! of interrupt, enable and software-generated interrupts. Linux
//! counterpart: `drivers/irqchip/irq-gic.c` and
//! `drivers/irqchip/irq-gic-common.c`. The register map and the decisions
//! are in `klib::drivers::irqchip::gic`.
//!
//! EOI mode 0: one write of the acknowledged value to `GICC_EOIR` drops the
//! priority and deactivates the interrupt (`irq-gic.c:218-226`).

use klib::drivers::irqchip::gic::{
    GIC_CPU_CTRL, GIC_CPU_EOI, GIC_CPU_INTACK, GIC_CPU_PRIMASK, GIC_DIST_ACTIVE_CLEAR, GIC_DIST_CONFIG, GIC_DIST_CTR,
    GIC_DIST_CTRL, GIC_DIST_ENABLE_CLEAR, GIC_DIST_ENABLE_SET, GIC_DIST_PRI, GIC_DIST_SOFTINT, GIC_DIST_TARGET,
    GICC_INT_PRI_THRESHOLD, GICD_INT_DEF_PRI, nr_irqs, own_mask,
};

/// Register bytes this driver may touch in each block. `find_gicv2`
/// checked that the device tree gives at least this much.
const DIST_SIZE: usize = 0x1000;
const CPU_SIZE: usize = 0x2000;

/// `GICD_ENABLE` and `GICC_ENABLE` (`arm-gic.h:22`, `:59`).
const ENABLE: u32 = 1;
/// Every enable or active bit of one 32-bit register
/// (`GICD_INT_EN_CLR_X32`).
const ALL_32: u32 = !0;
/// Level-triggered, for every SPI (`GICD_INT_ACTLOW_LVLTRIG`).
const LEVEL_TRIGGERED: u32 = 0;
/// The first SPI; 0–15 are SGIs and 16–31 PPIs, banked per CPU.
const FIRST_SPI: usize = 32;

/// `b` in each byte of a 32-bit register (`REPEAT_BYTE_U32`).
const fn repeat_byte(b: u8) -> u32 {
    u32::from_ne_bytes([b; 4])
}

/// A GICv2 that `irqchip` probed from the boot device tree and that
/// `paging_init` mapped as Device memory at its `ioremap` addresses in
/// `TTBR1`.
#[derive(Clone, Copy)]
pub(crate) struct Gic {
    /// Distributor base: 4-byte aligned, at least [`DIST_SIZE`] bytes.
    pub(crate) dist: usize,
    /// CPU-interface base: 4-byte aligned, at least [`CPU_SIZE`] bytes.
    pub(crate) cpu: usize,
}

impl Gic {
    /// The register at `base + off`, after checking `off` lies inside the
    /// block's `size` bytes and is 4-byte aligned.
    fn reg(base: usize, size: usize, off: usize) -> *mut u32 {
        assert!(off.is_multiple_of(4) && off + 4 <= size, "GIC register offset {off:#x} out of range");
        (base + off) as *mut u32
    }

    fn dist_read(self, off: usize) -> u32 {
        // SAFETY: `dist` is a GICv2 distributor from the boot device tree,
        // mapped Device by `paging_init` (`irqchip::init` checked both), and
        // `reg` checked `off`. A 32-bit aligned volatile load is how the
        // GIC's registers are read; reading GICD_TYPER or GICD_ITARGETSR has
        // no side effects.
        unsafe { Self::reg(self.dist, DIST_SIZE, off).read_volatile() }
    }

    fn dist_write(self, off: usize, value: u32) {
        // SAFETY: as in `dist_read`; nothing else in the kernel owns the GIC.
        unsafe { Self::reg(self.dist, DIST_SIZE, off).write_volatile(value) }
    }

    fn cpu_read(self, off: usize) -> u32 {
        // SAFETY: as in `dist_read`, for the CPU interface. The one read,
        // GICC_IAR, acknowledges an interrupt; `irqchip::handle` then ends
        // it with `eoi`.
        unsafe { Self::reg(self.cpu, CPU_SIZE, off).read_volatile() }
    }

    fn cpu_write(self, off: usize, value: u32) {
        // SAFETY: as in `dist_write`, for the CPU interface.
        unsafe { Self::reg(self.cpu, CPU_SIZE, off).write_volatile(value) }
    }

    /// The bit that stands for this CPU in the GIC's masks
    /// (`gic_get_cpumask`, `irq-gic.c:415-432`). `None` from a GIC that has
    /// only one CPU.
    pub(crate) fn own_mask(self) -> Option<u8> {
        own_mask(self.dist_read(GIC_DIST_TARGET))
    }

    /// `gic_dist_init` with `gic_dist_config` (`irq-gic.c:464-485`,
    /// `irq-gic-common.c:91-119`): every SPI to the CPUs of `target`,
    /// level-triggered, at the default priority, inactive and disabled.
    pub(crate) fn dist_init(self, target: u8) {
        self.dist_write(GIC_DIST_CTRL, 0);
        let nr = nr_irqs(self.dist_read(GIC_DIST_CTR)) as usize;
        for i in (FIRST_SPI..nr).step_by(4) {
            self.dist_write(GIC_DIST_TARGET + i, repeat_byte(target));
        }
        for i in (FIRST_SPI..nr).step_by(16) {
            self.dist_write(GIC_DIST_CONFIG + i / 4, LEVEL_TRIGGERED);
        }
        for i in (FIRST_SPI..nr).step_by(4) {
            self.dist_write(GIC_DIST_PRI + i, repeat_byte(GICD_INT_DEF_PRI as u8));
        }
        for i in (FIRST_SPI..nr).step_by(32) {
            self.dist_write(GIC_DIST_ACTIVE_CLEAR + i / 8, ALL_32);
            self.dist_write(GIC_DIST_ENABLE_CLEAR + i / 8, ALL_32);
        }
        self.dist_write(GIC_DIST_CTRL, ENABLE);
    }

    /// `gic_cpu_init` with `gic_cpu_config` and `gic_cpu_if_up`
    /// (`irq-gic.c:440-461`, `:487-525`, `irq-gic-common.c:121-142`): the
    /// banked SGIs and PPIs inactive, disabled and at the default
    /// priority; the priority mask; the CPU interface on in EOI mode 0.
    pub(crate) fn cpu_init(self) {
        self.dist_write(GIC_DIST_ACTIVE_CLEAR, ALL_32);
        self.dist_write(GIC_DIST_ENABLE_CLEAR, ALL_32);
        for i in (0..FIRST_SPI).step_by(4) {
            self.dist_write(GIC_DIST_PRI + i, repeat_byte(GICD_INT_DEF_PRI as u8));
        }
        self.cpu_write(GIC_CPU_PRIMASK, GICC_INT_PRI_THRESHOLD);
        self.cpu_write(GIC_CPU_CTRL, ENABLE);
    }

    /// Acknowledges the highest-priority pending interrupt: the raw
    /// `GICC_IAR` value, INTID and source CPU.
    pub(crate) fn ack(self) -> u32 {
        self.cpu_read(GIC_CPU_INTACK)
    }

    /// Ends the interrupt that `ack` returned `iar` for. The whole value is
    /// written back: for an SGI it holds the source CPU (`irq-gic.c:357-367`, `:218-226`).
    pub(crate) fn eoi(self, iar: u32) {
        self.cpu_write(GIC_CPU_EOI, iar)
    }

    /// Sets the enable bit of `intid` (`gic_unmask_irq`, `irq-gic.c:213-216`). The caller keeps
    /// `intid` below `irqchip::NR_IRQS`.
    pub(crate) fn enable(self, intid: u32) {
        let (word, bit) = ((intid / 32) as usize, intid % 32);
        self.dist_write(GIC_DIST_ENABLE_SET + word * 4, 1 << bit);
    }

    /// Writes `sgir` to `GICD_SGIR`, which sends a software-generated
    /// interrupt (`gic_ipi_send_mask`, `irq-gic.c:820-848`). A CPU that takes
    /// it sees all that this one wrote before (`:842`); its half is in
    /// `irqchip::handle`.
    pub(crate) fn send_sgi(self, sgir: u32) {
        super::smp_wmb();
        self.dist_write(GIC_DIST_SOFTINT, sgir)
    }
}
