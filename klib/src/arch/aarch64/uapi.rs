// SPDX-License-Identifier: GPL-2.0-only
//! What ARM64 programs see differently from others: four flags of `openat`,
//! and the bytes of `struct stat`. Linux counterparts:
//! `arch/arm64/include/uapi/asm/fcntl.h:23-26` and
//! `include/uapi/asm-generic/stat.h:24-50`.

use crate::uapi::stat::Stat;

/// Must be a directory. The generic value is `1 << 16`.
pub const O_DIRECTORY: i32 = 0x4000;
/// Don't follow a link. The generic value is `1 << 17`.
pub const O_NOFOLLOW: i32 = 0x8000;
/// The generic value is `1 << 14`.
pub const O_DIRECT: i32 = 0x1_0000;
/// The generic value is `1 << 15`.
pub const O_LARGEFILE: i32 = 0x2_0000;

/// The size of `struct stat`.
pub const STAT_SIZE: usize = 128;
/// `st_blksize`: the best size for one read or write.
const BLKSIZE: u32 = 4096;

/// The bytes of `struct stat` on arm64 (`cp_new_stat`,
/// `fs/stat.c:466-506`). Everything without a value here is 0, the
/// padding too.
pub fn stat_bytes(s: &Stat) -> [u8; STAT_SIZE] {
    let mut b = [0; STAT_SIZE];
    b[0..8].copy_from_slice(&s.dev.to_le_bytes());
    b[8..16].copy_from_slice(&s.ino.to_le_bytes());
    b[16..20].copy_from_slice(&s.mode.to_le_bytes());
    b[20..24].copy_from_slice(&s.nlink.to_le_bytes());
    b[32..40].copy_from_slice(&s.rdev.to_le_bytes());
    b[48..56].copy_from_slice(&s.size.to_le_bytes());
    b[56..60].copy_from_slice(&BLKSIZE.to_le_bytes());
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
        assert_eq!((u32_at(16), u32_at(20)), (0o100_644, 3));
        assert_eq!((u64_at(32), u64_at(48)), (0x501, 12_289));
        assert_eq!((u32_at(56), u64_at(64)), (4096, 25));
        // Owner, padding, times and the unused end.
        assert!(b[24..32].iter().chain(&b[40..48]).chain(&b[60..64]).chain(&b[72..]).all(|&x| x == 0));
    }

    #[test]
    fn blocks_round_up() {
        let blocks = |size| {
            let b = stat_bytes(&Stat { dev: 0, ino: 0, mode: 0, nlink: 0, rdev: 0, size });
            i64::from_le_bytes(b[64..72].try_into().unwrap())
        };
        assert_eq!([0, 1, 512, 513, 12_288].map(blocks), [0, 1, 1, 2, 24]);
        // No overflow, whatever the size.
        assert_eq!(blocks(i64::MAX), i64::MAX / 512 + 1);
    }
}
