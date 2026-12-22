// SPDX-License-Identifier: GPL-2.0-only
//! Opening and closing files. Linux counterpart: `fs/open.c`, with
//! `may_open` from `fs/namei.c`.

use crate::fs::char_dev::chrdev_open;
use crate::fs::file::close_fd;
use crate::fs::file_table::{File, FileOps};
use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::namei::lookup;
use crate::fs::ramfs::{DirFile, RegularFile, root};
use alloc::boxed::Box;
use alloc::sync::Arc;
use klib::fs::open::OpenFlags;
use klib::uapi::errno::{EACCES, EISDIR};

/// Opens `inode` (`may_open` and `do_dentry_open`, `namei.c:4231-4271`,
/// `open.c:934-1012`). To write to a directory gives `-EISDIR`, and to a
/// file of the archive `-EACCES`; `O_TRUNC` counts as a write.
pub fn vfs_open(inode: &Arc<Inode>, flags: &OpenFlags) -> Result<Arc<File>, i64> {
    let ops: Box<dyn FileOps> = match &inode.kind {
        InodeKind::Dir(_) if flags.may_write() => return Err(-EISDIR),
        InodeKind::Dir(_) => Box::new(DirFile),
        InodeKind::File(FileData::Archive(_)) if flags.may_write() => return Err(-EACCES),
        InodeKind::File(_) => Box::new(RegularFile { inode: inode.clone() }),
        // `O_TRUNC` means nothing to a device (`namei.c:4259`).
        InodeKind::CharDev { major, minor } => chrdev_open(*major, *minor)?,
    };
    File::new(ops, flags.read, flags.write, flags.nonblock, Some(inode.clone()))
}

/// Opens the file at the absolute path `path`, for the kernel itself
/// (`filp_open`, `open.c:1389`).
pub fn filp_open(path: &[u8], flags: &OpenFlags) -> Result<Arc<File>, i64> {
    vfs_open(&lookup(&root(), path)?, flags)
}

/// `close(fd)` (`open.c:1545`).
pub fn sys_close(fd: u32) -> i64 {
    match close_fd(fd) {
        Ok(()) => 0,
        Err(e) => e,
    }
}
