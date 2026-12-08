// SPDX-License-Identifier: GPL-2.0-only
//! The interrupt self-test: one software-generated interrupt, sent to this
//! CPU, must reach its handler. Linux has no such test; its counterpart is
//! the IRQ core in `kernel/irq/` that `request_irq` and `enable_irq` belong
//! to.

use crate::pr_info;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use foundation::irq::{
    current_sp, enable_irq, irq_stack, local_irq_disable, local_irq_enable, raise_sgi_self, request_irq,
};

/// The SGI kept for this test. M7 uses the other SGIs for IPIs.
const SELFTEST_SGI: u8 = 15;

/// Most rounds to wait for the SGI. Busy-waiting, not `wfi`: no other
/// interrupt exists yet to wake the CPU if the SGI came first.
const MAX_ROUNDS: u32 = 1_000_000;

static SGI_SEEN: AtomicBool = AtomicBool::new(false);
/// The `sp` the handler ran with.
static SGI_SP: AtomicU64 = AtomicU64::new(0);

/// Runs in interrupt context: no lock, no allocation.
fn selftest_handler() {
    SGI_SP.store(current_sp(), Relaxed);
    SGI_SEEN.store(true, Relaxed);
}

/// Sends SGI 15 to this CPU with interrupts on, and checks that its
/// handler ran, on the IRQ stack. Interrupts are masked again afterwards.
pub fn irq_selftest() {
    let sgi = u32::from(SELFTEST_SGI);
    request_irq(sgi, selftest_handler).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    enable_irq(sgi).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    local_irq_enable();
    raise_sgi_self(SELFTEST_SGI).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    let mut seen = false;
    for _ in 0..MAX_ROUNDS {
        if SGI_SEEN.load(Relaxed) {
            seen = true;
            break;
        }
        core::hint::spin_loop();
    }
    local_irq_disable();
    if !seen {
        panic!("irq self-test: SGI {} never arrived", SELFTEST_SGI);
    }
    let (sp, (bottom, top)) = (SGI_SP.load(Relaxed), irq_stack());
    if !(bottom..top).contains(&sp) {
        panic!("irq self-test: the handler ran with sp {:#x}, outside the IRQ stack {:#x}..{:#x}", sp, bottom, top);
    }
    pr_info!("rust_kernel: irq self-test OK (SGI {}, on the IRQ stack)", SELFTEST_SGI);
}
