// SPDX-License-Identifier: GPL-2.0-only
//! The running task's file descriptors. Linux counterpart: `fs/file.c` and
//! `include/linux/file.h`. Which fd is which slot is `klib::fs::fdtable`.
//!
//! A task's `files` is a leaf lock. A file that leaves a table is dropped
//! after the guard: its last drop can take other locks and wake a task.

use crate::fs::file_table::File;
use crate::kernel::sched::core::current;
use crate::kernel::task::Task;
use alloc::sync::Arc;
use klib::fs::fdtable::FdTable;
use klib::uapi::errno::{EBADF, EINVAL};
use klib::uapi::fcntl::O_CLOEXEC;

/// The open file of `fd` in the running task; `-EBADF` if there is none
/// (`fget`, `file.c:1110`).
pub fn fget(fd: u32) -> Result<Arc<File>, i64> {
    current().files.lock().get(fd).cloned().ok_or(-EBADF)
}

/// Frees `fd` in the running task and drops its file; `-EBADF` if there is
/// none (`close_fd`, `file.c:733`).
pub fn close_fd(fd: u32) -> Result<(), i64> {
    let file = current().files.lock().close(fd);
    file.map(drop).ok_or(-EBADF)
}

/// A free fd of the running task that a call has taken but not filled yet.
/// If the call fails, dropping this gives the fd back (Linux `FD_PREPARE`,
/// `include/linux/file.h:162-253`).
pub struct FdReservation {
    fd: u32,
}

/// Takes the lowest free fd; `-EMFILE` if there is none
/// (`get_unused_fd_flags`).
pub fn get_unused_fd() -> Result<FdReservation, i64> {
    let fd = current().files.lock().reserve()?;
    Ok(FdReservation { fd })
}

impl FdReservation {
    pub fn fd(&self) -> u32 {
        self.fd
    }

    /// Makes the fd refer to `file` (`fd_install`).
    pub fn install(self, file: Arc<File>, cloexec: bool) {
        current().files.lock().install(self.fd, file, cloexec);
        // The slot is no longer a reservation, so `drop` must not free it.
        core::mem::forget(self);
    }
}

impl Drop for FdReservation {
    /// `put_unused_fd`.
    fn drop(&mut self) {
        current().files.lock().unreserve(self.fd);
    }
}

/// `dup3(oldfd, newfd, flags)` (`ksys_dup3`, `file.c:1423-1460`): makes
/// `newfd` a second fd for `oldfd`'s file, closing what it was, and returns
/// it. `-EINVAL` for a flag other than `O_CLOEXEC`, or if the two are equal.
pub fn sys_dup3(oldfd: u32, newfd: u32, flags: i32) -> i64 {
    if flags & !O_CLOEXEC != 0 {
        return -EINVAL;
    }
    let displaced = current().files.lock().dup3(oldfd, newfd, flags & O_CLOEXEC != 0);
    // The guard is gone, so the file `newfd` had can be dropped.
    match displaced {
        Ok(_) => i64::from(newfd),
        Err(e) => e,
    }
}

/// A copy of `task`'s table for its new child: the same open files
/// (`dup_fd`, `file.c:383-472`).
pub fn dup_fd(task: &Task) -> FdTable<Arc<File>> {
    task.files.lock().fork_copy()
}

/// Closes every fd of `task`, which is exiting (`exit_files`,
/// `file.c:474-528`).
pub fn exit_files(task: &Task) {
    let files = core::mem::take(&mut *task.files.lock());
    // After the guard.
    drop(files);
}

/// Closes the close-on-exec fds of `task`, once its `execve` can no longer
/// fail (`file.c:890-924`).
pub fn do_close_on_exec(task: &Task) {
    let files = task.files.lock().take_cloexec();
    // After the guard.
    drop(files);
}
