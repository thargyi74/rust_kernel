// SPDX-License-Identifier: GPL-2.0-only
//! `read`, `write`, `readv`, `writev`, `lseek` and `sendfile`. Linux
//! counterparts: `fs/read_write.c`, and `import_iovec` in `lib/iov_iter.c`.

use crate::fs::file::fget;
use crate::fs::file_table::{File, lock_two};
use crate::kernel::sched::core::cond_resched;
use crate::kernel::signal::fatal_signal_pending;
use alloc::sync::Arc;
use alloc::vec::Vec;
use foundation::uaccess::{Dest, Source, UserPtr, access_ok, copy_from_user, get_user_u64, put_user_u64};
use klib::fs::seek::seek;
use klib::uapi::errno::{EAGAIN, EBADF, EFAULT, EINVAL, ENOMEM, ESPIPE};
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
    let file = readable_file(fd)?;
    let _pos = file.lock_pos();
    if !access_ok(buf, count) {
        return Err(-EFAULT);
    }
    file.ops().read(&file, &mut Dest::User(UserPtr(buf)), count.min(MAX_RW_COUNT) as usize)
}

/// The open file of `fd`; `-EBADF` if it is not open for reading.
fn readable_file(fd: u32) -> Result<Arc<File>, i64> {
    let file = fget(fd)?;
    if file.readable() { Ok(file) } else { Err(-EBADF) }
}

