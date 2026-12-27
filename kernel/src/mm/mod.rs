// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `mm/`.

pub mod memblock;
pub mod memory;
pub mod mm_init;
pub mod mmap;
#[cfg(feature = "test-smp-reserve")]
pub mod reserve_test;
pub mod selftest;
