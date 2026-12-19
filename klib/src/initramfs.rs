// SPDX-License-Identifier: GPL-2.0-only
//! The cpio archive that holds the first files, in the `newc` format.
//! Linux counterpart: `init/initramfs.c:197-319` (`parse_header`,
//! `do_header`), with the format in
//! `Documentation/driver-api/early-userspace/buffer-format.rst`.
//!
//! The parser is stricter than Linux's (M5 plan, Decision 2): only the
//! magic `070701`, a zero check field, zero padding, and a trailer
//! followed by nothing but zeros.

use core::fmt;
use core::iter::FusedIterator;

/// The magic of a header without a checksum (`initramfs.c:289`).
pub const NEWC_MAGIC: &[u8; 6] = b"070701";
/// The magic and 13 fields of 8 hex digits (`CPIO_HDRLEN`,
/// `init/initramfs_internal.h:6`).
pub const HEADER_LEN: usize = 110;
/// The name of the entry that ends an archive (`initramfs.c:383`).
pub const TRAILER: &[u8] = b"TRAILER!!!";

/// One entry: every header field but the sizes and the check field, then
/// the name and the body, both borrowed from the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Where the header starts in the archive.
    pub offset: usize,
    pub ino: u32,
    /// The file type and the permission bits.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u32,
    pub mtime: u32,
    pub dev_major: u32,
    pub dev_minor: u32,
    /// The device that a device node names.
    pub rdev_major: u32,
    pub rdev_minor: u32,
    /// The path, without its NUL.
    pub name: &'a [u8],
    pub data: &'a [u8],
}

/// Why an archive was refused, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpioError {
    /// The header of the bad entry. For `DataAfterTrailer` it is the first
    /// nonzero byte, and for `NoTrailer` the archive's length.
    pub offset: usize,
    pub kind: CpioErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpioErrorKind {
    Truncated,
    BadMagic,
    BadHex,
    BadName,
    NonzeroCheck,
    BadPadding,
    NoTrailer,
    TrailerNotEmpty,
    DataAfterTrailer,
}

impl fmt::Display for CpioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at byte {}", self.kind, self.offset)
    }
}

/// The entries of `archive` in order, without the trailer. Nothing comes
/// after the first error.
pub fn entries(archive: &[u8]) -> Entries<'_> {
    Entries { archive, at: 0, done: false }
}

