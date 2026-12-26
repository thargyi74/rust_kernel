// SPDX-License-Identifier: GPL-2.0-only
//! CPU-specific code. Each architecture lives in its own folder and provides
//! the same small set of items; generic code only ever uses this module, never
//! `#[cfg(target_arch)]` (Linux: `arch/<arch>/` behind `asm/` headers).

#[cfg(all(target_arch = "aarch64", target_os = "none"))]
mod aarch64;
#[cfg(all(target_arch = "aarch64", target_os = "none"))]
use aarch64 as imp;

#[cfg(not(all(target_arch = "aarch64", target_os = "none")))]
compile_error!("foundation supports only bare-metal aarch64 so far (build it through `cargo xtask`)");

/// Name of the CPU architecture this kernel was built for.
pub const NAME: &str = imp::NAME;

pub use imp::read_id_aa64mmfr1;

pub(crate) use imp::{enable_paging, halt, image_layout, mmu_enabled, system_off, this_cpu};
pub(crate) use imp::{irqs_disabled, local_irq_disable, local_irq_enable, local_irq_restore, local_irq_save, wfi};
pub(crate) use imp::{read_cntfrq, read_cntkctl, read_cntv_ctl, read_cntvct, write_cntkctl, write_cntv_ctl, write_cntv_cval};
pub(crate) use imp::{call_on_irq_stack, current_sp, flush_tlb_kernel_range, flush_tlb_user_page, pte_barrier, sync_icache};
pub(crate) use imp::{switch_ttbr0, table_publish_barrier};
pub(crate) use imp::{read_midr, read_mpidr, smp_rmb, smp_wmb, start_secondary};
pub(crate) use imp::{copy_from_user, copy_to_user};
pub(crate) use imp::{CpuContext, cpu_switch_to, kernel_thread_context, read_user_tls, tls_thread_switch, write_user_tls};
pub(crate) use imp::{fpsimd_load_state, fpsimd_save_state};
pub(crate) use imp::{NO_SYSCALL, PtRegs, fork_thread_context, start_thread, task_pt_regs};
#[cfg(feature = "test-hooks")]
pub(crate) use imp::breakpoint;
