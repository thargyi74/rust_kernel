// SPDX-License-Identifier: GPL-2.0-only
//! Files. Linux counterpart: `fs/`. There is one file system, a tree in
//! memory that is unpacked from the archive built into the kernel.

pub mod binfmt_elf;
pub mod exec;
pub mod inode;
pub mod namei;
pub mod ramfs;
pub mod read_write;
pub mod selftest;