/// See [`entries`].
pub struct Entries<'a> {
    archive: &'a [u8],
    /// The next header.
    at: usize,
    /// After the trailer or an error.
    done: bool,
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>, CpioError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match parse_entry(self.archive, self.at) {
            Ok(Some((entry, next))) => {
                self.at = next;
                Some(Ok(entry))
            }
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

impl FusedIterator for Entries<'_> {}

/// The entry whose header is at `offset`, and the next header's offset;
/// `None` for a good trailer.
fn parse_entry(archive: &[u8], offset: usize) -> Result<Option<(Entry<'_>, usize)>, CpioError> {
    use CpioErrorKind::*;
    if offset == archive.len() {
        return Err(CpioError { offset, kind: NoTrailer });
    }
    let err = |kind| CpioError { offset, kind };
    let header = slice_at(archive, offset, HEADER_LEN).map_err(err)?;
    let (magic, digits) = header.split_at(NEWC_MAGIC.len());
    if magic != NEWC_MAGIC {
        return Err(err(BadMagic));
    }
    let mut fields = [0; 13];
    for (value, digits) in fields.iter_mut().zip(digits.as_chunks::<8>().0) {
        *value = hex_u32(digits).ok_or(err(BadHex))?;
    }
    let [ino, mode, uid, gid, nlink, mtime, filesize, dev_major, dev_minor, rdev_major, rdev_minor, namesize, check] = fields;
    if check != 0 {
        return Err(err(NonzeroCheck));
    }

    let name_at = offset + HEADER_LEN;
    let name = slice_at(archive, name_at, namesize as usize).map_err(err)?;
    let name = match name.split_last() {
        Some((0, name)) if !name.contains(&0) => name,
        _ => return Err(err(BadName)),
    };
    let body_at = skip_padding(archive, name_at + namesize as usize).map_err(err)?;

    if name == TRAILER {
        if filesize != 0 {
            return Err(err(TrailerNotEmpty));
        }
        return match archive[body_at..].iter().position(|&b| b != 0) {
            Some(i) => Err(CpioError { offset: body_at + i, kind: DataAfterTrailer }),
            None => Ok(None),
        };
    }

    let data = slice_at(archive, body_at, filesize as usize).map_err(err)?;
    let next = skip_padding(archive, body_at + data.len()).map_err(err)?;
    let entry =
        Entry { offset, ino, mode, uid, gid, nlink, mtime, dev_major, dev_minor, rdev_major, rdev_minor, name, data };
    Ok(Some((entry, next)))
}

/// `len` bytes of `archive` from `at`.
fn slice_at(archive: &[u8], at: usize, len: usize) -> Result<&[u8], CpioErrorKind> {
    let end = at.checked_add(len).ok_or(CpioErrorKind::Truncated)?;
    archive.get(at..end).ok_or(CpioErrorKind::Truncated)
}

/// The first multiple of 4 from `end` on, with only zeros on the way.
/// Offsets count from the start of the archive, where the first header is.
fn skip_padding(archive: &[u8], end: usize) -> Result<usize, CpioErrorKind> {
    let padding = slice_at(archive, end, end.wrapping_neg() % 4)?;
    if padding.iter().any(|&b| b != 0) {
        return Err(CpioErrorKind::BadPadding);
    }
    Ok(end + padding.len())
}

/// Hex digits of either case, and nothing else (Linux `hex2bin`).
fn hex_u32(digits: &[u8]) -> Option<u32> {
    digits.iter().try_fold(0, |value, &d| Some(value << 4 | char::from(d).to_digit(16)?))
}

#[cfg(test)]
mod tests {
    use super::CpioErrorKind::*;
    use super::*;

    /// Made by macOS's `cpio`, not by our writer (`klib/testdata/README.md`).
    const BSDCPIO: &[u8] = include_bytes!("../testdata/newc-bsdcpio.cpio");

    const REG: u32 = 0o100_644;
    const DIR: u32 = 0o040_755;

    /// The header fields that tests change, by their place in the header.
    const NLINK: usize = 4;
    const FILESIZE: usize = 6;
    const NAMESIZE: usize = 11;
    const CHECK: usize = 12;

    /// One entry as raw header fields, so a test can write headers that no
    /// tool writes.
    #[derive(Clone)]
    struct Raw {
        magic: [u8; 6],
        fields: [u32; 13],
        /// With its NUL.
        name: Vec<u8>,
        data: Vec<u8>,
    }

    impl Raw {
        fn new(name: &str, mode: u32, data: &[u8]) -> Raw {
            let name = [name.as_bytes(), b"\0"].concat();
            let mut fields = [0; 13];
            fields[1] = mode;
            fields[NLINK] = 1;
            fields[FILESIZE] = data.len() as u32;
            fields[NAMESIZE] = name.len() as u32;
            Raw { magic: *NEWC_MAGIC, fields, name, data: data.to_vec() }
        }

        fn set(mut self, field: usize, value: u32) -> Raw {
            self.fields[field] = value;
            self
        }
    }

    fn pad(out: &mut Vec<u8>) {
        out.resize(out.len().next_multiple_of(4), 0);
    }

    /// The entries one after the other, with no trailer.
    fn concat(entries: &[Raw]) -> Vec<u8> {
        let mut out = Vec::new();
        for e in entries {
            out.extend(e.magic);
            for f in e.fields {
                out.extend(format!("{f:08x}").bytes());
            }
            out.extend(&e.name);
            pad(&mut out);
            out.extend(&e.data);
            pad(&mut out);
        }
        out
    }

    fn trailer() -> Raw {
        Raw::new("TRAILER!!!", 0, b"")
    }

    fn archive(entries: &[Raw]) -> Vec<u8> {
        concat(&[entries, &[trailer()]].concat())
    }

    /// The entries before the first error, and that error.
    fn read(archive: &[u8]) -> (Vec<Entry<'_>>, Option<CpioError>) {
        let mut good = Vec::new();
        let mut it = entries(archive);
        while let Some(item) = it.next() {
            match item {
                Ok(e) => good.push(e),
                Err(e) => {
                    assert!(it.next().is_none(), "an entry after {e}");
                    return (good, Some(e));
                }
            }
        }
        assert!(it.next().is_none());
        (good, None)
    }

    /// The first error of `archive`.
    fn error(archive: &[u8]) -> Option<CpioError> {
        read(archive).1
    }

    fn err(kind: CpioErrorKind, offset: usize) -> Option<CpioError> {
        Some(CpioError { offset, kind })
    }

    #[test]
    fn fixture_from_bsdcpio() {
        let (found, error) = read(BSDCPIO);
        assert_eq!(error, None);
        let seen: Vec<(&[u8], u32, &[u8])> = found.iter().map(|e| (e.name, e.mode & 0o170_000, e.data)).collect();
        assert_eq!(
            seen,
            [
                (&b"a"[..], 0o100_000, &b"x"[..]),
                (b"ab", 0o100_000, b"yz"),
                (b"abc", 0o100_000, b"abc"),
                (b"sub", 0o040_000, b""),
                (b"sub/abcd", 0o100_000, b"four"),
            ]
        );
        assert!(found.iter().all(|e| e.offset % 4 == 0));
    }

    #[test]
    fn every_field_is_decoded() {
        let mut raw = Raw::new("x", 0, b"ab");
        raw.fields = [1, 0o100_644, 3, 4, 5, 6, 2, 8, 9, 10, 11, 2, 0];
        let want = Entry {
            offset: 0,
            ino: 1,
            mode: 0o100_644,
            uid: 3,
            gid: 4,
            nlink: 5,
            mtime: 6,
            dev_major: 8,
            dev_minor: 9,
            rdev_major: 10,
            rdev_minor: 11,
            name: b"x",
            data: b"ab",
        };
        assert_eq!(read(&archive(&[raw])), (vec![want], None));
    }

    #[test]
    fn padding_all_four_cases() {
        for name in ["a", "ab", "abc", "abcd"] {
            for body in [&b""[..], b"1", b"12", b"123"] {
                let a = archive(&[Raw::new(name, REG, body), Raw::new("next", REG, b"n")]);
                let (found, error) = read(&a);
                assert_eq!(error, None, "{name} {body:?}");
                let seen: Vec<(&[u8], &[u8])> = found.iter().map(|e| (e.name, e.data)).collect();
                assert_eq!(seen, [(name.as_bytes(), body), (b"next", b"n")]);
            }
        }
    }

    #[test]
    fn every_truncation_is_an_error() {
        // It ends at the trailer's padding: zeros after that would be fine.
        let a = archive(&[Raw::new("d", DIR, b""), Raw::new("d/file", REG, b"hello")]);
        assert_eq!(error(&a), None);
        for n in 0..a.len() {
            assert!(error(&a[..n]).is_some(), "cut to {n} of {} bytes", a.len());
        }
    }

    #[test]
    fn hex_digits() {
        let mut a = archive(&[Raw::new("x", REG, b"")]);
        a[6..14].copy_from_slice(b"00ABcdEF");
        assert_eq!(read(&a).0[0].ino, 0x00ab_cdef);
        for bad in [b'g', b' ', b'+', 0, 0xff] {
            a[13] = bad;
            assert_eq!(error(&a), err(BadHex, 0));
        }
    }

    #[test]
    fn magic() {
        for magic in [b"070702", b"070707"] {
            let first = Raw::new("x", REG, b"");
            let second = concat(std::slice::from_ref(&first)).len();
            let bad = Raw { magic: *magic, ..first.clone() };
            assert_eq!(error(&archive(&[first, bad])), err(BadMagic, second));
        }
    }

    #[test]
    fn nonzero_check_field() {
        assert_eq!(error(&archive(&[Raw::new("x", REG, b"").set(CHECK, 1)])), err(NonzeroCheck, 0));
    }

    #[test]
    fn bad_names() {
        let named = |bytes: &[u8]| {
            let raw = Raw::new("", REG, b"").set(NAMESIZE, bytes.len() as u32);
            error(&archive(&[Raw { name: bytes.to_vec(), ..raw }]))
        };
        assert_eq!(named(b"ab\0"), None);
        assert_eq!(named(b""), err(BadName, 0));
        assert_eq!(named(b"abc"), err(BadName, 0));
        assert_eq!(named(b"a\0b\0"), err(BadName, 0));
        // A size of 0 with a name behind it, too.
        assert_eq!(error(&archive(&[Raw::new("abc", REG, b"").set(NAMESIZE, 0)])), err(BadName, 0));
    }

    #[test]
    fn nonzero_padding() {
        // "ab": the name ends at 113 and the body starts at 116. The body
        // ends at 117 and the next header starts at 120.
        let good = archive(&[Raw::new("ab", REG, b"1")]);
        assert_eq!(error(&good), None);
        for at in [113, 115, 117, 119] {
            let mut a = good.clone();
            assert_eq!(a[at], 0);
            a[at] = 1;
            assert_eq!(error(&a), err(BadPadding, 0), "byte {at}");
        }
    }

    #[test]
    fn trailer_rules() {
        let x = Raw::new("x", REG, b"");
        let no_trailer = concat(std::slice::from_ref(&x));
        let end = no_trailer.len();
        assert_eq!(error(&no_trailer), err(NoTrailer, end));
        assert_eq!(error(b""), err(NoTrailer, 0));

        let full = Raw::new("TRAILER!!!", 0, b"body");
        assert_eq!(error(&concat(&[x.clone(), full])), err(TrailerNotEmpty, end));

        let mut a = archive(&[x]);
        a.extend([0; 512]);
        assert_eq!(error(&a), None);
        let last = a.len();
        a.push(1);
        assert_eq!(error(&a), err(DataAfterTrailer, last));
    }

    #[test]
    fn oversized_filesize() {
        for field in [FILESIZE, NAMESIZE] {
            assert_eq!(error(&archive(&[Raw::new("x", REG, b"1").set(field, u32::MAX)])), err(Truncated, 0));
        }
    }

    #[test]
    fn errors_say_what_and_where() {
        assert_eq!(CpioError { offset: 124, kind: BadMagic }.to_string(), "BadMagic at byte 124");
    }
}
