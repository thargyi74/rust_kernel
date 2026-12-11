// SPDX-License-Identifier: GPL-2.0-only
//! Virtual memory areas of a user address space. Linux counterpart:
//! `include/linux/mm_types.h` (`struct vm_area_struct`) and the VMA
//! lookup in `mm/mmap.c`.

/// What a user mapping allows (Linux `VM_READ`, `VM_WRITE`, `VM_EXEC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Prot {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
}
