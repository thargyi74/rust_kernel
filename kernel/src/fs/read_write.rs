// SPDX-License-Identifier: GPL-2.0-only
//! `read` and `write`. Linux counterpart: `fs/read_write.c`.

use crate::fs::file::fget;
use foundation::uaccess::{UserPtr, access_ok};
use klib::uapi::errno::{EBADF, EFAULT};

/// The most bytes one call moves: `INT_MAX & PAGE_MASK`
/// (`include/linux/fs.h:2447`).
const MAX_RW_COUNT: u64 = 0x7fff_f000;

/// `read(fd, buf, count)` (`ksys_read` and `vfs_read`,
/// `read_write.c:554-583`): the bytes read, 0 at the end of the file.
/// `-EBADF` if `fd` is not open for reading; `-EFAULT` for a buffer that
/// `access_ok` refuses, before anything is read; then the file's own errors.
pub fn sys_read(fd: u32, buf: u64, count: u64) -> i64 {
    match do_read(fd, buf, count) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_read(fd: u32, buf: u64, count: u64) -> Result<usize, i64> {
    let file = fget(fd)?;
    if !file.readable() {
        return Err(-EBADF);
    }
    if !access_ok(buf, count) {
        return Err(-EFAULT);
    }
    file.ops().read(&file, UserPtr(buf), count.min(MAX_RW_COUNT) as usize)
}

/// `write(fd, buf, count)` (`ksys_write` and `vfs_write`,
/// `read_write.c:667-751`): the bytes written, with the same checks as
/// [`sys_read`].
pub fn sys_write(fd: u32, buf: u64, count: u64) -> i64 {
    match do_write(fd, buf, count) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_write(fd: u32, buf: u64, count: u64) -> Result<usize, i64> {
    let file = fget(fd)?;
    if !file.writable() {
        return Err(-EBADF);
    }
    if !access_ok(buf, count) {
        return Err(-EFAULT);
    }
    file.ops().write(&file, UserPtr(buf), count.min(MAX_RW_COUNT) as usize)
}
