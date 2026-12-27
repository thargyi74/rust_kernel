// SPDX-License-Identifier: GPL-2.0-only
//! The cpio archive that holds the first files, in the `newc` format.
//! Linux counterpart: `init/initramfs.c:197-319` (`parse_header`,
//! `do_header`), with the format in
//! `Documentation/driver-api/early-userspace/buffer-format.rst`.
//!
//! The parser is stricter than Linux's (M5 plan, Decision 2): only the
//! magic `070701`, a zero check field, zero padding, and a trailer
//! followed by nothing but zeros. [`validate`] then checks what the
//! entries ask for, before the kernel makes any file.

use crate::uapi::limits::{NAME_MAX, PATH_MAX};
use crate::uapi::stat::{S_IFCHR, S_IFDIR, S_IFREG};
use alloc::vec::Vec;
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

/// The most entries an archive may have.
pub const MAX_ENTRIES: usize = 256;
/// The most components a name may have.
pub const MAX_DEPTH: usize = 8;

/// The permission bits of a mode, with set-user-ID, set-group-ID and the
/// sticky bit (Linux `S_IALLUGO`).
const PERM_BITS: u32 = 0o7777;
/// The console's major (`TTYAUX_MAJOR`, `uapi/linux/major.h:19`) and minor
/// number.
const CONSOLE_DEV: (u32, u32) = (5, 1);
/// The number of `/dev/tty`, the caller's own terminal
/// (`drivers/tty/tty_io.c:3648`).
const TTY_DEV: (u32, u32) = (5, 0);
/// The null device's (`MEM_MAJOR`, `uapi/linux/major.h:12`;
/// `drivers/char/mem.c:697`).
const NULL_DEV: (u32, u32) = (1, 3);

/// What an entry makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind<'a> {
    Dir,
    File(&'a [u8]),
    /// `dev/console`.
    Console,
    /// `dev/null`.
    Null,
    /// `dev/tty`. There are no other devices.
    Tty,
    /// One more name of a file: its index in `validate`'s result.
    Link(usize),
}

/// A checked entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node<'a> {
    /// Without a leading `/`.
    pub path: &'a [u8],
    /// The permission bits, `mode & 0o7777`.
    pub perm: u32,
    /// How many names the file has. Not checked for a directory.
    pub nlink: u32,
    pub kind: NodeKind<'a>,
}

/// Why an archive cannot be unpacked. `offset` is the entry's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpackError {
    Cpio(CpioError),
    BadName { offset: usize },
    Duplicate { offset: usize },
    /// The parent is missing, comes later or is not a directory.
    NoParent { offset: usize },
    Unsupported { offset: usize, mode: u32 },
    BodyOnNonFile { offset: usize },
    BadDevice { offset: usize },
    /// The names of one file do not fit together, or some are missing.
    BadLink { offset: usize },
    /// More than `MAX_ENTRIES`.
    TooMany,
    /// More than `MAX_DEPTH`.
    TooDeep { offset: usize },
}

impl fmt::Display for UnpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use UnpackError::*;
        match self {
            Cpio(e) => write!(f, "{e}"),
            BadName { offset } => write!(f, "BadName at byte {offset}"),
            Duplicate { offset } => write!(f, "Duplicate at byte {offset}"),
            NoParent { offset } => write!(f, "NoParent at byte {offset}"),
            Unsupported { offset, mode } => write!(f, "Unsupported mode {mode:#o} at byte {offset}"),
            BodyOnNonFile { offset } => write!(f, "BodyOnNonFile at byte {offset}"),
            BadDevice { offset } => write!(f, "BadDevice at byte {offset}"),
            BadLink { offset } => write!(f, "BadLink at byte {offset}"),
            TooMany => write!(f, "TooMany: over {MAX_ENTRIES} entries"),
            TooDeep { offset } => write!(f, "TooDeep at byte {offset}"),
        }
    }
}

