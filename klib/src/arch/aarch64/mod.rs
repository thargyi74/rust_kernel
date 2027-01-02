// SPDX-License-Identifier: GPL-2.0-only
//! ARM64 data formats. Linux counterpart: `arch/arm64/include/asm/`.

pub mod esr;
pub mod extable;
pub mod fp;
pub mod layout;
pub mod pgtable;
pub mod signal;
pub mod smp;
pub mod syscall;
mod syscall_names;
pub mod uapi;

pub use pgtable::Pte;

/// `e_machine` of a program for this CPU (`EM_AARCH64`, `elf-em.h:46`).
pub const ELF_MACHINE: u16 = 183;
