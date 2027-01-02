// SPDX-License-Identifier: GPL-2.0-only
//! x86-64 data formats. Linux counterpart: `arch/x86/include/asm/`.

pub mod cpuid;
pub mod desc;
pub mod fault;
pub mod fp;
pub mod layout;
pub mod pgtable;
pub mod start_info;
pub mod syscall;
pub mod uapi;

pub use pgtable::Pte;

/// `e_machine` of a program for this CPU (`EM_X86_64`, `elf-em.h:31`).
pub const ELF_MACHINE: u16 = 62;
