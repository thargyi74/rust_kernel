// SPDX-License-Identifier: GPL-2.0-only
//! From a directory back to its path. Linux counterpart: `fs/d_path.c`.

use crate::fs::inode::{Inode, InodeKind};
use crate::fs::namei::cwd;
use crate::fs::proc;
use crate::fs::ramfs::Ramfs;
use alloc::sync::Arc;
use alloc::vec::Vec;
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::fs::path::Tree;
use klib::uapi::errno::{EFAULT, ENAMETOOLONG, ENOENT, ERANGE};
use klib::uapi::limits::PATH_MAX;

/// The absolute path of `dir` (`prepend_path`, `d_path.c:104-190`): the name
/// of each directory in its parent, from `dir` up to the root. `-ENOENT` if
/// `dir` was removed (`d_path.c:426`) or belongs to a process that is gone, and
/// `-ENAMETOOLONG` if the path has more than `PATH_MAX` bytes with its NUL
/// (`:439-440`): user code picks the names, so without a limit it would pick how
/// much the kernel allocates here.
fn d_path(dir: Arc<Inode>) -> Result<Vec<u8>, i64> {
    let mut names = Vec::new();
    // The NUL.
    let mut len = 1;
    let mut at = dir;
    while let Some(parent) = Ramfs.parent(&at)? {
        let name = name_in(&parent, &at)?;
        len += 1 + name.len();
        if len > PATH_MAX {
            return Err(-ENAMETOOLONG);
        }
        names.push(name);
        at = parent;
    }
    let mut path = Vec::new();
    for name in names.iter().rev() {
        path.push(b'/');
        path.extend_from_slice(name);
    }
    if path.is_empty() {
        path.push(b'/');
    }
    Ok(path)
}

/// The name of the directory `dir` in `parent`; `-ENOENT` if it is gone.
fn name_in(parent: &Inode, dir: &Arc<Inode>) -> Result<Vec<u8>, i64> {
    match (&parent.kind, &dir.kind) {
        (InodeKind::Dir(d), _) => d.name_of(dir).ok_or(-ENOENT),
        (InodeKind::Proc(_), InodeKind::Proc(node)) => proc::name_of(node),
        _ => Err(-ENOENT),
    }
}

/// `getcwd(buf, size)` (`d_path.c:414-451`): writes the path of the working
/// directory with its NUL, and returns its length, the NUL included.
/// `-ERANGE` if it does not fit in `size` bytes.
pub fn sys_getcwd(buf: u64, size: u64) -> i64 {
    match do_getcwd(buf, size) {
        Ok(len) => len as i64,
        Err(e) => e,
    }
}

fn do_getcwd(buf: u64, size: u64) -> Result<usize, i64> {
    let mut path = d_path(cwd())?;
    path.push(0);
    if path.len() as u64 > size {
        return Err(-ERANGE);
    }
    copy_to_user(UserPtr(buf), &path).map_err(|_| -EFAULT)?;
    Ok(path.len())
}
