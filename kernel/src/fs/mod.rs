// SPDX-License-Identifier: GPL-2.0-only
//! Files. Linux counterpart: `fs/`. There are two file systems: a tree in memory
//! that is unpacked from the archive built into the kernel, and `/proc` in it.

pub mod binfmt_elf;
pub mod char_dev;
pub mod dcache;
pub mod exec;
pub mod fcntl;
pub mod file;
pub mod file_table;
pub mod inode;
pub mod ioctl;
pub mod namei;
pub mod open;
pub mod pipe;
pub mod proc;
pub mod ramfs;
pub mod read_write;
pub mod readdir;
pub mod select;
pub mod selftest;
pub mod stat;