/// Checks every entry of `archive` and says what it makes, in order. Each
/// entry's parent comes before it. Stricter than Linux, which makes what
/// it can and skips the rest (`do_name`, `initramfs.c:370-425`): only
/// directories, regular files, the console, `dev/null` and `dev/tty`.
///
/// A file with several names has one entry for each. They have the same
/// inode number, and the first one holds the data (`maybe_link`,
/// `initramfs.c:355-365`).
pub fn validate(archive: &[u8]) -> Result<Vec<Node<'_>>, UnpackError> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut seen: Vec<Entry> = Vec::new();
    for entry in entries(archive) {
        let entry = entry.map_err(UnpackError::Cpio)?;
        if nodes.len() == MAX_ENTRIES {
            return Err(UnpackError::TooMany);
        }
        let mut node = check_entry(&nodes, &entry)?;
        if let Some(first) = check_link(&seen, &entry)? {
            node.kind = NodeKind::Link(first);
        }
        nodes.push(node);
        seen.push(entry);
    }
    // `check_link` refused every name too many.
    let names = |e: &Entry| seen.iter().filter(|other| same_file(e, other)).count();
    match seen.iter().find(|e| is_linked(e) && names(e) != e.nlink as usize) {
        Some(first) => Err(UnpackError::BadLink { offset: first.offset }),
        None => Ok(nodes),
    }
}

/// Whether `e` says that it is one of several names. A directory's `nlink`
/// counts something else.
fn is_linked(e: &Entry) -> bool {
    e.nlink >= 2 && e.mode & !PERM_BITS != S_IFDIR
}

fn same_file(a: &Entry, b: &Entry) -> bool {
    (a.dev_major, a.dev_minor, a.ino) == (b.dev_major, b.dev_minor, b.ino)
}

/// The index of the entry that `entry` is one more name for, if there is
/// one in `before`. Inode numbers matter only where a linked file is
/// involved, so an archive whose numbers are all 0 is fine.
fn check_link(before: &[Entry], entry: &Entry) -> Result<Option<usize>, UnpackError> {
    let bad = Err(UnpackError::BadLink { offset: entry.offset });
    if is_linked(entry) && entry.mode & !PERM_BITS != S_IFREG {
        return bad;
    }
    let mut names = before.iter().enumerate().filter(|(_, e)| same_file(e, entry) && (is_linked(e) || is_linked(entry)));
    let Some((index, first)) = names.next() else { return Ok(None) };
    let facts = |e: &Entry| (e.mode, e.uid, e.gid, e.nlink);
    // `first` is one name, `names` holds the others in front of this one.
    if facts(first) != facts(entry) || !entry.data.is_empty() || names.count() + 2 > entry.nlink as usize {
        return bad;
    }
    Ok(Some(index))
}

/// What `entry` makes, after the entries in `before`.
fn check_entry<'a>(before: &[Node<'a>], entry: &Entry<'a>) -> Result<Node<'a>, UnpackError> {
    let Entry { offset, name: path, mode, .. } = *entry;
    let components = || path.split(|&b| b == b'/');
    // An empty component is also an empty name, or a `/` at either end.
    // The kernel's path has a `/` before the name and a NUL after it.
    let bad = |c: &[u8]| c.is_empty() || c == b"." || c == b".." || c.len() > NAME_MAX;
    if path.len() > PATH_MAX - 2 || components().any(bad) {
        return Err(UnpackError::BadName { offset });
    }
    if components().count() > MAX_DEPTH {
        return Err(UnpackError::TooDeep { offset });
    }
    if before.iter().any(|n| n.path == path) {
        return Err(UnpackError::Duplicate { offset });
    }
    if let Some(slash) = path.iter().rposition(|&b| b == b'/') {
        let parent = &path[..slash];
        if !before.iter().any(|n| n.path == parent && n.kind == NodeKind::Dir) {
            return Err(UnpackError::NoParent { offset });
        }
    }

    let perm = mode & PERM_BITS;
    // All the bits above the permissions, so a stray high bit is refused.
    let kind = match mode & !PERM_BITS {
        S_IFREG => NodeKind::File(entry.data),
        S_IFDIR | S_IFCHR if !entry.data.is_empty() => return Err(UnpackError::BodyOnNonFile { offset }),
        S_IFDIR => NodeKind::Dir,
        S_IFCHR if path == b"dev/console" && (entry.rdev_major, entry.rdev_minor) == CONSOLE_DEV => NodeKind::Console,
        S_IFCHR if path == b"dev/null" && (entry.rdev_major, entry.rdev_minor) == NULL_DEV => NodeKind::Null,
        S_IFCHR if path == b"dev/tty" && (entry.rdev_major, entry.rdev_minor) == TTY_DEV => NodeKind::Tty,
        S_IFCHR => return Err(UnpackError::BadDevice { offset }),
        _ => return Err(UnpackError::Unsupported { offset, mode }),
    };
    Ok(Node { path, perm, nlink: entry.nlink, kind })
}

