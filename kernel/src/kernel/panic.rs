// SPDX-License-Identifier: GPL-2.0-only
//! Kernel panic. Linux counterpart: `vpanic()` in `kernel/panic.c`, whose
//! banner lines we print word for word.

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use foundation::smp::{online, stop_other_cpus, this_cpu};

/// Set by the first panic, so a panic inside the handler (say, in a
/// `Display` it prints) powers off instead of recursing until the stack
/// overflows. Linux: the `panic_cpu` check in `vpanic`.
///
/// Only the CPU that has the claim (`foundation::smp::claim_panic`) gets
/// this far, so a plain load and store are enough. They must be plain: the
/// handler also runs with the MMU off (the `panic` and `el2` scenarios),
/// where read-modify-write atomics are unreliable on real hardware. QEMU
/// runs them anyway, so `cargo xtask test` checks the disassembly instead.
static PANICKING: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    // First, as `vpanic` does (`kernel/panic.c:600`): once the tick runs, an
    // interrupt must not run in the middle of the report.
    foundation::irq::local_irq_disable();
    // One CPU reports (`panic.c:617-631`). Another one that panics too stops
    // in here.
    foundation::smp::claim_panic();
    if PANICKING.load(Relaxed) {
        foundation::console::write_str("rust_kernel: recursive panic, powering off\n");
        foundation::power::power_off();
    }
    PANICKING.store(true, Relaxed);
    // As `panic_other_cpus_shutdown` (`panic.c:551`), but before the report,
    // so that nothing gets in between and nothing comes after it.
    if !online().without(this_cpu()).is_empty() {
        crate::pr_emerg!("SMP: stopping secondary CPUs");
        let left = stop_other_cpus();
        foundation::console::end_message_of_stopped_cpu();
        if !left.is_empty() {
            crate::pr_emerg!("SMP: failed to stop secondary CPUs {}", left);
        }
    }
    crate::pr_emerg!("Kernel panic - not syncing: {}", info.message());
    if let Some(location) = info.location() {
        crate::pr_emerg!("  at {}:{}", location.file(), location.line());
    }
    crate::pr_emerg!("---[ end Kernel panic - not syncing: {} ]---", info.message());
    // Linux spins or reboots here; in QEMU, powering off ends the run at once.
    foundation::power::power_off()
}
