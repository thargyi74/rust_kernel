// SPDX-License-Identifier: GPL-2.0-only
//! `ioctl`: requests that only some files know. Linux counterpart:
//! `fs/ioctl.c`.

use crate::fs::file::fget;

/// `ioctl(fd, cmd, arg)` (`ioctl.c:583-606`): `-EBADF` if `fd` is not open,
/// `-ENOTTY` if its file does not know `cmd`.
pub fn sys_ioctl(fd: u32, cmd: u32, arg: u64) -> i64 {
    fget(fd).and_then(|file| file.ops().ioctl(&file, cmd, arg)).unwrap_or_else(|e| e)
}
