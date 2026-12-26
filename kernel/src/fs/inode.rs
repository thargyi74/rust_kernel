// SPDX-License-Identifier: GPL-2.0-only
//! What a file is, apart from its name and from who has it open. Linux
//! counterpart: `struct inode` (`include/linux/fs.h:762-858`) and
//! `fs/inode.c`, cut down: a number, a mode, a link count and the contents.

use crate::fs::ramfs::{Directory, ScratchData};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use foundation::sync::SpinLock;
use klib::uapi::stat::{S_IFDIR, S_IFMT, Stat, encode_dev};

/// The next inode number (`get_next_ino`, `inode.c:1130`). A counter, never
/// an address, which would tell a program where kernel memory is (M6 plan,
/// Decision 17). A leaf lock.
static NEXT_INO: SpinLock<u64> = SpinLock::new(1);

/// `st_dev`: the number of the one file system. Pipes have 0.
const RAMFS_DEV: u64 = 1;

/// A file of any type. An `Arc<Inode>` keeps it alive: a directory entry
/// holds one, and so does each open file.
pub struct Inode {
    /// The inode number: never 0, and never used twice. The root is 1.
    pub ino: u64,
    /// The type bits (`S_IFMT`) and the permission bits.
    pub mode: u32,
    /// How many names a file has; not used for a directory. A plain load and
    /// store: nothing runs in between on the one CPU.
    links: AtomicU32,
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
    /// A new file with the next inode number and one name.
    pub fn new(mode: u32, kind: InodeKind) -> Inode {
        let ino = {
            let mut next = NEXT_INO.lock();
            let ino = *next;
            *next += 1;
            ino
        };
        Inode { ino, mode, links: AtomicU32::new(1), kind }
    }

    /// The link count: the number of names of a file, 0 once it is unlinked.
    /// A directory has its own name, its `.`, and the `..` of each directory
    /// in it.
    pub fn nlink(&self) -> u32 {
        match &self.kind {
            InodeKind::Dir(d) => 2 + d.subdirectories(),
            _ => self.links.load(Relaxed),
        }
    }

    /// This file has one more name (`inc_nlink`).
    pub(crate) fn inc_nlink(&self) {
        self.links.store(self.links.load(Relaxed) + 1, Relaxed);
    }

    /// One name of this file is gone (`drop_nlink`).
    pub(crate) fn drop_nlink(&self) {
        self.links.store(self.links.load(Relaxed) - 1, Relaxed);
    }

    /// What `stat` tells about the file (`generic_fillattr`,
    /// `fs/stat.c:82-116`).
    pub fn stat(&self) -> Stat {
        let (rdev, size) = match &self.kind {
            InodeKind::Dir(_) => (0, 0),
            InodeKind::File(FileData::Archive(bytes)) => (0, bytes.len()),
            InodeKind::File(FileData::Scratch(data)) => (0, data.lock().size()),
            InodeKind::CharDev { major, minor } => (encode_dev(*major, *minor), 0),
        };
        Stat { dev: RAMFS_DEV, ino: self.ino, mode: self.mode, nlink: self.nlink(), rdev, size: size as i64 }
    }

    /// `S_ISDIR`.
    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
}
