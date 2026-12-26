// SPDX-License-Identifier: GPL-2.0-only
//! `fcntl`. Linux counterpart: `fs/fcntl.c`, with `f_dupfd` from `fs/file.c`.

use crate::fs::file::fget;
use crate::kernel::sched::core::current;
use klib::uapi::errno::{EBADF, EINVAL};
use klib::uapi::fcntl::{
    F_DUPFD, F_DUPFD_CLOEXEC, F_GETFD, F_GETFL, F_SETFD, F_SETFL, FD_CLOEXEC, O_APPEND, O_NONBLOCK,
};

/// `fcntl(fd, cmd, arg)` (`do_fcntl`, `fcntl.c:447-574`), with six commands:
/// - `F_DUPFD` and `F_DUPFD_CLOEXEC`: a second fd, the lowest free one from
///   `arg` on. `-EINVAL` if no fd can be that high, `-EMFILE` if all are taken;
/// - `F_GETFD` and `F_SETFD`: the fd's close-on-exec bit;
/// - `F_GETFL` and `F_SETFL`: the open file's flags. Only `O_APPEND` and
///   `O_NONBLOCK` change; the others are ignored, as in Linux.
///
/// Any other command is `-EINVAL`.
pub fn sys_fcntl(fd: u32, cmd: u32, arg: u64) -> i64 {
    match do_fcntl(fd, cmd, arg) {
        Ok(v) => v,
        Err(e) => e,
    }
}

fn do_fcntl(fd: u32, cmd: u32, arg: u64) -> Result<i64, i64> {
    let file = fget(fd)?;
    // The argument of all six is an `int` (`fcntl.c:452`).
    let arg = arg as u32;
    let me = current();
    match cmd {
        // An error drops this `Arc` under the table's lock, but `fd` still
        // holds the file.
        F_DUPFD | F_DUPFD_CLOEXEC => {
            me.files.lock().alloc_from(arg, file, cmd == F_DUPFD_CLOEXEC).map(i64::from)
        }
        F_GETFD => me.files.lock().cloexec(fd).map(i64::from).ok_or(-EBADF),
        F_SETFD => {
            let set = me.files.lock().set_cloexec(fd, arg & FD_CLOEXEC != 0);
            if set { Ok(0) } else { Err(-EBADF) }
        }
        F_GETFL => Ok(i64::from(file.flags())),
        F_SETFL => {
            let has = |flag: i32| arg & flag as u32 != 0;
            file.set_flags(has(O_APPEND), has(O_NONBLOCK));
            Ok(0)
        }
        _ => Err(-EINVAL),
    }
}
