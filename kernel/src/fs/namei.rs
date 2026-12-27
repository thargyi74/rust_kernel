// SPDX-License-Identifier: GPL-2.0-only
//! From a path to a file. Linux counterpart: `fs/namei.c`. The walk itself
//! is `klib::fs::path`; this file gives it the real tree, and copies paths
//! in from user memory.

use crate::fs::file::fget;
use crate::fs::inode::Inode;
use crate::fs::ramfs::{self, Ramfs, root};
use crate::kernel::sched::core::current;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use foundation::uaccess::{UserPtr, strncpy_from_user};
use klib::fs::path::{Last, Tree, walk, walk_parent};
use klib::uapi::errno::{
    EBADF, EBUSY, EEXIST, EFAULT, EINVAL, EISDIR, ENAMETOOLONG, ENOENT, ENOTDIR, ENOTEMPTY,
};
use klib::uapi::fcntl::{AT_FDCWD, AT_REMOVEDIR};
use klib::uapi::limits::PATH_MAX;

/// Copies the path at user address `filename` in, without its NUL
/// (`do_getname`, `namei.c:181-226`). `-EFAULT` if it cannot be read,
/// `-ENAMETOOLONG` with no NUL within `PATH_MAX` bytes, and `-ENOENT` if it
/// is empty.
pub fn getname(filename: u64) -> Result<Vec<u8>, i64> {
    let mut path = vec![0u8; PATH_MAX];
    let len = strncpy_from_user(&mut path, UserPtr(filename)).map_err(|_| -EFAULT)?;
    if len == PATH_MAX {
        return Err(-ENAMETOOLONG);
    }
    if len == 0 {
        return Err(-ENOENT);
    }
    path.truncate(len);
    Ok(path)
}

/// The running task's working directory (`get_fs_pwd`).
pub fn cwd() -> Arc<Inode> {
    let cwd = current().cwd.lock().clone();
    cwd.unwrap_or_else(root)
}

/// Where the walk of `path` starts for a call with the directory fd `dfd`
/// (`path_init`, `namei.c:2718-2769`): the root for an absolute path,
/// whatever `dfd` is, and the working directory for `AT_FDCWD`. Otherwise
/// `dfd` must be an open directory: `-EBADF` or `-ENOTDIR`.
pub fn start_dir(dfd: i32, path: &[u8]) -> Result<Arc<Inode>, i64> {
    if path.starts_with(b"/") {
        return Ok(root());
    }
    if dfd == AT_FDCWD {
        return Ok(cwd());
    }
    let file = fget(u32::try_from(dfd).map_err(|_| -EBADF)?)?;
    match file.inode() {
        Some(inode) if inode.is_dir() => Ok(inode.clone()),
        _ => Err(-ENOTDIR),
    }
}

/// The file that `path` names, from the root if it is absolute and from
/// `start` otherwise (`path_lookupat`).
pub fn lookup(start: &Arc<Inode>, path: &[u8]) -> Result<Arc<Inode>, i64> {
    walk(&Ramfs, &root(), start, path)
}

/// The directory that holds the last component of `path`, and that
/// component, which may be missing there (`path_parentat`).
pub fn lookup_parent<'p>(start: &Arc<Inode>, path: &'p [u8]) -> Result<(Arc<Inode>, Last<'p>), i64> {
    walk_parent(&Ramfs, &root(), start, path)
}

/// `mkdirat(dfd, pathname, mode)` (`filename_mkdirat`, `namei.c:5426-5464`):
/// makes an empty directory. Of `mode` the rights and the sticky bit count
/// (`:5396`), without those in the caller's `umask`. `-EEXIST` for `/` and for
/// a path that ends in `.` or `..` (`:5080`).
pub fn sys_mkdirat(dfd: i32, pathname: u64, mode: u16) -> i64 {
    match do_mkdirat(dfd, pathname, mode) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_mkdirat(dfd: i32, pathname: u64, mode: u16) -> Result<(), i64> {
    let path = getname(pathname)?;
    let (dir, last) = lookup_parent(&start_dir(dfd, &path)?, &path)?;
    let Last::Name { name, .. } = last else { return Err(-EEXIST) };
    ramfs::mkdir(&dir, name, u32::from(mode) & 0o1777 & !current().umask())
}

/// `unlinkat(dfd, pathname, flag)` (`filename_unlinkat`,
/// `namei.c:5676-5748`): removes the name of a file; the file itself lives
/// on while it is open. With `AT_REMOVEDIR` it removes an empty directory
/// instead. `-EINVAL` for any other flag.
pub fn sys_unlinkat(dfd: i32, pathname: u64, flag: i32) -> i64 {
    match do_unlinkat(dfd, pathname, flag) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_unlinkat(dfd: i32, pathname: u64, flag: i32) -> Result<(), i64> {
    if flag & !AT_REMOVEDIR != 0 {
        return Err(-EINVAL);
    }
    let path = getname(pathname)?;
    let (dir, last) = lookup_parent(&start_dir(dfd, &path)?, &path)?;
    if flag & AT_REMOVEDIR != 0 {
        // `filename_rmdir` (`:5546-5558`).
        return match last {
            Last::Name { name, .. } => ramfs::rmdir(&dir, name),
            Last::DotDot => Err(-ENOTEMPTY),
            Last::Dot => Err(-EINVAL),
            Last::Root => Err(-EBUSY),
        };
    }
    match last {
        Last::Root | Last::Dot | Last::DotDot => Err(-EISDIR),
        // Only a directory's name may end in a slash (`:5703-5708`).
        Last::Name { name, trailing_slash: true } => match Ramfs.lookup(&dir, name) {
            None => Err(-ENOENT),
            Some(inode) if inode.is_dir() => Err(-EISDIR),
            Some(_) => Err(-ENOTDIR),
        },
        Last::Name { name, trailing_slash: false } => ramfs::unlink(&dir, name),
    }
}
