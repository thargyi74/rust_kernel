// SPDX-License-Identifier: GPL-2.0-only
//! Writes a `newc` cpio archive. Linux counterpart: `usr/gen_init_cpio.c`.
//!
//! The same calls always give the same bytes: the owner, the times and the
//! device are 0, and inode numbers count from 1. Unlike Linux's tool it
//! adds no zeros up to a 512-byte block at the end.

/// The file-type bits of a mode (`include/uapi/linux/stat.h:11-14`).
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFCHR: u32 = 0o020_000;

/// An archive being written.
pub struct Writer {
    out: Vec<u8>,
    /// The last inode number given out.
    ino: u32,
}

impl Writer {
    pub fn new() -> Writer {
        Writer { out: Vec::new(), ino: 0 }
    }

    /// A directory. Its parent must come before it.
    pub fn dir(&mut self, name: &str, perm: u32) {
        self.entry(name, S_IFDIR | perm, 2, (0, 0), b"");
    }

    /// A regular file holding `data`.
    pub fn file(&mut self, name: &str, perm: u32, data: &[u8]) {
        self.entry(name, S_IFREG | perm, 1, (0, 0), data);
    }

    /// A regular file with several names (hard links). The first entry
    /// holds `data` and the others are empty, as `klib` wants it. Linux's
    /// tool gives the data to the last one (`gen_init_cpio.c:416-423`), and
    /// its kernel takes both.
    #[cfg_attr(not(test), expect(dead_code, reason = "Task 18 of the M6 plan uses it"))]
    pub fn linked_file(&mut self, names: &[&str], perm: u32, data: &[u8]) {
        self.ino += 1;
        for (i, name) in names.iter().enumerate() {
            let data = if i == 0 { data } else { b"" };
            self.raw(self.ino, name, S_IFREG | perm, names.len() as u32, (0, 0), data);
        }
    }

    /// A character device.
    pub fn char_dev(&mut self, name: &str, perm: u32, major: u32, minor: u32) {
        self.entry(name, S_IFCHR | perm, 1, (major, minor), b"");
    }

    /// Adds the trailer and gives the archive (`cpio_trailer`,
    /// `gen_init_cpio.c:87-119`).
    pub fn finish(mut self) -> Vec<u8> {
        self.raw(0, "TRAILER!!!", 0, 1, (0, 0), b"");
        self.out
    }

    fn entry(&mut self, name: &str, mode: u32, nlink: u32, rdev: (u32, u32), data: &[u8]) {
        self.ino += 1;
        self.raw(self.ino, name, mode, nlink, rdev, data);
    }

    fn raw(&mut self, ino: u32, name: &str, mode: u32, nlink: u32, rdev: (u32, u32), data: &[u8]) {
        // The name's NUL counts. No file here comes near 4 GiB.
        let (namesize, filesize) = (name.len() as u32 + 1, data.len() as u32);
        // The zeros: uid, gid; mtime; the device's major and minor; the
        // check field.
        let fields = [ino, mode, 0, 0, nlink, 0, filesize, 0, 0, rdev.0, rdev.1, namesize, 0];
        self.out.extend(b"070701");
        for field in fields {
            self.out.extend(format!("{field:08x}").bytes());
        }
        self.out.extend(name.bytes());
        self.out.push(0);
        self.pad();
        self.out.extend(data);
        self.pad();
    }

    /// Zeros up to a multiple of 4, where a body or a header may start.
    fn pad(&mut self) {
        self.out.resize(self.out.len().next_multiple_of(4), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klib::initramfs::{Entry, NodeKind, entries, validate};

    fn sample() -> Vec<u8> {
        let mut w = Writer::new();
        w.dir("etc", 0o755);
        w.file("etc/message", 0o644, b"hello");
        w.char_dev("etc/console", 0o600, 5, 1);
        w.finish()
    }

    #[test]
    fn writer_round_trips_through_klib() {
        let archive = sample();
        let found: Vec<Entry> = entries(&archive).collect::<Result<_, _>>().unwrap();
        let entry = |offset, ino, mode, nlink, name, data| Entry {
            offset,
            ino,
            mode,
            uid: 0,
            gid: 0,
            nlink,
            mtime: 0,
            dev_major: 0,
            dev_minor: 0,
            rdev_major: 0,
            rdev_minor: 0,
            name,
            data,
        };
        // Headers: 110 + 4 + 2 = 116, then 116 + 110 + 12 + 2 + 5 + 3 = 248.
        assert_eq!(
            found,
            [
                entry(0, 1, S_IFDIR | 0o755, 2, b"etc", b""),
                entry(116, 2, S_IFREG | 0o644, 1, b"etc/message", b"hello"),
                Entry { rdev_major: 5, rdev_minor: 1, ..entry(248, 3, S_IFCHR | 0o600, 1, b"etc/console", b"") },
            ]
        );
    }

    #[test]
    fn linked_files_round_trip_through_klib() {
        let mut w = Writer::new();
        w.dir("bin", 0o755);
        w.linked_file(&["bin/busybox", "bin/sh", "bin/ls"], 0o755, b"program");
        w.linked_file(&["one"], 0o644, b"1");
        w.file("two", 0o644, b"2");
        let archive = w.finish();
        let seen: Vec<_> = entries(&archive).map(|e| e.unwrap()).map(|e| (e.ino, e.nlink, e.data)).collect();
        let program = &b"program"[..];
        assert_eq!(seen, [(1, 2, &b""[..]), (2, 3, program), (2, 3, b""), (2, 3, b""), (3, 1, b"1"), (4, 1, b"2")]);
        let kinds: Vec<_> = validate(&archive).unwrap().iter().map(|n| (n.path, n.perm, n.kind)).collect();
        assert_eq!(
            kinds,
            [
                (&b"bin"[..], 0o755, NodeKind::Dir),
                (b"bin/busybox", 0o755, NodeKind::File(program)),
                (b"bin/sh", 0o755, NodeKind::Link(1)),
                (b"bin/ls", 0o755, NodeKind::Link(1)),
                (b"one", 0o644, NodeKind::File(b"1")),
                (b"two", 0o644, NodeKind::File(b"2")),
            ]
        );
    }

    #[test]
    fn writer_is_deterministic_and_aligned() {
        let archive = sample();
        assert_eq!(archive, sample());
        // It ends with the trailer, padded to 4 bytes and no further.
        assert!(archive.len().is_multiple_of(4));
        assert!(archive.ends_with(b"TRAILER!!!\0\0\0\0"), "{} bytes", archive.len());
        // Every digit is lowercase.
        assert!(archive.starts_with(b"07070100000001000041ed"));
    }
}
