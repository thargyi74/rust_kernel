// SPDX-License-Identifier: GPL-2.0-only
//! Listing a directory. Linux counterpart: `fs/readdir.c`, with
//! `dcache_readdir` from `fs/libfs.c`.
//!
//! A position in a directory is 0 for `.`, 1 for `..`, and then an entry's
//! own number plus 2 (M6 plan, Decision 18). `/proc` has a rule of its own after
//! the first two (`klib::fs::proc::PID_POS`).

use crate::fs::file::fget;
use crate::fs::inode::{Inode, InodeKind};
use crate::fs::proc;
use crate::fs::ramfs::Ramfs;
use alloc::sync::Arc;
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::fs::path::Tree;
use klib::uapi::errno::{EFAULT, EINVAL, ENOENT, ENOTDIR};
use klib::uapi::stat::{DIRENT_MAX, dirent_type, dirent64};

/// The positions of `.` and `..`.
const DOTS: u64 = 2;

/// Puts the record at position `pos` of the directory `inode` into `out`, and
/// returns its length and the next position; `None` at the end
/// (`dir_emit_dots` and `dcache_readdir`).
fn record_at(inode: &Arc<Inode>, pos: u64, out: &mut [u8; DIRENT_MAX]) -> Option<(usize, u64)> {
    let (ino, name) = match pos {
        0 => (inode.ino, &b"."[..]),
        // The root is its own parent. The parent can be gone only if this
        // directory was removed a moment ago; then any answer will do.
        1 => (Ramfs.parent(inode).ok().flatten().map_or(inode.ino, |p| p.ino), &b".."[..]),
        _ => {
            return match &inode.kind {
                InodeKind::Dir(dir) => dir.record_from(pos - DOTS, DOTS, out),
                InodeKind::Proc(dir) => proc::record_from(dir, pos, out),
                _ => None,
            };
        }
    };
    Some((dirent64(ino, pos as i64 + 1, dirent_type(inode.mode), name, out), pos + 1))
}

/// `getdents64(fd, dirent, count)` (`readdir.c:389-418`): as many whole
/// records as fit in `count` bytes, from the directory's position on, and
/// returns their length; 0 at the end. `-ENOTDIR` for anything but a
/// directory, `-ENOENT` for one that was removed (`readdir.c:111-112`) or whose
/// process is gone, `-EINVAL` if not even one record fits.
pub fn sys_getdents64(fd: u32, dirent: u64, count: u32) -> i64 {
    match do_getdents64(fd, dirent, count as usize) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_getdents64(fd: u32, dirent: u64, count: usize) -> Result<usize, i64> {
    let file = fget(fd)?;
    let Some(inode) = file.inode() else { return Err(-ENOTDIR) };
    if !inode.is_dir() {
        return Err(-ENOTDIR);
    }
    let _pos = file.lock_pos();
    match &inode.kind {
        InodeKind::Dir(dir) if dir.is_dead() => return Err(-ENOENT),
        InodeKind::Proc(dir) => proc::check_dir(dir)?,
        _ => {}
    }
    let mut record = [0; DIRENT_MAX];
    let mut done = 0;
    // The directory is locked only while a record is made, not for the copy.
    while let Some((len, next)) = record_at(inode, file.pos(), &mut record) {
        if len > count - done {
            return if done > 0 { Ok(done) } else { Err(-EINVAL) };
        }
        // The copies before this one ended below `TASK_SIZE`, so this does
        // not wrap.
        if copy_to_user(UserPtr(dirent + done as u64), &record[..len]).is_err() {
            return if done > 0 { Ok(done) } else { Err(-EFAULT) };
        }
        file.set_pos(next);
        done += len;
    }
    Ok(done)
}
