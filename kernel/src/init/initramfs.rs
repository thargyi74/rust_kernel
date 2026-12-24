// SPDX-License-Identifier: GPL-2.0-only
//! Unpacking the built-in archive into the root file system. Linux
//! counterpart: `init/initramfs.c`. Linux copies every file; here an inode
//! borrows its bytes from the archive in the kernel image.

use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::ramfs::{Directory, Ramfs, set_root};
use crate::pr_info;
use crate::usr::initramfs_data::INITRAMFS;
use alloc::sync::{Arc, Weak};
use klib::fs::path::{Last, walk_parent};
use klib::initramfs::{NodeKind, validate};
use klib::uapi::stat::{S_IFCHR, S_IFDIR, S_IFREG};

/// The one directory where user programs may create and remove files.
const SCRATCH_DIR: &[u8] = b"tmp";

/// Checks the archive, builds the tree and makes it the root file system
/// (`do_populate_rootfs`, `initramfs.c:744-757`).
///
/// # Panics
///
/// If the archive is bad: it is part of the kernel (`initramfs.c:723-725`).
pub fn populate_rootfs() {
    let nodes = validate(INITRAMFS).unwrap_or_else(|e| panic!("initramfs: {e}"));
    let dir = |parent, perm, writable| {
        Arc::new(Inode { mode: S_IFDIR | perm, kind: InodeKind::Dir(Directory::new(parent, writable)) })
    };
    let root = dir(Weak::new(), 0o755, false);
    for node in &nodes {
        // `validate` made sure that the parent came first and is a directory.
        let (parent, name) = match walk_parent(&Ramfs, &root, &root, node.path) {
            Ok((parent, Last::Name { name, .. })) => (parent, name),
            _ => panic!("initramfs: no parent for an entry"),
        };
        let inode = match node.kind {
            NodeKind::Dir => dir(Arc::downgrade(&parent), node.perm, node.path == SCRATCH_DIR),
            NodeKind::File(data) => {
                Arc::new(Inode { mode: S_IFREG | node.perm, kind: InodeKind::File(FileData::Archive(data)) })
            }
            NodeKind::Link(_) => panic!("initramfs: hard links are not supported yet"),
            NodeKind::Console => {
                Arc::new(Inode { mode: S_IFCHR | node.perm, kind: InodeKind::CharDev { major: 5, minor: 1 } })
            }
        };
        let InodeKind::Dir(d) = &parent.kind else { panic!("initramfs: the parent is not a directory") };
        d.add(name, inode);
    }
    set_root(root);
    pr_info!("rust_kernel: rootfs: {} entries unpacked from the built-in initramfs", nodes.len());
}
