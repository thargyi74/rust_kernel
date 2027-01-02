// SPDX-License-Identifier: GPL-2.0-only
//! What the kernel learns at boot, and how `vmlinux` names its entry point.
//! Linux counterpart: the boot arguments saved by `preserve_boot_args`
//! (`arch/arm64/kernel/head.S:170`) and `__fdt_pointer` (`arch/arm64/kernel/setup.c:61`).

/// Facts collected by the architecture's boot code before the kernel runs.
/// Only `foundation` can make one. `platform::Platform::probe` reads it.
pub use crate::arch::BootInfo;

/// Declares the kernel's entry function. Use it exactly once, in `vmlinux`:
///
/// ```ignore
/// foundation::entry!(kernel::init::main::start_kernel);
/// ```
///
/// The function must have type `fn(&BootInfo) -> !`.
#[macro_export]
macro_rules! entry {
    ($path:path) => {
        /// Called by `foundation` once the CPU has a stack and .bss is zeroed.
        #[unsafe(no_mangle)]
        fn __kernel_main(info: $crate::boot::BootInfo) -> ! {
            let f: fn(&$crate::boot::BootInfo) -> ! = $path;
            f(&info)
        }
    };
}
