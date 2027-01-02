// SPDX-License-Identifier: GPL-2.0-only
//! CPU-specific code. Each architecture lives in its own folder and provides
//! the same small set of items; generic code only ever uses this module, never
//! `#[cfg(target_arch)]` (Linux: `arch/<arch>/` behind `asm/` headers).

#[cfg(all(target_arch = "aarch64", target_os = "none"))]
mod aarch64;
#[cfg(all(target_arch = "aarch64", target_os = "none"))]
use aarch64 as imp;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
mod x86_64;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use x86_64 as imp;

#[cfg(not(all(any(target_arch = "aarch64", target_arch = "x86_64"), target_os = "none")))]
compile_error!("foundation supports only bare-metal aarch64 and x86_64 (build it through `cargo xtask`)");

/// Name of the CPU architecture this kernel was built for.
pub const NAME: &str = imp::NAME;

pub use imp::{BootInfo, StartError, UserRegs};

pub(crate) use imp::{atomics_ready, halt, this_cpu};
pub(crate) use imp::{
    irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save, wait_for_interrupt,
};
pub(crate) use imp::{counter_rate, irqchip, platform, power, read_counter, rtc, timer, uart};
pub(crate) use imp::{
    MAX_DEVICES, TOP_LEVEL_IS_COPIED, device_ranges, devices_mapped, enable_paging, flush_tlb_kernel_range,
    flush_tlb_user_range, image_layout, image_to_phys, image_to_virt, init_user_root, kernel_tables_loaded,
    load_kernel_table, load_user_table, pte_barrier, sync_icache, table_publish_barrier,
};
pub(crate) use imp::{call_on_irq_stack, current_sp};
pub(crate) use imp::{cpu_model, hw_cpu_id, start_secondary};
pub(crate) use imp::{copy_from_user, copy_to_user};
pub(crate) use imp::{CpuContext, cpu_switch_to, kernel_thread_context, read_user_tls, tls_thread_switch, write_user_tls};
pub(crate) use imp::{fpsimd_load_state, fpsimd_save_state};
pub(crate) use imp::{FaultDetail, show_user_fault};
pub(crate) use imp::{PtRegs, fork_thread_context, start_thread, task_pt_regs};
#[cfg(feature = "test-hooks")]
pub(crate) use imp::testing;
