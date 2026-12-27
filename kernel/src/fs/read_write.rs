// SPDX-License-Identifier: GPL-2.0-only
//! `read`, `write` and `writev`. Linux counterparts: `fs/read_write.c`, and
//! `import_iovec` in `lib/iov_iter.c`.

use crate::fs::file::fget;
use crate::fs::file_table::File;
use alloc::sync::Arc;
use foundation::uaccess::{UserPtr, access_ok, copy_from_user};
use klib::uapi::errno::{EBADF, EFAULT, EINVAL};
use klib::uapi::limits::{PIPE_BUF, UIO_MAXIOV};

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
    let _pos = file.lock_pos();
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
    let file = writable_file(fd)?;
    let _pos = file.lock_pos();
    let _turn = file.lock_write();
    vfs_write(&file, buf, count)
}

/// The open file of `fd`; `-EBADF` if it is not open for writing.
fn writable_file(fd: u32) -> Result<Arc<File>, i64> {
    let file = fget(fd)?;
    if file.writable() { Ok(file) } else { Err(-EBADF) }
}

fn vfs_write(file: &File, buf: u64, count: u64) -> Result<usize, i64> {
    if !access_ok(buf, count) {
        return Err(-EFAULT);
    }
    file.ops().write(file, UserPtr(buf), count.min(MAX_RW_COUNT) as usize)
}

/// `writev(fd, vec, vlen)` (`do_writev` and `vfs_writev`,
/// `read_write.c:1029-1113`): writes the `vlen` pieces that the `struct
/// iovec`s at `vec` name, one after the other, and returns the bytes written.
/// It stops at the first piece that is not written whole; an error counts
/// only if nothing was written. `-EINVAL` for more than `UIO_MAXIOV` pieces
/// or a length above `i64::MAX`, before anything is written.
///
/// Into a pipe, at most `PIPE_BUF` bytes in all go in as one record (M6 plan,
/// Decision 16): with a bad piece, or with no room and `O_NONBLOCK`, nothing
/// is written.
pub fn sys_writev(fd: u32, vec: u64, vlen: u64) -> i64 {
    match do_writev(fd, vec, vlen) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_writev(fd: u32, vec: u64, vlen: u64) -> Result<usize, i64> {
    let file = writable_file(fd)?;
    // For all pieces together.
    let _pos = file.lock_pos();
    let _turn = file.lock_write();
    if vlen > UIO_MAXIOV {
        return Err(-EINVAL);
    }
    let mut total = 0u64;
    for i in 0..vlen {
        total = total.saturating_add(iovec(vec, i)?.1);
    }
    if total == 0 {
        return Ok(0);
    }
    if total <= PIPE_BUF as u64 && file.ops().write_record(&file, &[]).is_some() {
        return write_one_record(&file, vec, vlen);
    }
    let mut left = total.min(MAX_RW_COUNT);
    let mut done = 0;
    for i in 0..vlen {
        let written = iovec(vec, i).and_then(|(base, len)| {
            let len = len.min(left);
            if len == 0 { Ok((0, 0)) } else { vfs_write(&file, base, len).map(|n| (n, len)) }
        });
        match written {
            Ok((n, len)) => {
                done += n;
                left -= n as u64;
                if (n as u64) < len {
                    break;
                }
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done)
}

/// The address and the length in entry `i` of the array at `vec`
/// (`copy_iovec_from_user`, `iov_iter.c:1272-1302`).
fn iovec(vec: u64, i: u64) -> Result<(u64, u64), i64> {
    let mut entry = [0; 16];
    let at = UserPtr(vec).checked_add(i * 16).ok_or(-EFAULT)?;
    copy_from_user(&mut entry, at).map_err(|_| -EFAULT)?;
    let ([base, len], _) = entry.as_chunks::<8>() else { return Err(-EFAULT) };
    let (base, len) = (u64::from_le_bytes(*base), u64::from_le_bytes(*len));
    // `ssize_t` cannot hold it.
    if i64::try_from(len).is_err() { Err(-EINVAL) } else { Ok((base, len)) }
}

/// Collects all pieces in one buffer and writes them as one record.
fn write_one_record(file: &File, vec: u64, vlen: u64) -> Result<usize, i64> {
    let mut record = [0; PIPE_BUF];
    let mut used = 0usize;
    for i in 0..vlen {
        let (base, len) = iovec(vec, i)?;
        if len == 0 {
            continue;
        }
        // The entry is read a second time, so the first sum proves nothing.
        let end = usize::try_from(len).ok().and_then(|len| used.checked_add(len));
        let piece = end.and_then(|end| record.get_mut(used..end)).ok_or(-EINVAL)?;
        copy_from_user(piece, UserPtr(base)).map_err(|_| -EFAULT)?;
        used += len as usize;
    }
    file.ops().write_record(file, &record[..used]).unwrap_or(Err(-EINVAL))
}
