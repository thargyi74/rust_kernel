// SPDX-License-Identifier: GPL-2.0-only
//! The one file system: a tree in memory. Linux counterpart:
//! `fs/ramfs/inode.c` and `fs/libfs.c`. Linux keeps the names in the dentry
//! cache; here each directory has a map of its entries.

use crate::fs::file_table::{File, FileOps};
use crate::fs::inode::{FileData, Inode, InodeKind};
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use foundation::sync::SpinLock;
use foundation::uaccess::{UserPtr, copy_to_user};
use klib::fs::path::Tree;
use klib::uapi::errno::{EFAULT, EINVAL, EISDIR};

/// A directory's entries. The links down are strong and the link up is
/// weak, so the tree has no reference cycle.
pub struct Directory {
    /// Dangling in the root, which is its own parent.
    parent: Weak<Inode>,
    /// A leaf lock: no `Arc<Inode>` is dropped under it.
    children: SpinLock<BTreeMap<Vec<u8>, Arc<Inode>>>,
    /// Whether user programs may create and remove files here.
    pub writable: bool,
}

impl Directory {
    /// An empty directory in `parent`.
    pub(crate) fn new(parent: Weak<Inode>, writable: bool) -> Directory {
        Directory { parent, children: SpinLock::new(BTreeMap::new()), writable }
    }

    /// The entry `name`.
    pub fn lookup(&self, name: &[u8]) -> Option<Arc<Inode>> {
        self.children.lock().get(name).cloned()
    }

    /// The directory that holds this one; `None` at the root.
    pub fn parent(&self) -> Option<Arc<Inode>> {
        self.parent.upgrade()
    }

    /// Adds the entry `name` while the boot archive is unpacked.
    ///
    /// # Panics
    ///
    /// If there is one already: `klib::initramfs::validate` refuses that.
    pub(crate) fn add(&self, name: &[u8], inode: Arc<Inode>) {
        let old = self.children.lock().insert(name.to_vec(), inode);
        assert!(old.is_none(), "ramfs: two entries with one name");
    }
}

/// The root directory, once `populate_rootfs` has built the tree.
static ROOT: SpinLock<Option<Arc<Inode>>> = SpinLock::new(None);

/// The root directory.
///
/// # Panics
///
/// Before `populate_rootfs`.
pub fn root() -> Arc<Inode> {
    let root = ROOT.lock().clone();
    root.unwrap_or_else(|| panic!("ramfs: no root file system yet"))
}

/// Makes `root` the root directory, once and for all.
///
/// # Panics
///
/// On a second call.
pub(crate) fn set_root(root: Arc<Inode>) {
    let old = ROOT.lock().replace(root);
    assert!(old.is_none(), "ramfs: a second root file system");
}

/// The tree as `klib`'s path walk sees it.
pub struct Ramfs;

impl Tree for Ramfs {
    type Node = Arc<Inode>;

    fn is_dir(&self, n: &Arc<Inode>) -> bool {
        n.is_dir()
    }

    fn lookup(&self, dir: &Arc<Inode>, name: &[u8]) -> Option<Arc<Inode>> {
        match &dir.kind {
            InodeKind::Dir(d) => d.lookup(name),
            _ => None,
        }
    }

    fn parent(&self, dir: &Arc<Inode>) -> Option<Arc<Inode>> {
        match &dir.kind {
            InodeKind::Dir(d) => d.parent(),
            _ => None,
        }
    }
}

/// How much a read copies to user memory at a time (M5 plan, Decision 11).
const CHUNK: usize = 256;

/// An open regular file.
pub struct RegularFile {
    pub inode: Arc<Inode>,
}

impl FileOps for RegularFile {
    /// Copies from the file's position on, and moves it past each piece
    /// that was copied. A piece that faults does not count: the call returns
    /// the bytes before it, or `-EFAULT` if there are none.
    fn read(&self, file: &File, buf: UserPtr, count: usize) -> Result<usize, i64> {
        let InodeKind::File(FileData::Archive(data)) = self.inode.kind else { return Err(-EINVAL) };
        let mut done = 0;
        while done < count {
            let pos = file.pos();
            let rest = data.get(pos as usize..).unwrap_or(&[]);
            let piece = &rest[..rest.len().min(count - done).min(CHUNK)];
            if piece.is_empty() {
                break;
            }
            // `sys_read` checked the whole range, so this does not wrap.
            if copy_to_user(UserPtr(buf.0 + done as u64), piece).is_err() {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
            file.set_pos(pos + piece.len() as u64);
            done += piece.len();
        }
        Ok(done)
    }

    /// `vfs_open` opens no archive file for writing, so nothing gets here.
    fn write(&self, _: &File, _: UserPtr, _: usize) -> Result<usize, i64> {
        Err(-EINVAL)
    }
}

/// An open directory. It can be the `dfd` of `openat`, but not be read
/// (`generic_read_dir`, `libfs.c:223-227`).
pub struct DirFile;

impl FileOps for DirFile {
    fn read(&self, _: &File, _: UserPtr, _: usize) -> Result<usize, i64> {
        Err(-EISDIR)
    }

    fn write(&self, _: &File, _: UserPtr, _: usize) -> Result<usize, i64> {
        Err(-EISDIR)
    }
}