#[cfg(test)]
mod tests {
    use super::CpioErrorKind::*;
    use super::*;

    /// Made by macOS's `cpio`, not by our writer (`klib/testdata/README.md`).
    const BSDCPIO: &[u8] = include_bytes!("../testdata/newc-bsdcpio.cpio");

    const REG: u32 = 0o100_644;
    const DIR: u32 = 0o040_755;
    const CHR: u32 = 0o020_600;

    /// The header fields that tests change, by their place in the header.
    const INO: usize = 0;
    const UID: usize = 2;
    const GID: usize = 3;
    const NLINK: usize = 4;
    const FILESIZE: usize = 6;
    const DEV_MAJOR: usize = 7;
    const DEV_MINOR: usize = 8;
    const RDEV_MAJOR: usize = 9;
    const RDEV_MINOR: usize = 10;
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

    fn dir(name: &str) -> Raw {
        Raw::new(name, DIR, b"").set(NLINK, 2)
    }

    fn file(name: &str) -> Raw {
        Raw::new(name, REG, b"data")
    }

    fn device(name: &str, major: u32, minor: u32) -> Raw {
        Raw::new(name, CHR, b"").set(RDEV_MAJOR, major).set(RDEV_MINOR, minor)
    }

    /// `validate`'s error for `good` entries and then `bad`, built from the
    /// bad entry's offset.
    #[track_caller]
    fn refuses(good: &[Raw], bad: Raw, want: impl Fn(usize) -> UnpackError) {
        let offset = concat(good).len();
        assert!(validate(&archive(good)).is_ok());
        assert_eq!(validate(&archive(&[good, &[bad]].concat())), Err(want(offset)));
    }

    #[test]
    fn validate_accepts_the_m5_shape() {
        let a = archive(&[
            dir("dev"),
            device("dev/console", 5, 1),
            dir("etc"),
            file("etc/message"),
            Raw::new("tmp", 0o041_777, b"").set(NLINK, 2),
            Raw::new("init", 0o100_755, b"elf"),
        ]);
        let node = |path, perm, kind| {
            let nlink = if kind == NodeKind::Dir { 2 } else { 1 };
            Node { path, perm, nlink, kind }
        };
        assert_eq!(
            validate(&a),
            Ok(vec![
                node(b"dev", 0o755, NodeKind::Dir),
                node(b"dev/console", 0o600, NodeKind::Console),
                node(b"etc", 0o755, NodeKind::Dir),
                node(b"etc/message", 0o644, NodeKind::File(b"data")),
                node(b"tmp", 0o1777, NodeKind::Dir),
                node(b"init", 0o755, NodeKind::File(b"elf")),
            ])
        );
    }

    #[test]
    fn rejects_absolute() {
        refuses(&[dir("etc")], file("/x"), |offset| UnpackError::BadName { offset });
        refuses(&[], dir("/"), |offset| UnpackError::BadName { offset });
    }

    #[test]
    fn rejects_dot_and_dotdot() {
        for name in [".", "..", "etc/.", "etc/..", "etc/../x", "./x"] {
            refuses(&[dir("etc")], file(name), |offset| UnpackError::BadName { offset });
        }
    }

    #[test]
    fn rejects_empty_component() {
        for name in ["", "etc//x", "etc/"] {
            refuses(&[dir("etc")], file(name), |offset| UnpackError::BadName { offset });
        }
    }

