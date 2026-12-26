// SPDX-License-Identifier: GPL-2.0-only
//! What the flags of `openat` and `pipe2` ask for. Linux counterparts:
//! `build_open_how` and `build_open_flags` (`fs/open.c:1185-1355`) and
//! `__do_pipe_flags` (`fs/pipe.c:1065-1098`).
//!
//! Linux ignores the bits it does not know. We refuse them, and the known
//! flags we do not support, with `-EINVAL` (M5 plan, Decision 6): a program
//! learns at once that a flag does nothing.

use crate::uapi::errno::EINVAL;
use crate::uapi::fcntl::{
    O_ACCMODE, O_APPEND, O_CLOEXEC, O_CREAT, O_DIRECTORY, O_EXCL, O_LARGEFILE, O_NOCTTY, O_NONBLOCK, O_RDWR, O_TRUNC, O_WRONLY,
};

/// What `openat` takes. `O_LARGEFILE` and `O_NOCTTY` change nothing here:
/// Linux sets the first one itself on 64-bit (`open.c:1437-1438`), and
/// there is no controlling terminal yet.
const OPEN_FLAGS: i32 = O_ACCMODE
    | O_CREAT
    | O_EXCL
    | O_NOCTTY
    | O_TRUNC
    | O_APPEND
    | O_NONBLOCK
    | O_DIRECTORY
    | O_LARGEFILE
    | O_CLOEXEC;

/// The flags of an `openat` that this kernel can carry out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenFlags {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    /// Only set with `create`: Linux ignores `O_EXCL` without `O_CREAT`.
    pub excl: bool,
    pub trunc: bool,
    /// Every write goes to the end of the file.
    pub append: bool,
    pub directory: bool,
    pub cloexec: bool,
    pub nonblock: bool,
    /// The permission bits of a file this call creates; 0 without `create`.
    pub mode: u32,
}

impl OpenFlags {
    /// The open needs write permission. `O_TRUNC` changes the file even
    /// with `O_RDONLY` (`open.c:1308-1310`).
    pub fn may_write(&self) -> bool {
        self.write || self.trunc
    }
}

/// Decodes `openat`'s flags and mode. `-EINVAL` for a flag we do not take,
/// for access mode 3, and for `O_CREAT` with `O_DIRECTORY`, which would
/// make a regular file (`open.c:1254-1255`).
pub fn build_open_flags(flags: i32, mode: u16) -> Result<OpenFlags, i64> {
    let has = |flag| flags & flag != 0;
    let access = flags & O_ACCMODE;
    if has(!OPEN_FLAGS) || access == O_ACCMODE || has(O_CREAT) && has(O_DIRECTORY) {
        return Err(-EINVAL);
    }
    Ok(OpenFlags {
        read: access != O_WRONLY,
        write: access == O_WRONLY || access == O_RDWR,
        create: has(O_CREAT),
        excl: has(O_EXCL) && has(O_CREAT),
        trunc: has(O_TRUNC),
        append: has(O_APPEND),
        directory: has(O_DIRECTORY),
        cloexec: has(O_CLOEXEC),
        nonblock: has(O_NONBLOCK),
        // `S_IALLUGO`, and only for a call that can create (`open.c:1189-1197`).
        mode: if has(O_CREAT) { u32::from(mode) & 0o7777 } else { 0 },
    })
}

/// The flags of a `pipe2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeFlags {
    pub cloexec: bool,
    pub nonblock: bool,
}

