// SPDX-License-Identifier: GPL-2.0-only
//! What x86-64 programs see differently from others: four flags of `openat`,
//! which have the generic values here, and the bytes of `struct stat`. Linux
//! counterparts: `include/uapi/asm-generic/fcntl.h:50-60` and
//! `arch/x86/include/uapi/asm/stat.h:83-104`.

use crate::uapi::stat::Stat;

pub const O_DIRECT: i32 = 1 << 14;
pub const O_LARGEFILE: i32 = 1 << 15;
/// Must be a directory.
pub const O_DIRECTORY: i32 = 1 << 16;
/// Don't follow a link.
pub const O_NOFOLLOW: i32 = 1 << 17;

/// The size of `struct stat`.
pub const STAT_SIZE: usize = 144;
/// `st_blksize`: the best size for one read or write.
const BLKSIZE: u64 = 4096;

/// The bytes of `struct stat` on x86-64 (`cp_new_stat`,
/// `fs/stat.c:466-506`). Everything without a value here is 0, the
/// padding too.
pub fn stat_bytes(s: &Stat) -> [u8; STAT_SIZE] {
    let mut b = [0; STAT_SIZE];
    b[0..8].copy_from_slice(&s.dev.to_le_bytes());
    b[8..16].copy_from_slice(&s.ino.to_le_bytes());
    b[16..24].copy_from_slice(&u64::from(s.nlink).to_le_bytes());
    b[24..28].copy_from_slice(&s.mode.to_le_bytes());
    b[40..48].copy_from_slice(&s.rdev.to_le_bytes());
    b[48..56].copy_from_slice(&s.size.to_le_bytes());
    b[56..64].copy_from_slice(&BLKSIZE.to_le_bytes());
    // `st_blocks` counts 512-byte blocks.
    let blocks = s.size / 512 + i64::from(s.size % 512 != 0);
    b[64..72].copy_from_slice(&blocks.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_layout() {
        let stat = Stat { dev: 0x11, ino: 0x22, mode: 0o100_644, nlink: 3, rdev: 0x501, size: 12_289 };
        let b = stat_bytes(&stat);
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        assert_eq!((u64_at(0), u64_at(8)), (0x11, 0x22));
        assert_eq!((u64_at(16), u32_at(24)), (3, 0o100_644));
        assert_eq!((u64_at(40), u64_at(48)), (0x501, 12_289));
        assert_eq!((u64_at(56), u64_at(64)), (4096, 25));
        // Owner, padding, times and the unused end.
        assert!(b[28..40].iter().chain(&b[72..]).all(|&x| x == 0));
    }

    #[test]
    fn open_flags() {
        assert_eq!((O_DIRECT, O_LARGEFILE, O_DIRECTORY, O_NOFOLLOW), (0x4000, 0x8000, 0x1_0000, 0x2_0000));
    }
}
