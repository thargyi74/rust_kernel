// SPDX-License-Identifier: GPL-2.0-only
//! Open files. Linux counterpart: `struct file` (`include/linux/fs.h:1255-1296`),
//! `struct file_operations`, and `fs/file_table.c`, which counts them.

use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::kernel::locking::mutex::{Mutex, MutexGuard};
use crate::kernel::task::Task;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::cmp::Ordering;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use foundation::sync::SpinLock;
use foundation::uaccess::{Dest, Source};
use klib::fs::open::OpenFlags;
use klib::fs::seek::Seek;
use klib::uapi::errno::{ENFILE, ENOTTY};
use klib::uapi::fcntl::{O_APPEND, O_LARGEFILE, O_NONBLOCK, O_RDONLY, O_RDWR, O_WRONLY};
use klib::uapi::poll::{POLLIN, POLLOUT};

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
/// The caller, `fs::read_write`, has checked the access mode, and that the
/// buffers lie in user space; `count` is their length. Each call returns the
/// bytes moved, or a negative errno if it moved none.
pub trait FileOps: Send + Sync {
    fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64>;
    fn write(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64>;

    /// Reads from `pos` on, and leaves the position of the open file alone, for
    /// `sendfile`. It never waits for another program. `None` means that this
    /// file has no positions; a caller can ask with a `count` of 0.
    fn read_at(&self, _pos: u64, _to: &mut Dest<'_>, _count: usize) -> Option<Result<usize, i64>> {
        None
    }

    /// What a position means here, for `lseek`.
    fn seek(&self) -> Seek {
        Seek::No
    }

    /// As [`write`](Self::write), but `-EAGAIN` in place of waiting for room,
    /// also without `O_NONBLOCK`. `sendfile` calls it with locks held.
    fn write_now(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> {
        self.write(file, from, count)
    }

    /// After an `-EAGAIN` from [`write_now`](Self::write_now): sleeps until
    /// `count` bytes fit, at most `PIPE_BUF`, or until nobody reads any more.
    /// `-ERESTARTSYS` for a signal.
    fn wait_room(&self, _count: usize) -> Result<(), i64> {
        Ok(())
    }

    /// Writes `bytes`, at most `PIPE_BUF` of them, whole or not at all, from
    /// kernel memory: `writev` uses it for a small write in several pieces
    /// (M6 plan, Decision 16). `None` means that this file has no records.
    /// Empty `bytes` write nothing, so a caller can ask with them.
    fn write_record(&self, _: &File, _: &[u8]) -> Option<Result<usize, i64>> {
        None
    }

    /// What can be done now without sleeping: `POLLIN`, `POLLOUT`, `POLLERR`
    /// and `POLLHUP`. A file that never makes anybody wait is always ready.
    fn poll(&self) -> u16 {
        POLLIN | POLLOUT
    }

    /// Puts `t`, the running task, into every queue whose waker makes
    /// [`poll`](Self::poll) give more. A waker empties its queue, so call it
    /// again before each sleep. `-ENOMEM` if there is no memory.
    fn poll_wait(&self, _t: &Arc<Task>) -> Result<(), i64> {
        Ok(())
    }

    /// Takes `t` out of those queues again.
    fn poll_unwait(&self, _t: &Arc<Task>) {}

    /// Request `cmd` with argument `arg`, which may be an address: the call's
    /// result, or `-ENOTTY` if this file does not know `cmd`.
    fn ioctl(&self, _: &File, _cmd: u32, _arg: u64) -> Result<i64, i64> {
        Err(-ENOTTY)
    }
}

/// One `open` of a file. Every fd that `dup3` or `fork` made from it shares
/// it, with its position. Its last `Arc` must go with no lock held: the end
/// of a pipe wakes tasks when it is dropped.
pub struct File {
    readable: bool,
    writable: bool,
    /// `O_NONBLOCK` and `O_APPEND`, which `fcntl` can change. Plain loads and
    /// stores.
    nonblock: AtomicBool,
    append: AtomicBool,
    /// Where the next read or write starts. This lock is never held across a
    /// user copy: the position is read before the copy and written after it.
    /// `pos_lock` keeps other calls out in between.
    pos: SpinLock<u64>,
    /// Held for the whole of a call that uses the position (Linux
    /// `f_pos_lock`).
    pos_lock: Mutex,
    /// `None` for the end of a pipe.
    inode: Option<Arc<Inode>>,
    ops: Box<dyn FileOps>,
}

impl File {
    /// A new open file at position 0, with the access mode, `O_NONBLOCK` and
    /// `O_APPEND` from `flags`. `-ENFILE` if there are `NR_FILE_MAX` already
    /// (`alloc_empty_file`, `file_table.c:243-283`).
    pub fn new(ops: Box<dyn FileOps>, flags: &OpenFlags, inode: Option<Arc<Inode>>) -> Result<Arc<File>, i64> {
        {
            let mut n = NR_FILES.lock();
            if *n >= NR_FILE_MAX {
                return Err(-ENFILE);
            }
            *n += 1;
        }
        Ok(Arc::new(File {
            readable: flags.read,
            writable: flags.write,
            nonblock: AtomicBool::new(flags.nonblock),
            append: AtomicBool::new(flags.append),
            pos: SpinLock::new(0),
            pos_lock: Mutex::new(),
            inode,
            ops,
        }))
    }

    /// Opened for reading (`FMODE_READ`).
    pub fn readable(&self) -> bool {
        self.readable
    }

    /// Opened for writing (`FMODE_WRITE`).
    pub fn writable(&self) -> bool {
        self.writable
    }

    /// `O_NONBLOCK`: a call gives `-EAGAIN` where it would sleep.
    pub fn nonblock(&self) -> bool {
        self.nonblock.load(Relaxed)
    }

    /// `O_APPEND`: every write goes to the end of the file.
    pub fn append(&self) -> bool {
        self.append.load(Relaxed)
    }

    /// Changes the two flags that can change (`setfl`, `fs/fcntl.c:39-90`).
    pub fn set_flags(&self, append: bool, nonblock: bool) {
        self.append.store(append, Relaxed);
        self.nonblock.store(nonblock, Relaxed);
    }

    /// Linux `f_flags`, for `F_GETFL`: the access mode and the flags. A 64-bit
    /// `openat` always sets `O_LARGEFILE` (`open.c:1437-1438`); `pipe2` does
    /// not.
    pub fn flags(&self) -> i32 {
        let access = match (self.readable, self.writable) {
            (true, true) => O_RDWR,
            (false, true) => O_WRONLY,
            _ => O_RDONLY,
        };
        let flag = |on: bool, bit: i32| if on { bit } else { 0 };
        access
            | flag(self.append(), O_APPEND)
            | flag(self.nonblock(), O_NONBLOCK)
            | flag(self.inode.is_some(), O_LARGEFILE)
    }

    pub fn inode(&self) -> Option<&Arc<Inode>> {
        self.inode.as_ref()
    }

    /// Keeps the position for one call, from before its first use to the end
    /// (`fdget_pos`, `fs/file.c:1252`): two tasks that share this file then
    /// never read the same bytes twice, or write over each other. Only
    /// regular files and directories have a position (`FMODE_ATOMIC_POS`,
    /// `open.c:963-965`). `None` for the others: a read of a terminal or of a
    /// pipe may take for ever, and must not keep a writer out.
    pub fn lock_pos(&self) -> Option<MutexGuard<'_>> {
        match &self.inode.as_ref()?.kind {
            InodeKind::File(_) | InodeKind::Dir(_) | InodeKind::Proc(_) => Some(self.pos_lock.lock()),
            InodeKind::CharDev { .. } => None,
        }
    }

    /// Keeps all other writers out of the file for one call, also those that
    /// opened it themselves ([`ScratchFile::write_turn`]). Take it after
    /// [`lock_pos`](File::lock_pos). `None` for a file that is no scratch file.
    ///
    /// [`ScratchFile::write_turn`]: crate::fs::ramfs::ScratchFile::write_turn
    pub fn lock_write(&self) -> Option<MutexGuard<'_>> {
        match &self.inode.as_ref()?.kind {
            InodeKind::File(FileData::Scratch(file)) => Some(file.write_turn.lock()),
            _ => None,
        }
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

/// The position locks of two open files, for `sendfile`: `a`'s and `b`'s, as
/// [`File::lock_pos`] gives them. The one at the lower address comes first, so
/// two programs that copy in opposite directions never wait for each other. If
/// both are the same open file, its one lock comes back as `a`'s.
pub fn lock_two<'a>(a: &'a Arc<File>, b: &'a Arc<File>) -> (Option<MutexGuard<'a>>, Option<MutexGuard<'a>>) {
    match Arc::as_ptr(a).cmp(&Arc::as_ptr(b)) {
        Ordering::Equal => (a.lock_pos(), None),
        Ordering::Less => {
            let a = a.lock_pos();
            (a, b.lock_pos())
        }
        Ordering::Greater => {
            let b = b.lock_pos();
            (a.lock_pos(), b)
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        *NR_FILES.lock() -= 1;
    }
}
