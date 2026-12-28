// SPDX-License-Identifier: GPL-2.0-only
//! Opening and closing files, and the working directory. Linux counterpart:
//! `fs/open.c`, with `may_open` from `fs/namei.c`.

use crate::fs::char_dev::chrdev_open;
use crate::fs::file::{close_fd, get_unused_fd};
use crate::fs::file_table::{File, FileOps};
use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::namei::{getname, lookup, lookup_parent, start_dir};
use crate::fs::proc::ProcNode;
use crate::fs::proc::files::TextFile;
use crate::fs::ramfs::{self, DirFile, RegularFile, root};
use crate::kernel::sched::core::current;
use alloc::boxed::Box;
use alloc::sync::Arc;
use klib::fs::open::{OpenFlags, build_open_flags};
use klib::fs::path::Last;
use klib::uapi::errno::{EACCES, EEXIST, EISDIR, ENOTDIR};
use klib::uapi::fcntl::AT_FDCWD;

/// Opens `inode` (`may_open` and `do_dentry_open`, `namei.c:4231-4271`,
/// `open.c:934-1012`). To write to a directory gives `-EISDIR`, and to a
/// file of the archive or of `/proc` `-EACCES`; `O_TRUNC` counts as a write.
pub fn vfs_open(inode: &Arc<Inode>, flags: &OpenFlags) -> Result<Arc<File>, i64> {
    let ops: Box<dyn FileOps> = match &inode.kind {
        InodeKind::Dir(_) | InodeKind::Proc(ProcNode::Root | ProcNode::Process(..)) => {
            if flags.may_write() {
                return Err(-EISDIR);
            }
            Box::new(DirFile)
        }
        InodeKind::File(FileData::Archive(_)) | InodeKind::Proc(ProcNode::File(_)) if flags.may_write() => {
            return Err(-EACCES);
        }
        InodeKind::File(_) => Box::new(RegularFile { inode: inode.clone() }),
        InodeKind::Proc(ProcNode::File(_)) => Box::new(TextFile::new(inode.clone())),
        // `O_TRUNC` means nothing to a device (`namei.c:4259`).
        InodeKind::CharDev { major, minor } => chrdev_open(*major, *minor)?,
    };
    File::new(ops, flags, Some(inode.clone()))
}

/// Opens the file at the absolute path `path`, for the kernel itself
/// (`filp_open`, `open.c:1389`).
pub fn filp_open(path: &[u8], flags: &OpenFlags) -> Result<Arc<File>, i64> {
    vfs_open(&lookup(&root(), path)?, flags)
}

/// Opens the file that `path` names from `start` (`do_file_open` and
/// `path_openat`, `namei.c`). `O_DIRECTORY` on anything else gives
/// `-ENOTDIR`. `O_TRUNC` empties the file once nothing can fail any more.
pub fn do_file_open(start: &Arc<Inode>, path: &[u8], flags: &OpenFlags) -> Result<Arc<File>, i64> {
    if flags.create {
        return open_create(start, path, flags);
    }
    let inode = lookup(start, path)?;
    if flags.directory && !inode.is_dir() {
        return Err(-ENOTDIR);
    }
    let file = vfs_open(&inode, flags)?;
    if flags.trunc {
        ramfs::truncate(&inode);
    }
    Ok(file)
}

/// [`do_file_open`] with `O_CREAT`, which `build_open_flags` refuses
/// together with `O_DIRECTORY`. A path that ends in `/`, `.` or `..` cannot
/// name a new file (`namei.c:4708-4710`, `:4805-4809`). A new file gets the
/// rights that the call asks for, without those in the caller's `umask`.
fn open_create(start: &Arc<Inode>, path: &[u8], flags: &OpenFlags) -> Result<Arc<File>, i64> {
    let (dir, last) = lookup_parent(start, path)?;
    let name = match last {
        Last::Name { name, trailing_slash: false } => name,
        Last::Root | Last::Dot | Last::DotDot if flags.excl => return Err(-EEXIST),
        _ => return Err(-EISDIR),
    };
    let (inode, new) = ramfs::create(&dir, name, flags.mode & !current().umask(), flags.excl)?;
    match vfs_open(&inode, flags) {
        Ok(file) => {
            if flags.trunc {
                ramfs::truncate(&inode);
            }
            Ok(file)
        }
        Err(e) => {
            // Linux takes the open file first (`path_openat`), so an open
            // that fails with `-ENFILE` makes no file.
            if new {
                ramfs::uncreate(&dir, name, &inode);
            }
            Err(e)
        }
    }
}

/// `openat(dfd, filename, flags, mode)` (`do_sys_openat2`,
/// `open.c:1408-1440`): opens a file on the lowest free fd and returns it.
/// The fd is taken before the file is opened, so an open that succeeds
/// always has an fd to go to.
pub fn sys_openat(dfd: i32, filename: u64, flags: i32, mode: u16) -> i64 {
    match do_sys_openat2(dfd, filename, flags, mode) {
        Ok(fd) => i64::from(fd),
        Err(e) => e,
    }
}

fn do_sys_openat2(dfd: i32, filename: u64, flags: i32, mode: u16) -> Result<u32, i64> {
    let flags = build_open_flags(flags, mode)?;
    let path = getname(filename)?;
    let start = start_dir(dfd, &path)?;
    let reservation = get_unused_fd()?;
    let file = do_file_open(&start, &path, &flags)?;
    let fd = reservation.fd();
    reservation.install(file, flags.cloexec);
    Ok(fd)
}

/// `chdir(filename)` (`open.c:550-569`): the working directory is where a
/// relative path starts. `-ENOTDIR` for anything but a directory.
pub fn sys_chdir(filename: u64) -> i64 {
    match do_chdir(filename) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_chdir(filename: u64) -> Result<(), i64> {
    let path = getname(filename)?;
    let dir = lookup(&start_dir(AT_FDCWD, &path)?, &path)?;
    if !dir.is_dir() {
        return Err(-ENOTDIR);
    }
    let old = current().cwd.lock().replace(dir);
    // After the guard.
    drop(old);
    Ok(())
}

/// `close(fd)` (`open.c:1545`).
pub fn sys_close(fd: u32) -> i64 {
    match close_fd(fd) {
        Ok(()) => 0,
        Err(e) => e,
    }
}