    #[test]
    fn rejects_long_component() {
        refuses(&[file(&"n".repeat(255))], file(&"m".repeat(256)), |offset| UnpackError::BadName { offset });
        // 4095 bytes in short components: `/`, the name and a NUL pass
        // `PATH_MAX`.
        refuses(&[], file(&vec!["a"; 2048].join("/")), |offset| UnpackError::BadName { offset });
    }

    #[test]
    fn rejects_duplicate() {
        refuses(&[file("x")], file("x"), |offset| UnpackError::Duplicate { offset });
        refuses(&[dir("x"), file("y")], dir("x"), |offset| UnpackError::Duplicate { offset });
    }

    #[test]
    fn rejects_missing_parent() {
        refuses(&[dir("etc")], file("usr/x"), |offset| UnpackError::NoParent { offset });
        // A parent that comes later is missing, too.
        let a = archive(&[file("etc/x"), dir("etc")]);
        assert_eq!(validate(&a), Err(UnpackError::NoParent { offset: 0 }));
    }

    #[test]
    fn rejects_file_as_parent() {
        refuses(&[file("x")], file("x/y"), |offset| UnpackError::NoParent { offset });
    }

    #[test]
    fn rejects_symlink_fifo_block() {
        // Also a socket, no type at all, and a bit above the type bits.
        for mode in [0o120_777, 0o010_644, 0o060_600, 0o140_755, 0o644, 0o300_644] {
            refuses(&[], Raw::new("x", mode, b""), |offset| UnpackError::Unsupported { offset, mode });
        }
        // A symlink's body is its target.
        refuses(&[], Raw::new("x", 0o120_777, b"init"), |offset| UnpackError::Unsupported { offset, mode: 0o120_777 });
    }

    #[test]
    fn rejects_body_on_dir_and_dev() {
        refuses(&[], Raw::new("etc", DIR, b"1"), |offset| UnpackError::BodyOnNonFile { offset });
        let console = Raw { data: b"1".to_vec(), ..device("dev/console", 5, 1).set(FILESIZE, 1) };
        refuses(&[dir("dev")], console, |offset| UnpackError::BodyOnNonFile { offset });
    }

    #[test]
    fn three_devices_are_accepted_and_others_are_not() {
        let a = archive(&[dir("dev"), device("dev/console", 5, 1), device("dev/null", 1, 3), device("dev/tty", 5, 0)]);
        let kinds: Vec<_> = validate(&a).unwrap().iter().map(|n| n.kind).collect();
        assert_eq!(kinds, [NodeKind::Dir, NodeKind::Console, NodeKind::Null, NodeKind::Tty]);
        for (name, major, minor) in
            [("dev/null", 1, 5), ("dev/null", 3, 1), ("dev/null", 5, 1), ("dev/console", 1, 3), ("dev/zero", 1, 3), ("null", 1, 3)]
        {
            refuses(&[dir("dev")], device(name, major, minor), |offset| UnpackError::BadDevice { offset });
        }
    }

    #[test]
    fn rejects_other_devices() {
        for (name, major, minor) in [
            ("dev/console", 5, 2),
            ("dev/console", 5, 0),
            ("dev/tty", 5, 1),
            ("dev/tty", 4, 0),
            ("tty", 5, 0),
            ("console", 5, 1),
        ] {
            refuses(&[dir("dev")], device(name, major, minor), |offset| UnpackError::BadDevice { offset });
        }
    }

    /// One of `nlink` names of the file with inode number 7.
    fn link(name: &str, nlink: u32, data: &[u8]) -> Raw {
        Raw::new(name, REG, data).set(INO, 7).set(NLINK, nlink)
    }

    #[test]
    fn links_point_at_the_first_name() {
        let a = archive(&[
            file("other"),
            link("a", 3, b"data"),
            link("b", 3, b""),
            file("between"),
            link("c", 3, b""),
            // The same number on another device is another file.
            link("d", 2, b"two").set(DEV_MINOR, 1),
            link("e", 2, b"").set(DEV_MINOR, 1),
            link("f", 2, b"").set(DEV_MAJOR, 1),
            link("g", 2, b"").set(DEV_MAJOR, 1),
        ]);
        let other = (1, NodeKind::File(b"data"));
        let want = [
            other,
            (3, NodeKind::File(b"data")),
            (3, NodeKind::Link(1)),
            other,
            (3, NodeKind::Link(1)),
            (2, NodeKind::File(b"two")),
            (2, NodeKind::Link(5)),
            (2, NodeKind::File(b"")),
            (2, NodeKind::Link(7)),
        ];
        let kinds: Vec<_> = validate(&a).unwrap().iter().map(|n| (n.nlink, n.kind)).collect();
        assert_eq!(kinds, want);
    }

