// SPDX-License-Identifier: GPL-2.0-only
//! The path-walk self-test, run at boot on the real tree. Linux
//! counterpart: none.

use crate::fs::exec::open_exec;
use crate::fs::inode::{FileData, Inode, InodeKind};
use crate::fs::namei::lookup;
use crate::fs::proc::ProcNode;
use crate::fs::ramfs::root;
use crate::pr_info;
use alloc::sync::Arc;
use klib::uapi::errno::{EACCES, ENOENT, ENOTDIR};

/// The length of `/etc/message` (`xtask/src/initramfs.rs`).
const MESSAGE_LEN: usize = 12_288;

/// Looks up files that the archive holds, and paths that must fail.
///
/// # Panics
///
/// If any lookup gives something else.
pub fn path_walk_selftest() {
    let root = root();
    let find = |path: &str| -> Arc<Inode> {
        lookup(&root, path.as_bytes()).unwrap_or_else(|e| panic!("path walk self-test: {path}: {e}"))
    };
    let init = find("/init");
    assert!(
        matches!(init.kind, InodeKind::File(FileData::Archive(_))) && init.mode & 0o111 != 0,
        "path walk self-test: /init is not an executable archive file"
    );
    assert!(open_exec(&init).is_ok(), "path walk self-test: /init cannot be executed");
    match find("//etc/./message").kind {
        InodeKind::File(FileData::Archive(data)) => assert!(
            data.len() == MESSAGE_LEN && data.starts_with(b"abcdefghij"),
            "path walk self-test: wrong bytes in /etc/message"
        ),
        _ => panic!("path walk self-test: /etc/message is not an archive file"),
    }
    assert!(Arc::ptr_eq(&find("/.."), &root), "path walk self-test: /.. is not the root");
    assert!(Arc::ptr_eq(&find("/etc/.."), &root), "path walk self-test: /etc/.. is not the root");
    assert!(
        matches!(find("/dev/console").kind, InodeKind::CharDev { major: 5, minor: 1 }),
        "path walk self-test: /dev/console is not device 5:1"
    );
    assert!(
        matches!(find("/dev/null").kind, InodeKind::CharDev { major: 1, minor: 3 }),
        "path walk self-test: /dev/null is not device 1:3"
    );
    assert!(
        matches!(find("/dev/tty").kind, InodeKind::CharDev { major: 5, minor: 0 }),
        "path walk self-test: /dev/tty is not device 5:0"
    );
    assert!(
        Arc::ptr_eq(&find("/etc/link-a"), &find("/etc/link-b")),
        "path walk self-test: /etc/link-a and /etc/link-b are two files"
    );
    for (path, want) in [("/tmp", true), ("/", false), ("/etc", false), ("/dev", false)] {
        match &find(path).kind {
            InodeKind::Dir(d) => assert_eq!(d.writable, want, "path walk self-test: {path}: writable"),
            _ => panic!("path walk self-test: {path} is not a directory"),
        }
    }
    assert!(
        matches!(find("/proc/../proc").kind, InodeKind::Proc(ProcNode::Root)),
        "path walk self-test: /proc is not there"
    );
    for (path, want) in [("/missing/../init", -ENOENT), ("/init/", -ENOTDIR), ("/init/../etc", -ENOTDIR)] {
        let got = lookup(&root, path.as_bytes()).err();
        assert_eq!(got, Some(want), "path walk self-test: {path}");
    }
    for path in ["/etc/message", "/etc", "/dev/console"] {
        assert_eq!(open_exec(&find(path)).err(), Some(-EACCES), "path walk self-test: exec of {path}");
    }
    pr_info!("rust_kernel: path walk self-test OK");
}
