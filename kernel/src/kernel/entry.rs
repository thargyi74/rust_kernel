// SPDX-License-Identifier: GPL-2.0-only
//! The work before a task returns to user mode. Linux counterpart:
//! `kernel/entry/common.c` (`__exit_to_user_mode_loop`, `:42-90`).

use crate::kernel::sched::core::{need_resched, schedule};
use crate::kernel::signal::{do_signal, restart_pending, signal_pending};
use foundation::irq::{local_irq_disable, local_irq_enable};

/// Switches tasks and handles signals until nothing is left to do. The
/// exception code calls it before every return to user mode, with all
/// interrupts masked. So neither a tick nor an interrupt's wake-up can come
/// between the last check and the return: the masks are on again each time the
/// loop looks. (On ARM64 all of DAIF is masked, but `local_irq_enable` opens
/// only I and F, so `local_irq_disable` masks all that it opened.)
///
/// A restart code as the result of a call counts as work even without a
/// signal: the signal that woke the call may be gone, and no program may see
/// the code.
pub fn exit_to_user_mode_loop() {
    loop {
        if need_resched() {
            schedule();
        } else if signal_pending() || restart_pending() {
            local_irq_enable();
            do_signal();
            local_irq_disable();
        } else {
            return;
        }
    }
}
