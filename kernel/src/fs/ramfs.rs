// SPDX-License-Identifier: GPL-2.0-only
//! The one file system: a tree in memory. Linux counterpart:
//! `fs/ramfs/inode.c` and `fs/libfs.c`. Linux keeps the names in the dentry
//! cache; here each directory has a map of its entries.

use crate::fs::inode::{Inode, InodeKind};
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use foundation::sync::SpinLock;
use klib::fs::path::Tree;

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
