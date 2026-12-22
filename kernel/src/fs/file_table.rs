// SPDX-License-Identifier: GPL-2.0-only
//! Open files. Linux counterpart: `struct file` (`include/linux/fs.h:1255-1296`),
//! `struct file_operations`, and `fs/file_table.c`, which counts them.

use crate::fs::inode::Inode;
use alloc::boxed::Box;
use alloc::sync::Arc;
use foundation::sync::SpinLock;
use foundation::uaccess::UserPtr;
use klib::uapi::errno::ENFILE;

/// The most open files in the whole system (Linux `files_stat.max_files`).
pub const NR_FILE_MAX: usize = 1024;

/// How many `File`s exist. A leaf lock.
static NR_FILES: SpinLock<usize> = SpinLock::new(0);

/// How many files are open in the whole system.
pub fn nr_files() -> usize {
    *NR_FILES.lock()
}

/// What each type of open file does (Linux `struct file_operations`). A
/// file's `release` is the `Drop` of the type.
///
/// The caller, `fs::read_write`, has checked the access mode, and that
/// `[buf, buf + count)` lies in user space. Each call returns the bytes
/// moved, or a negative errno if it moved none.
pub trait FileOps: Send + Sync {
    fn read(&self, file: &File, buf: UserPtr, count: usize) -> Result<usize, i64>;
    fn write(&self, file: &File, buf: UserPtr, count: usize) -> Result<usize, i64>;
}

/// One `open` of a file. Every fd that `dup3` or `fork` made from it shares
/// it, with its position. Its last `Arc` must go with no lock held: the end
/// of a pipe wakes tasks when it is dropped.
pub struct File {
    readable: bool,
    writable: bool,
    nonblock: bool,
    /// Where the next read or write starts. Never held across a user copy:
    /// it is read before the copy and written after it, and nothing runs in
    /// between on the one CPU (M5 plan, Decision 10; M7 needs a sleeping
    /// lock).
    pos: SpinLock<u64>,
    /// `None` for the end of a pipe.
    inode: Option<Arc<Inode>>,
    ops: Box<dyn FileOps>,
}

impl File {
    /// A new open file at position 0. `-ENFILE` if there are `NR_FILE_MAX`
    /// already (`alloc_empty_file`, `file_table.c:243-283`).
    pub fn new(
        ops: Box<dyn FileOps>,
        readable: bool,
        writable: bool,
        nonblock: bool,
        inode: Option<Arc<Inode>>,
    ) -> Result<Arc<File>, i64> {
        {
            let mut n = NR_FILES.lock();
            if *n >= NR_FILE_MAX {
                return Err(-ENFILE);
            }
            *n += 1;
        }
        Ok(Arc::new(File { readable, writable, nonblock, pos: SpinLock::new(0), inode, ops }))
    }

    /// Opened for reading (`FMODE_READ`).
    pub fn readable(&self) -> bool {
        self.readable
    }

    /// Opened for writing (`FMODE_WRITE`).
    pub fn writable(&self) -> bool {
        self.writable
    }

    /// Opened with `O_NONBLOCK`.
    pub fn nonblock(&self) -> bool {
        self.nonblock
    }

    pub fn inode(&self) -> Option<&Arc<Inode>> {
        self.inode.as_ref()
    }

    pub fn pos(&self) -> u64 {
        *self.pos.lock()
    }

    pub fn set_pos(&self, pos: u64) {
        *self.pos.lock() = pos;
    }

    pub fn ops(&self) -> &dyn FileOps {
        &*self.ops
    }
}

impl Drop for File {
    fn drop(&mut self) {
        *NR_FILES.lock() -= 1;
    }
}