    #[test]
    fn bad_links_are_refused() {
        // The error is at the entry after `good`. (The first names alone
        // are no good archive, because names are missing.)
        let bad = |good: &[Raw], bad: Raw| {
            let offset = concat(good).len();
            let a = archive(&[good, &[bad]].concat());
            assert_eq!(validate(&a), Err(UnpackError::BadLink { offset }));
        };
        let first = link("a", 2, b"data");
        bad(&[first.clone()], link("b", 2, b"data"));
        bad(&[first.clone()], Raw::new("b", 0o100_755, b"").set(INO, 7).set(NLINK, 2));
        bad(&[first.clone()], link("b", 2, b"").set(UID, 1));
        bad(&[first.clone()], link("b", 2, b"").set(GID, 1));
        bad(&[first.clone()], link("b", 3, b""));
        bad(&[first.clone()], link("b", 1, b""));
        bad(&[link("a", 1, b"data")], link("b", 2, b""));
        bad(&[first.clone(), link("b", 2, b"")], link("c", 2, b""));
        // Only regular files can have two names.
        let dir_7 = dir("d").set(INO, 7);
        bad(&[first.clone()], dir_7.clone());
        bad(&[dir_7], first.clone());
        bad(&[dir("dev"), first], device("dev/console", 5, 1).set(INO, 7).set(NLINK, 2));
        bad(&[dir("dev")], device("dev/console", 5, 1).set(NLINK, 2));

        // Missing names: the error is at the first one.
        let offset = concat(&[file("x")]).len();
        let missing = [file("x"), link("a", 3, b"data"), link("b", 3, b""), file("y")];
        assert_eq!(validate(&archive(&missing)), Err(UnpackError::BadLink { offset }));
        assert_eq!(validate(&archive(&missing[..2])), Err(UnpackError::BadLink { offset }));
        assert_eq!(validate(&archive(&[link("a", u32::MAX, b"")])), Err(UnpackError::BadLink { offset: 0 }));
    }

    #[test]
    fn rejects_too_many() {
        let files: Vec<Raw> = (0..=MAX_ENTRIES).map(|i| file(&format!("f{i}"))).collect();
        assert_eq!(validate(&archive(&files[..MAX_ENTRIES])).map(|nodes| nodes.len()), Ok(256));
        assert_eq!(validate(&archive(&files)), Err(UnpackError::TooMany));
    }

    #[test]
    fn rejects_too_deep() {
        // "d", "d/d", ... with 1 to 8 components.
        let dirs: Vec<Raw> = (1..=MAX_DEPTH).map(|depth| dir(&vec!["d"; depth].join("/"))).collect();
        refuses(&dirs, file(&vec!["d"; MAX_DEPTH + 1].join("/")), |offset| UnpackError::TooDeep { offset });
    }

    #[test]
    fn cpio_errors_pass_through() {
        let a = concat(&[file("x")]);
        let error = CpioError { offset: a.len(), kind: NoTrailer };
        assert_eq!(validate(&a), Err(UnpackError::Cpio(error)));
    }

    #[test]
    fn unpack_errors_say_what_and_where() {
        let cpio = CpioError { offset: 124, kind: BadMagic };
        for (error, text) in [
            (UnpackError::Cpio(cpio), "BadMagic at byte 124"),
            (UnpackError::NoParent { offset: 8 }, "NoParent at byte 8"),
            (UnpackError::Unsupported { offset: 8, mode: 0o120_777 }, "Unsupported mode 0o120777 at byte 8"),
            (UnpackError::TooMany, "TooMany: over 256 entries"),
        ] {
            assert_eq!(error.to_string(), text);
        }
    }
}
