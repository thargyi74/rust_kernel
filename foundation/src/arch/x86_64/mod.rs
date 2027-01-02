// SPDX-License-Identifier: GPL-2.0-only
//! x86-64. Linux counterpart: `arch/x86/`.

pub(crate) mod acpi;
mod boot;
mod cpu;
mod desc;
mod entry;
mod head;
mod irqflags;
mod later;
mod paging;
pub(crate) mod platform;
#[cfg(feature = "test-hooks")]
pub(crate) mod testing;
mod traps;
pub(crate) mod uart;

use core::arch::asm;

pub(crate) use acpi as power;
pub use boot::BootInfo;
pub(crate) use cpu::{cpu_model, hw_cpu_id, this_cpu};
pub(crate) use entry::{PtRegs, current_sp};
pub(crate) use irqflags::{
    irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save, wait_for_interrupt,
};
pub use later::{StartError, UserRegs};
pub(crate) use later::{
    CpuContext, FaultDetail, call_on_irq_stack, copy_from_user, copy_to_user, counter_rate, cpu_switch_to,
    fork_thread_context, fpsimd_load_state, fpsimd_save_state, irqchip, kernel_thread_context, read_counter, read_user_tls,
    rtc, show_user_fault, start_secondary, start_thread, task_pt_regs, timer, tls_thread_switch, write_user_tls,
};
pub(crate) use paging::{
    MAX_DEVICES, TOP_LEVEL_IS_COPIED, device_ranges, devices_mapped, enable_paging, flush_tlb_kernel_range,
    flush_tlb_user_range, image_layout, image_to_phys, image_to_virt, init_user_root, kernel_tables_loaded,
    load_kernel_table, load_user_table, pte_barrier, sync_icache, table_publish_barrier,
};

pub const NAME: &str = "x86_64";

/// Whether read-modify-write atomics can be trusted: always. This CPU starts
/// with its caches on.
pub(crate) fn atomics_ready() -> bool {
    true
}

/// Stops this CPU for good (Linux `native_halt` in a loop, as
/// `stop_this_cpu` does, `arch/x86/kernel/process.c:822`).
pub(crate) fn halt() -> ! {
    loop {
        // SAFETY: with interrupts masked `hlt` waits forever, or until an NMI
        // comes, which is reported. It touches no memory.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
