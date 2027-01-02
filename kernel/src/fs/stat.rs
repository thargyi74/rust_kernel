// SPDX-License-Identifier: GPL-2.0-only
//! What a program can ask about a file. Linux counterpart: `fs/stat.c`. The
//! bytes of `struct stat` are `klib::arch::native::uapi`.

use crate::fs::file::fget;
use crate::fs::file_table::File;
use crate::fs::namei::{cwd, getname, lookup, start_dir};
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::arch::native::uapi::stat_bytes;
use klib::uapi::errno::{EBADF, EFAULT, EINVAL, ENOENT};
use klib::uapi::fcntl::{AT_EMPTY_PATH, AT_FDCWD, AT_NO_AUTOMOUNT, AT_SYMLINK_NOFOLLOW};
use klib::uapi::stat::{S_IFIFO, Stat};

/// `newfstatat(dfd, filename, statbuf, flag)` (`stat.c:532-543`): tells about
/// the file that `filename` names, from `dfd` on. With `AT_EMPTY_PATH`, an
/// empty path means `dfd` itself. The other two flags change nothing: there
/// are no symbolic links and no mounts. `-EINVAL` for any other flag.
pub fn sys_newfstatat(dfd: i32, filename: u64, statbuf: u64, flag: i32) -> i64 {
    finish(vfs_fstatat(dfd, filename, flag), statbuf)
}

/// `fstat(fd, statbuf)` (`stat.c:546-556`).
pub fn sys_fstat(fd: u32, statbuf: u64) -> i64 {
    finish(fget(fd).map(|file| file_stat(&file)), statbuf)
}

/// Writes the answer to user memory, in one piece (`cp_new_stat`).
fn finish(stat: Result<Stat, i64>, statbuf: u64) -> i64 {
    match stat {
        Ok(stat) if copy_to_user(UserPtr(statbuf), &stat_bytes(&stat)).is_ok() => 0,
        Ok(_) => -EFAULT,
        Err(e) => e,
    }
}

/// `vfs_fstatat` (`stat.c:365-382`).
fn vfs_fstatat(dfd: i32, filename: u64, flag: i32) -> Result<Stat, i64> {
    if flag & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH) != 0 {
        return Err(-EINVAL);
    }
    let empty = flag & AT_EMPTY_PATH != 0;
    let path = match getname(filename) {
        // `getname` gives `-ENOENT` only for an empty path.
        Err(e) if empty && (filename == 0 || e == -ENOENT) => return dfd_stat(dfd),
        path => path?,
    };
    Ok(lookup(&start_dir(dfd, &path)?, &path)?.stat())
}

/// About the file of `dfd` itself; `AT_FDCWD` is the working directory.
fn dfd_stat(dfd: i32) -> Result<Stat, i64> {
    if dfd == AT_FDCWD {
        return Ok(cwd().stat());
    }
    let file = fget(u32::try_from(dfd).map_err(|_| -EBADF)?)?;
    Ok(file_stat(&file))
}

/// About an open file. A pipe has no inode: it is a FIFO with number 0.
fn file_stat(file: &File) -> Stat {
    match file.inode() {
        Some(inode) => inode.stat(),
        None => Stat { dev: 0, ino: 0, mode: S_IFIFO | 0o600, nlink: 1, rdev: 0, size: 0 },
    }
}
