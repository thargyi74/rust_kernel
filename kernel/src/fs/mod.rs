// SPDX-License-Identifier: GPL-2.0-only
//! Files. Linux counterpart: `fs/`. There is no file system yet: fds 0, 1
//! and 2 are the console, and exec finds programs in the files built into
//! the kernel.

pub mod binfmt_elf;
pub mod exec;
pub mod read_write;
