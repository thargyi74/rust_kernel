// SPDX-License-Identifier: GPL-2.0-only
//! What a file is, apart from its name and from who has it open. Linux
//! counterpart: `struct inode` (`include/linux/fs.h:762-858`) and
//! `fs/inode.c`, cut down: a number, a mode, a link count and the contents.

use crate::fs::proc::ProcNode;
use crate::fs::ramfs::{Directory, ScratchFile};
use foundation::sync::SpinLock;
use klib::uapi::stat::{S_IFDIR, S_IFMT, Stat, encode_dev};

/// The next inode number (`get_next_ino`, `inode.c:1130`). A counter, never
/// an address, which would tell a program where kernel memory is (M6 plan,
/// Decision 17). A leaf lock.
static NEXT_INO: SpinLock<u64> = SpinLock::new(1);

/// `st_dev`: the numbers of the file systems. Pipes have 0.
const RAMFS_DEV: u64 = 1;
const PROC_DEV: u64 = 2;

/// A file of any type. An `Arc<Inode>` keeps it alive: a directory entry
/// holds one, and so does each open file.
pub struct Inode {
    /// The inode number: never 0, and never used for two files. The root is 1.
    pub ino: u64,
    /// The type bits (`S_IFMT`) and the permission bits.
    pub mode: u32,
    /// How many names a file has; not used for a directory. A leaf lock: two
    /// CPUs may remove two names of one file at once.
    links: SpinLock<u32>,
    pub kind: InodeKind,
}

/// What each type of file holds.
pub enum InodeKind {
    Dir(Directory),
    File(FileData),
    CharDev { major: u32, minor: u32 },
    /// Something in `/proc`.
    Proc(ProcNode),
}

/// Where a regular file's bytes are.
pub enum FileData {
    /// In the archive built into the kernel: borrowed, and never changed.
    Archive(&'static [u8]),
    /// In memory of its own: a file that a program created.
    Scratch(ScratchFile),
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
        Inode::with_ino(ino, mode, kind)
    }

    /// The same with the number `ino`, for `/proc`, which has numbers of its own.
    pub fn with_ino(ino: u64, mode: u32, kind: InodeKind) -> Inode {
        Inode { ino, mode, links: SpinLock::new(1), kind }
    }

    /// The link count: the number of names of a file, 0 once it is unlinked.
    /// A directory counts in its own way ([`Directory::nlink`]).
    pub fn nlink(&self) -> u32 {
        match &self.kind {
            InodeKind::Dir(d) => d.nlink(),
            InodeKind::Proc(node) => node.nlink(),
            _ => *self.links.lock(),
        }
    }

    /// This file has one more name (`inc_nlink`).
    pub(crate) fn inc_nlink(&self) {
        *self.links.lock() += 1;
    }

    /// One name of this file is gone (`drop_nlink`).
    pub(crate) fn drop_nlink(&self) {
        *self.links.lock() -= 1;
    }

    /// What `stat` tells about the file (`generic_fillattr`,
    /// `fs/stat.c:82-116`).
    pub fn stat(&self) -> Stat {
        let rdev = match &self.kind {
            InodeKind::CharDev { major, minor } => encode_dev(*major, *minor),
            _ => 0,
        };
        let dev = if let InodeKind::Proc(_) = self.kind { PROC_DEV } else { RAMFS_DEV };
        let (nlink, size) = (self.nlink(), self.size() as i64);
        Stat { dev, ino: self.ino, mode: self.mode, nlink, rdev, size }
    }

    /// How many bytes a regular file has; 0 for all others (`i_size_read`), and
    /// also in `/proc`, where nobody knows it before a read.
    pub fn size(&self) -> u64 {
        match &self.kind {
            InodeKind::File(FileData::Archive(bytes)) => bytes.len() as u64,
            InodeKind::File(FileData::Scratch(file)) => file.data.lock().size() as u64,
            _ => 0,
        }
    }

    /// `S_ISDIR`.
    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
}
