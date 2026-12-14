// SPDX-License-Identifier: GPL-2.0-only
//! Killing a process for a fault. Linux counterpart: `arm64_force_sig_fault`
//! and `arm64_show_signal` (`arch/arm64/kernel/traps.c:237-269`), and the
//! default action of a fatal signal, which ends in `do_exit` (`get_signal`
//! → `do_group_exit`, `kernel/signal.c`). There are no signal handlers
//! yet: every fault signal kills.

use crate::kernel::exit::do_exit;
use crate::kernel::sched::core::current;
use crate::pr_info;
use foundation::user::UserFault;
use klib::process::signal_status;

/// Reports `f` as Linux's `arm64_show_signal` does (with `__show_regs` cut
/// down to pc, lr and sp), then ends the running process, killed by
/// `f.signal`. Linux prints the report only with
/// `debug.exception-trace=1` (`traps.c:150`); we always do (M3 study note).
pub fn user_fault_kill(f: UserFault) -> ! {
    let (comm, pid) = {
        let me = current();
        (me.comm(), me.pid)
    };
    pr_info!("{}[{}]: unhandled exception: {}", comm, pid, f);
    pr_info!("pc : {:016x}", f.pc);
    pr_info!("lr : {:016x}", f.lr);
    pr_info!("sp : {:016x}", f.sp);
    do_exit(signal_status(f.signal))
}
