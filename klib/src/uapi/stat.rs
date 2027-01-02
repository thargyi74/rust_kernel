// SPDX-License-Identifier: GPL-2.0-only
//! What user space sees of a file: the type bits of a mode, what a `struct
//! stat` holds, and the records of `getdents64`. The bytes of `struct stat`
//! are the architecture's own (`klib::arch::native::uapi`). Linux
//! counterparts: `include/uapi/linux/stat.h:9-16` and
//! `include/linux/dirent.h:5-11`.

/// All the type bits.
pub const S_IFMT: u32 = 0o170_000;
pub const S_IFSOCK: u32 = 0o140_000;
pub const S_IFLNK: u32 = 0o120_000;
pub const S_IFREG: u32 = 0o100_000;
pub const S_IFBLK: u32 = 0o060_000;
pub const S_IFDIR: u32 = 0o040_000;
pub const S_IFCHR: u32 = 0o020_000;
pub const S_IFIFO: u32 = 0o010_000;

/// What `newfstatat` and `fstat` tell about a file. The owner and the group
/// are always 0, and so are all times (M6 plan, Decision 17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    /// The type bits and the permission bits.
    pub mode: u32,
    pub nlink: u32,
    /// The device number of a device file, as [`encode_dev`] gives it.
    pub rdev: u64,
    pub size: i64,
}

/// A device number as user space sees it (`new_encode_dev`,
/// `include/linux/kdev_t.h:39-44`).
pub const fn encode_dev(major: u32, minor: u32) -> u64 {
    ((minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)) as u64
}

/// The type of a directory entry (`DT_CHR`, `DT_DIR`, `DT_REG`, ...): the
/// type bits of the mode, moved down (`S_DT`, `include/linux/fs_dirent.h`).
pub const fn dirent_type(mode: u32) -> u8 {
    ((mode & S_IFMT) >> 12) as u8
}

/// Where the name starts in a `struct linux_dirent64`.
const DIRENT_NAME: usize = 19;
/// The longest record: a name of `NAME_MAX` bytes and its NUL, padded.
pub const DIRENT_MAX: usize = 280;

/// Puts one `struct linux_dirent64` into `out`: the inode number, the
/// position after this entry, the record's length, the type, and the name
/// with zeros up to a multiple of 8. Returns the record's length
/// (`filldir64`, `fs/readdir.c:346-387`).
///
/// # Panics
///
/// If `name` is longer than `NAME_MAX`: no directory has such an entry.
pub fn dirent64(ino: u64, off: i64, kind: u8, name: &[u8], out: &mut [u8; DIRENT_MAX]) -> usize {
    let len = (DIRENT_NAME + name.len() + 1).next_multiple_of(8);
    out[..len].fill(0);
    out[0..8].copy_from_slice(&ino.to_le_bytes());
    out[8..16].copy_from_slice(&off.to_le_bytes());
    out[16..18].copy_from_slice(&(len as u16).to_le_bytes());
    out[18] = kind;
    out[DIRENT_NAME..DIRENT_NAME + name.len()].copy_from_slice(name);
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_numbers() {
        assert_eq!((encode_dev(5, 1), encode_dev(1, 3)), (0x501, 0x103));
        // A minor above 255 is split around the major.
        assert_eq!(encode_dev(1, 0x102), 0x10_0102);
    }

    #[test]
    fn dirent_types() {
        assert_eq!([S_IFCHR | 0o600, S_IFDIR | 0o755, S_IFREG].map(dirent_type), [2, 4, 8]);
    }

    #[test]
    fn dirent_layout() {
        let mut out = [0xff; DIRENT_MAX];
        assert_eq!(dirent64(0x1122, 7, 8, b"abc", &mut out), 24);
        assert_eq!(out[0..8], 0x1122u64.to_le_bytes());
        assert_eq!(out[8..16], 7i64.to_le_bytes());
        assert_eq!(out[16..19], [24, 0, 8]);
        // The name, its NUL and the padding; nothing after the record.
        assert_eq!(out[19..24], *b"abc\0\0");
        assert_eq!(out[24], 0xff);
        // A name that fills its record leaves room for its NUL.
        assert_eq!(dirent64(1, 1, 4, b"abcd", &mut out), 24);
        assert_eq!(dirent64(1, 1, 4, b"abcde", &mut out), 32);
        assert_eq!(dirent64(1, 1, 4, &[b'x'; 255], &mut out), DIRENT_MAX);
        assert_eq!(out[274..], [0; 6]);
    }
}