/// `readv(fd, vec, vlen)` (`do_readv` and `vfs_readv`, `read_write.c:991-1090`):
/// as [`sys_read`], into the `vlen` pieces that the `struct iovec`s at `vec`
/// name. It is **one** read: with fewer bytes there than room in the pieces it
/// returns, and does not wait for more. If a later piece is a bad address, it
/// returns what arrived before that one.
///
/// Before anything is read: `-EINVAL` for more than `UIO_MAXIOV` pieces or a
/// length above `i64::MAX`, `-EFAULT` for a piece that `access_ok` refuses,
/// `-ENOMEM` without memory for the list.
pub fn sys_readv(fd: u32, vec: u64, vlen: u64) -> i64 {
    match do_readv(fd, vec, vlen) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_readv(fd: u32, vec: u64, vlen: u64) -> Result<usize, i64> {
    let file = readable_file(fd)?;
    let _pos = file.lock_pos();
    if vlen > UIO_MAXIOV {
        return Err(-EINVAL);
    }
    let mut pieces = Vec::new();
    pieces.try_reserve_exact(vlen as usize).map_err(|_| -ENOMEM)?;
    let mut total = 0u64;
    for i in 0..vlen {
        let (base, len) = iovec(vec, i)?;
        if !access_ok(base, len) {
            return Err(-EFAULT);
        }
        pieces.push((UserPtr(base), len as usize));
        total = total.saturating_add(len);
    }
    if total == 0 {
        return Ok(0);
    }
    file.ops().read(&file, &mut Dest::Pieces(&pieces), total.min(MAX_RW_COUNT) as usize)
}

/// `lseek(fd, offset, whence)` (`ksys_lseek`, `read_write.c:395-410`): the new
/// position, which may be past the end of the file. The rules are
/// `klib::fs::seek`.
pub fn sys_lseek(fd: u32, offset: i64, whence: u32) -> i64 {
    match do_lseek(fd, offset, whence) {
        Ok(pos) => pos as i64,
        Err(e) => e,
    }
}

fn do_lseek(fd: u32, offset: i64, whence: u32) -> Result<u64, i64> {
    let file = fget(fd)?;
    let _pos = file.lock_pos();
    let pos = seek(file.ops().seek(), file.pos(), offset, whence)?;
    file.set_pos(pos);
    Ok(pos)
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
    file.ops().write(file, &Source::User(UserPtr(buf)), count.min(MAX_RW_COUNT) as usize)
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

/// `sendfile(out_fd, in_fd, offset, count)` (`do_sendfile`,
/// `read_write.c:1303-1395`): copies up to `count` bytes from one open file to
/// another, inside the kernel. It reads from the position at `offset`, which it
/// moves, or from the input's own position if `offset` is NULL. Returns the
/// bytes written; less than `count` at the end of the input, when the output has
/// no more room, or for a signal.
///
/// `-EBADF` if a file is not open for reading or for writing. The input must
/// have positions: else `-ESPIPE` with an `offset`, and `-EINVAL` without.
/// `-EINVAL` for a negative `offset` and for an output with `O_APPEND`
/// (`splice.c:1199`).
pub fn sys_sendfile(out_fd: u32, in_fd: u32, offset: u64, count: u64) -> i64 {
    let sent = if offset == 0 {
        do_sendfile(out_fd, in_fd, None, count)
    } else {
        let Ok(mut pos) = get_user_u64(UserPtr(offset)) else { return -EFAULT };
        let sent = do_sendfile(out_fd, in_fd, Some(&mut pos), count);
        // As in Linux, this error hides the result.
        if put_user_u64(UserPtr(offset), pos).is_err() {
            return -EFAULT;
        }
        sent
    };
    match sent {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

/// What one step of `sendfile` did.
enum Step {
    /// It wrote so many bytes, and there may be more.
    Sent(usize),
    /// It wrote so many bytes, maybe none, and there is no more to do: the input
    /// is at its end, or the output took only a part.
    Last(usize),
    /// The pipe has no room for so many bytes, and nothing was written.
    NoRoom(usize),
}

fn do_sendfile(out_fd: u32, in_fd: u32, mut offset: Option<&mut u64>, count: u64) -> Result<usize, i64> {
    let input = readable_file(in_fd)?;
    let has_positions = input.ops().read_at(0, &mut Dest::Kernel(&mut []), 0).is_some();
    if let Some(pos) = offset.as_deref() {
        if !has_positions {
            return Err(-ESPIPE);
        }
        if i64::try_from(*pos).is_err() {
            return Err(-EINVAL);
        }
    }
    let output = writable_file(out_fd)?;
    if !has_positions || output.append() {
        return Err(-EINVAL);
    }
    let count = count.min(MAX_RW_COUNT) as usize;
    let mut page = [0; PIPE_BUF];
    let mut done = 0;
    // Another program may move the input's position back all the time, so this
    // loop need not end soon by itself.
    while done < count && !fatal_signal_pending() {
        let chunk = &mut page[..(count - done).min(PIPE_BUF)];
        let error = match send_chunk(&input, &output, offset.as_deref_mut(), chunk) {
            Ok(Step::Sent(n)) => {
                done += n;
                cond_resched();
                continue;
            }
            Ok(Step::Last(n)) => return Ok(done + n),
            Ok(Step::NoRoom(_)) if output.nonblock() => -EAGAIN,
            // No lock is held here: who empties the pipe may first need the
            // input file.
            Ok(Step::NoRoom(n)) => match output.ops().wait_room(n) {
                Ok(()) => continue,
                Err(e) => e,
            },
            Err(e) => e,
        };
        return if done > 0 { Ok(done) } else { Err(error) };
    }
    Ok(done)
}

/// Copies the next chunk, as many bytes as `page` has, and moves the position:
/// `offset`, or the input's own. It is one step under the locks of both
/// positions, so programs that share an open file never copy a byte twice, and
/// lose none. The position moves by what was **written**.
fn send_chunk(
    input: &Arc<File>,
    output: &Arc<File>,
    offset: Option<&mut u64>,
    page: &mut [u8],
) -> Result<Step, i64> {
    let _positions = match &offset {
        None => lock_two(input, output),
        // The input's own position plays no part.
        Some(_) => (None, output.lock_pos()),
    };
    let _turn = output.lock_write();
    let pos = match &offset {
        None => input.pos(),
        Some(pos) => **pos,
    };
    let want = page.len();
    let read = input.ops().read_at(pos, &mut Dest::Kernel(&mut *page), want).unwrap_or(Err(-EINVAL))?;
    if read == 0 {
        return Ok(Step::Last(0));
    }
    let written = match output.ops().write_now(output, &Source::Kernel(&page[..read]), read) {
        Ok(n) => n,
        Err(e) if e == -EAGAIN => return Ok(Step::NoRoom(read)),
        Err(e) => return Err(e),
    };
    let next = pos + written as u64;
    match offset {
        None => input.set_pos(next),
        Some(pos) => *pos = next,
    }
    Ok(if written < read { Step::Last(written) } else { Step::Sent(written) })
}
