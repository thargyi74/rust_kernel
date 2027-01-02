// SPDX-License-Identifier: GPL-2.0-only
//! The interrupt self-test: one interrupt that this CPU sends to itself must
//! reach its handler. Linux has no such test; its counterpart is
//! the IRQ core in `kernel/irq/` that `request_irq` and `enable_irq` belong
//! to.

use crate::pr_info;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use foundation::irq::{
    TEST_IRQ_NAME, TEST_IRQS, current_sp, enable_irq, irq_stack, local_irq_disable, local_irq_enable, raise_self,
    request_irq,
};

/// The interrupt kept for this test.
const SELFTEST_IRQ: u32 = TEST_IRQS[0];

/// Most rounds to wait for it. Busy-waiting, not `wfi`: no other
/// interrupt exists yet to wake the CPU if this one came first.
const MAX_ROUNDS: u32 = 1_000_000;

static SEEN: AtomicBool = AtomicBool::new(false);
/// The `sp` the handler ran with.
static HANDLER_SP: AtomicU64 = AtomicU64::new(0);

/// Runs in interrupt context: no lock, no allocation.
fn selftest_handler() {
    HANDLER_SP.store(current_sp(), Relaxed);
    SEEN.store(true, Relaxed);
}

/// Sends the test interrupt to this CPU with interrupts on, and checks that its
/// handler ran, on the IRQ stack. Interrupts are masked again afterwards.
pub fn irq_selftest() {
    request_irq(SELFTEST_IRQ, selftest_handler).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    enable_irq(SELFTEST_IRQ).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    local_irq_enable();
    raise_self(SELFTEST_IRQ).unwrap_or_else(|e| panic!("irq self-test: {:?}", e));
    let mut seen = false;
    for _ in 0..MAX_ROUNDS {
        if SEEN.load(Relaxed) {
            seen = true;
            break;
        }
        core::hint::spin_loop();
    }
    local_irq_disable();
    if !seen {
        panic!("irq self-test: {} never arrived", TEST_IRQ_NAME);
    }
    let (sp, (bottom, top)) = (HANDLER_SP.load(Relaxed), irq_stack());
    if !(bottom..top).contains(&sp) {
        panic!("irq self-test: the handler ran with sp {:#x}, outside the IRQ stack {:#x}..{:#x}", sp, bottom, top);
    }
    pr_info!("rust_kernel: irq self-test OK ({}, on the IRQ stack)", TEST_IRQ_NAME);
}
