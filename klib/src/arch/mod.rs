// SPDX-License-Identifier: GPL-2.0-only
//! Pure CPU data formats: descriptor bits, register values and table
//! builders, with no hardware access, so they are tested on the host.
//! Linux counterpart: the data parts of `arch/`.

pub mod aarch64;
pub mod x86_64;

/// The architecture that the kernel is built for. All of them have the same
/// names inside. Code outside `arch` uses only this one.
///
/// On a host it is always ARM64, whatever the host is, so that the tests give
/// the same result everywhere. Every address that is canonical on x86-64 is
/// canonical on ARM64 too, so tests of the others can use the shared code.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub use aarch64 as native;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub use x86_64 as native;
