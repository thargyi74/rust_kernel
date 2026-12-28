// SPDX-License-Identifier: GPL-2.0-only
//! Where `lseek` moves the position of an open file. Linux counterpart:
//! `fs/read_write.c` (`vfs_llseek`, `generic_file_llseek_size`,
//! `must_set_pos`), `dcache_dir_lseek` in `fs/libfs.c` and `null_lseek` in
//! `drivers/char/mem.c`.

use crate::uapi::errno::{EINVAL, ENXIO, ESPIPE};
use crate::uapi::fs::{SEEK_CUR, SEEK_DATA, SEEK_END, SEEK_HOLE, SEEK_SET};

/// What a position means in an open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    /// Nothing: a pipe or a terminal.
    No,
    /// Nothing either, but the call works: `/dev/null`.
    Null,
    /// A place in something that has no size yet: a directory, or a text of
    /// `/proc`.
    Listing,
    /// A byte of a file that has `size` of them.
    Bytes { size: u64 },
}

/// The new position for `lseek(fd, offset, whence)` on a file at position
/// `pos`. It may be past the end of the file. `-EINVAL` for an unknown
/// `whence`, or for a position that is negative or does not fit in an `i64`;
/// `-ESPIPE` for a file without positions.
///
/// Our files have no holes, so all of a file is data, and the one "hole" is
/// its end. Outside the file, `SEEK_DATA` and `SEEK_HOLE` give `-ENXIO`.
pub fn seek(kind: Seek, pos: u64, offset: i64, whence: u32) -> Result<u64, i64> {
    if whence > SEEK_HOLE {
        return Err(-EINVAL);
    }
    let size = match kind {
        Seek::No => return Err(-ESPIPE),
        Seek::Null => return Ok(0),
        Seek::Listing if whence > SEEK_CUR => return Err(-EINVAL),
        Seek::Listing => 0,
        Seek::Bytes { size } => size,
    };
    match whence {
        SEEK_SET => moved(0, offset),
        SEEK_CUR => moved(pos, offset),
        SEEK_END => moved(size, offset),
        _ => match u64::try_from(offset) {
            Ok(at) if at < size => Ok(if whence == SEEK_DATA { at } else { size }),
            _ => Err(-ENXIO),
        },
    }
}

/// The position `offset` bytes after `base`, or before it.
fn moved(base: u64, offset: i64) -> Result<u64, i64> {
    let at = i64::try_from(base).ok().and_then(|base| base.checked_add(offset));
    at.and_then(|at| u64::try_from(at).ok()).ok_or(-EINVAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: Seek = Seek::Bytes { size: 10 };

    #[test]
    fn seek_in_a_file() {
        let from_4 = |offset, whence| seek(FILE, 4, offset, whence);
        assert_eq!(from_4(3, SEEK_SET), Ok(3));
        assert_eq!(from_4(-1, SEEK_CUR), Ok(3));
        assert_eq!(from_4(2, SEEK_END), Ok(12));
        assert_eq!(from_4(-11, SEEK_END), Err(-EINVAL));
        assert_eq!(from_4(-5, SEEK_CUR), Err(-EINVAL));
        assert_eq!(from_4(-1, SEEK_SET), Err(-EINVAL));
        assert_eq!(from_4(i64::MAX, SEEK_SET), Ok(i64::MAX as u64));
        assert_eq!(from_4(i64::MAX, SEEK_CUR), Err(-EINVAL));
        assert_eq!(from_4(i64::MIN, SEEK_CUR), Err(-EINVAL));
        for whence in [5, u32::MAX] {
            assert_eq!(from_4(0, whence), Err(-EINVAL), "{whence}");
        }
    }

    #[test]
    fn seek_data_and_hole() {
        let any = |offset, whence| seek(FILE, 4, offset, whence);
        assert_eq!(any(3, SEEK_DATA), Ok(3));
        assert_eq!(any(3, SEEK_HOLE), Ok(10));
        for offset in [10, -1] {
            assert_eq!(any(offset, SEEK_DATA), Err(-ENXIO), "{offset}");
            assert_eq!(any(offset, SEEK_HOLE), Err(-ENXIO), "{offset}");
        }
        // An empty file has no byte to find.
        assert_eq!(seek(Seek::Bytes { size: 0 }, 0, 0, SEEK_HOLE), Err(-ENXIO));
    }

    #[test]
    fn seek_elsewhere() {
        assert_eq!(seek(Seek::No, 0, 0, SEEK_SET), Err(-ESPIPE));
        assert_eq!(seek(Seek::No, 0, 0, 5), Err(-EINVAL));
        assert_eq!(seek(Seek::Null, 0, 7, SEEK_SET), Ok(0));
        assert_eq!(seek(Seek::Listing, 1, 2, SEEK_SET), Ok(2));
        assert_eq!(seek(Seek::Listing, 1, 2, SEEK_CUR), Ok(3));
        assert_eq!(seek(Seek::Listing, 1, 0, SEEK_END), Err(-EINVAL));
        assert_eq!(seek(Seek::Listing, 1, 0, SEEK_DATA), Err(-EINVAL));
    }
}
