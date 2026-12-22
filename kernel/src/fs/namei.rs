// SPDX-License-Identifier: GPL-2.0-only
//! From a path to a file. Linux counterpart: `fs/namei.c`. The walk itself
//! is `klib::fs::path`; this file gives it the real tree, and copies paths
//! in from user memory.

use crate::fs::inode::Inode;
use crate::fs::ramfs::{Ramfs, root};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use foundation::uaccess::{UserPtr, strncpy_from_user};
use klib::fs::path::{Last, walk, walk_parent};
use klib::uapi::errno::{EFAULT, ENAMETOOLONG, ENOENT};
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
