// SPDX-License-Identifier: GPL-2.0-only
//! What the boot archive holds. Linux counterpart:
//! `usr/default_cpio_list`, plus our programs and test files.

use crate::cpio::Writer;
use std::path::Path;

/// The length of `/etc/message`: 1.5 times the pipe ring, so it cannot
/// pass through a pipe in one piece.
const MESSAGE_LEN: usize = 12_288;

/// What `/etc/message` holds: lines of 63 letters, where the letter at
/// byte `i` is `a` plus `i % 26`. The kernel's path-walk self-test and the
/// user programs check the same rule.
pub fn message() -> Vec<u8> {
    (0..MESSAGE_LEN).map(|i| if i % 64 == 63 { b'\n' } else { b'a' + (i % 26) as u8 }).collect()
}

/// The boot archive. The programs' ELF files are `user_dir/<name>`.
pub fn archive(user_dir: &Path) -> Result<Vec<u8>, String> {
    let mut w = Writer::new();
    w.dir("dev", 0o755);
    w.char_dev("dev/console", 0o600, 5, 1);
    w.char_dev("dev/null", 0o666, 1, 3);
    w.dir("etc", 0o755);
    w.file("etc/message", 0o644, &message());
    w.linked_file(&["etc/link-a", "etc/link-b"], 0o644, b"linked\n");
    w.dir("tmp", 0o1777);
    for name in crate::USER_PROGRAMS {
        let path = user_dir.join(name);
        let elf = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        w.file(name, 0o755, &elf);
    }
    // Executable, but not ELF: `execve` must give `-ENOEXEC`.
    w.file("junk", 0o755, b"#!/bin/not-elf\n");
    Ok(w.finish())
}

/// Writes `bytes` to `path`, unless the file holds them already: a new
/// modification time would make cargo rebuild the kernel. Returns whether
/// it wrote.
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    std::fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use klib::initramfs::entries;
    use std::path::PathBuf;

    /// A new directory for one test, removed at its end.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("rust_kernel-{test}-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn message_rule() {
        let m = message();
        assert_eq!(m.len(), 12_288);
        assert_eq!((m[0], m[25], m[26], m[63], m[64]), (b'a', b'z', b'a', b'\n', b'm'));
        assert_eq!(m[12_287], b'\n');
    }

    #[test]
    fn archive_order() {
        let dir = TempDir::new("archive_order");
        for name in crate::USER_PROGRAMS {
            std::fs::write(dir.0.join(name), format!("elf of {name}")).unwrap();
        }
        let archive = archive(&dir.0).unwrap();
        let found: Vec<_> = entries(&archive).collect::<Result<_, _>>().unwrap();
        let seen: Vec<(String, u32)> =
            found.iter().map(|e| (String::from_utf8_lossy(e.name).into_owned(), e.mode)).collect();

        let mut want = vec![
            ("dev".to_string(), 0o040_755),
            ("dev/console".to_string(), 0o020_600),
            ("dev/null".to_string(), 0o020_666),
            ("etc".to_string(), 0o040_755),
            ("etc/message".to_string(), 0o100_644),
            ("etc/link-a".to_string(), 0o100_644),
            ("etc/link-b".to_string(), 0o100_644),
            ("tmp".to_string(), 0o041_777),
        ];
        want.extend(crate::USER_PROGRAMS.iter().map(|name| (name.to_string(), 0o100_755)));
        want.push(("junk".to_string(), 0o100_755));
        assert_eq!(seen, want);

        assert_eq!((found[1].rdev_major, found[1].rdev_minor), (5, 1));
        assert_eq!((found[2].rdev_major, found[2].rdev_minor), (1, 3));
        assert_eq!(found[4].data, message());
        assert_eq!((found[5].data, found[6].data), (&b"linked\n"[..], &b""[..]));
        assert_eq!((found[5].ino, found[5].nlink), (found[6].ino, 2));
        assert_eq!(found[8].data, b"elf of init");
        assert_eq!(found.last().unwrap().data, b"#!/bin/not-elf\n");
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let dir = TempDir::new("a_missing_program");
        assert!(archive(&dir.0).unwrap_err().contains("init"));
    }

    #[test]
    fn unchanged_bytes_are_not_written_again() {
        let dir = TempDir::new("unchanged_bytes");
        let path = dir.0.join("initramfs.cpio");
        assert_eq!(write_if_changed(&path, b"one"), Ok(true));
        assert_eq!(write_if_changed(&path, b"one"), Ok(false));
        assert_eq!(write_if_changed(&path, b"two"), Ok(true));
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert!(write_if_changed(&dir.0.join("no/such/dir"), b"x").is_err());
    }
}