/// Decodes `pipe2`'s flags. `-EINVAL` for any other flag
/// (`__do_pipe_flags`, `pipe.c:1070-1071`).
pub fn pipe2_flags(flags: i32) -> Result<PipeFlags, i64> {
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return Err(-EINVAL);
    }
    Ok(PipeFlags { cloexec: flags & O_CLOEXEC != 0, nonblock: flags & O_NONBLOCK != 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RDONLY: OpenFlags = OpenFlags {
        read: true,
        write: false,
        create: false,
        excl: false,
        trunc: false,
        append: false,
        directory: false,
        cloexec: false,
        nonblock: false,
        mode: 0,
    };

    // The tests use numbers: they are the ABI, and arm64's differ from the
    // generic ones.

    #[test]
    fn access_modes() {
        assert_eq!(build_open_flags(0, 0), Ok(RDONLY));
        assert_eq!(build_open_flags(1, 0), Ok(OpenFlags { read: false, write: true, ..RDONLY }));
        assert_eq!(build_open_flags(2, 0), Ok(OpenFlags { write: true, ..RDONLY }));
    }

    #[test]
    fn each_flag_sets_its_field() {
        assert_eq!(build_open_flags(0x40, 0), Ok(OpenFlags { create: true, ..RDONLY }));
        assert_eq!(build_open_flags(0xc0, 0), Ok(OpenFlags { create: true, excl: true, ..RDONLY }));
        assert_eq!(build_open_flags(0x200, 0), Ok(OpenFlags { trunc: true, ..RDONLY }));
        assert_eq!(build_open_flags(0x800, 0), Ok(OpenFlags { nonblock: true, ..RDONLY }));
        assert_eq!(build_open_flags(0x4000, 0), Ok(OpenFlags { directory: true, ..RDONLY }));
        assert_eq!(build_open_flags(0x8_0000, 0), Ok(OpenFlags { cloexec: true, ..RDONLY }));
    }

    #[test]
    fn largefile_and_noctty_are_accepted() {
        assert_eq!(build_open_flags(0x2_0000, 0), Ok(RDONLY));
        assert_eq!(build_open_flags(0x100, 0), Ok(RDONLY));
    }

    #[test]
    fn o_append_is_accepted() {
        assert_eq!(build_open_flags(0x400, 0), Ok(OpenFlags { append: true, ..RDONLY }));
        let write = OpenFlags { read: false, write: true, append: true, ..RDONLY };
        assert_eq!(build_open_flags(0x401, 0), Ok(write));
        // It is no write by itself.
        assert_eq!(build_open_flags(0x400, 0).map(|f| f.may_write()), Ok(false));
    }

    #[test]
    fn excl_without_creat_is_ignored() {
        assert_eq!(build_open_flags(0x80, 0), Ok(RDONLY));
    }

    #[test]
    fn rejected_flags() {
        // O_NOFOLLOW, O_DIRECT, an unknown bit, the sign bit and
        // access mode 3.
        for flags in [0x8000, 0x1_0000, 0x4000_0000, i32::MIN, 3] {
            assert_eq!(build_open_flags(flags, 0), Err(-EINVAL), "{flags:#x}");
            assert_eq!(build_open_flags(flags | 0x40, 0o644), Err(-EINVAL), "{flags:#x} with O_CREAT");
        }
    }

    #[test]
    fn creat_with_directory_is_einval() {
        assert_eq!(build_open_flags(0x4040, 0o755), Err(-EINVAL));
    }

    #[test]
    fn mode_only_with_creat() {
        assert_eq!(build_open_flags(0, 0o644), Ok(RDONLY));
        assert_eq!(build_open_flags(0x40, 0o644).map(|f| f.mode), Ok(0o644));
        assert_eq!(build_open_flags(0x40, 0xffff).map(|f| f.mode), Ok(0o7777));
    }

    #[test]
    fn trunc_needs_write() {
        let may_write = |flags| build_open_flags(flags, 0).map(|f| f.may_write());
        assert_eq!(may_write(0), Ok(false));
        assert_eq!(may_write(0x40), Ok(false));
        assert_eq!(may_write(0x200), Ok(true));
        assert_eq!(may_write(1), Ok(true));
        assert_eq!(may_write(2), Ok(true));
    }

    #[test]
    fn pipe2_flags_cases() {
        let flags = |cloexec, nonblock| Ok(PipeFlags { cloexec, nonblock });
        assert_eq!(pipe2_flags(0), flags(false, false));
        assert_eq!(pipe2_flags(0x8_0000), flags(true, false));
        assert_eq!(pipe2_flags(0x800), flags(false, true));
        assert_eq!(pipe2_flags(0x8_0800), flags(true, true));
        // O_WRONLY, O_DIRECT (Linux has packet pipes) and the sign bit.
        for bad in [1, 0x1_0000, i32::MIN] {
            assert_eq!(pipe2_flags(bad), Err(-EINVAL), "{bad:#x}");
        }
    }
}
