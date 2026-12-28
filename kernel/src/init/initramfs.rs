// SPDX-License-Identifier: GPL-2.0-only
//! Unpacking the built-in archive into the root file system. Linux
//! counterpart: `init/initramfs.c`. Linux copies every file; here an inode
//! borrows its bytes from the archive in the kernel image.

use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::proc::{self, ProcNode};
use crate::fs::ramfs::{Directory, Ramfs, set_root};
use crate::pr_info;
use crate::usr::initramfs_data::INITRAMFS;
use alloc::sync::Arc;
use alloc::vec::Vec;
use klib::fs::path::{Last, walk_parent};
use klib::initramfs::{NodeKind, validate};
use klib::uapi::stat::{S_IFCHR, S_IFDIR, S_IFREG};

/// The one directory of the archive where user programs may create and remove
/// files.
const SCRATCH_DIR: &[u8] = b"tmp";

/// Checks the archive, builds the tree with `/proc` in it, and makes it the root
/// file system (`do_populate_rootfs`, `initramfs.c:744-757`). In Linux the first
/// program mounts `/proc`; we have no `mount`.
///
/// # Panics
///
/// If the archive is bad: it is part of the kernel (`initramfs.c:723-725`). Also
/// if it has a `/proc` of its own.
pub fn populate_rootfs() {
    let nodes = validate(INITRAMFS).unwrap_or_else(|e| panic!("initramfs: {e}"));
    let dir = |parent, perm, writable| {
        Arc::new(Inode::new(S_IFDIR | perm, InodeKind::Dir(Directory::new(parent, writable))))
    };
    let device = |perm: u32, major, minor| Arc::new(Inode::new(S_IFCHR | perm, InodeKind::CharDev { major, minor }));
    let root = dir(None, 0o755, false);
    // What each entry made, for the links to it.
    let mut made: Vec<Arc<Inode>> = Vec::with_capacity(nodes.len());
    for node in &nodes {
        // `validate` made sure that the parent came first and is a directory.
        let (parent, name) = match walk_parent(&Ramfs, &root, &root, node.path) {
            Ok((parent, Last::Name { name, .. })) => (parent, name),
            _ => panic!("initramfs: no parent for an entry"),
        };
        let inode = match node.kind {
            NodeKind::Dir => dir(Some(Arc::downgrade(&parent)), node.perm, node.path == SCRATCH_DIR),
            NodeKind::File(data) => {
                Arc::new(Inode::new(S_IFREG | node.perm, InodeKind::File(FileData::Archive(data))))
            }
            // One more name for the same file (`do_name` and `maybe_link`).
            NodeKind::Link(first) => {
                made[first].inc_nlink();
                made[first].clone()
            }
            NodeKind::Console => device(node.perm, 5, 1),
            NodeKind::Null => device(node.perm, 1, 3),
            NodeKind::Tty => device(node.perm, 5, 0),
        };
        let InodeKind::Dir(d) = &parent.kind else { panic!("initramfs: the parent is not a directory") };
        d.add(name, inode.clone());
        made.push(inode);
    }
    if let InodeKind::Dir(d) = &root.kind {
        d.add(proc::NAME, ProcNode::Root.into_inode());
    }
    set_root(root);
    pr_info!("rust_kernel: rootfs: {} entries unpacked from the built-in initramfs", nodes.len());
}
