// SPDX-License-Identifier: GPL-2.0-only
//! From assembly to Rust: build `BootInfo` and call the kernel. Linux
//! counterpart: `xen_prepare_pvh` (`arch/x86/platform/pvh/enlighten.c`) and
//! `x86_64_start_kernel` (`arch/x86/kernel/head64.c`).

use klib::mm::addr::PhysAddr;

/// What the bootloader passed. Only this file makes one, and its field is
/// private, so it always describes the real machine.
#[derive(Debug)]
pub struct BootInfo {
    /// Where PVH's start info is, in the first 4 GiB.
    pub(super) start_info: PhysAddr,
}

unsafe extern "Rust" {
    /// Defined exactly once, in `vmlinux`, by `foundation::entry!`.
    fn __kernel_main(info: BootInfo) -> !;
}

/// Called from `head.rs` in 64-bit mode, at the linked address, with a good
/// stack, a cleared .bss and the early page tables.
#[unsafe(no_mangle)]
extern "C" fn __rust_boot(start_info: u32) -> ! {
    // First of all, so that any fault from here on is reported, and is no
    // silent reset.
    super::desc::init_boot_cpu();
    let info = BootInfo { start_info: PhysAddr::new(u64::from(start_info)) };
    // SAFETY: `foundation::entry!` in vmlinux defines `__kernel_main` with
    // exactly this signature; the link fails if it is missing.
    unsafe { __kernel_main(info) }
}
