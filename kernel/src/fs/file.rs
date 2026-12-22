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
use klib::uapi::errno::EBADF;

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

/// A copy of `task`'s table for its new child: the same open files
/// (`dup_fd`, `file.c:383-472`).
pub fn dup_fd(task: &Task) -> FdTable<Arc<File>> {
    task.files.lock().fork_copy()
}
