// SPDX-License-Identifier: GPL-2.0-only
//! What a file is, apart from its name and from who has it open. Linux
//! counterpart: `struct inode` (`include/linux/fs.h:762-858`) and
//! `fs/inode.c`, cut down: a mode and the contents.

use crate::fs::ramfs::{Directory, ScratchData};
use foundation::sync::SpinLock;
use klib::uapi::stat::{S_IFDIR, S_IFMT};

/// A file of any type. An `Arc<Inode>` keeps it alive: a directory entry
/// holds one, and so does each open file.
pub struct Inode {
    /// The type bits (`S_IFMT`) and the permission bits.
    pub mode: u32,
    pub kind: InodeKind,
}

/// What each type of file holds.
pub enum InodeKind {
    Dir(Directory),
    File(FileData),
    CharDev { major: u32, minor: u32 },
}

/// Where a regular file's bytes are.
pub enum FileData {
    /// In the archive built into the kernel: borrowed, and never changed.
    Archive(&'static [u8]),
    /// In memory of its own: a file that a program created. A leaf lock,
    /// never held across a user copy.
    Scratch(SpinLock<ScratchData>),
}

impl Inode {
    /// `S_ISDIR`.
    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
}
