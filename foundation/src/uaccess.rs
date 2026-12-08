// SPDX-License-Identifier: GPL-2.0-only
//! Reading and writing user memory from the kernel (study note, Q2 A).
//! Every copy checks [`access_ok`] first, then runs the `LDTR`/`STTR`
//! routine, whose faults the exception table turns into [`BadAddress`].
//! So a bad user pointer gives `-EFAULT`, never a kernel fault. Linux
//! counterpart: `arch/arm64/include/asm/uaccess.h` (`access_ok`,
//! `copy_from_user`, `copy_to_user`, `get_user`, `put_user`) and
//! `lib/strncpy_from_user.c`.

use crate::arch;
use klib::mm::layout::TASK_SIZE;

pub use klib::mm::layout::access_ok;

/// An address in user space, as a system call passed it. Nothing is
/// known about it until a copy succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserPtr(pub u64);

impl UserPtr {
    /// The address `n` bytes on, or `None` if it wraps.
    pub fn checked_add(self, n: u64) -> Option<UserPtr> {
        self.0.checked_add(n).map(UserPtr)
    }
}

/// A user address that [`access_ok`] refuses, or where a copy faulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadAddress;

/// Copies `dst.len()` bytes from user address `src` (Linux
/// `copy_from_user`). On an error, part of `dst` may already be written.
pub fn copy_from_user(dst: &mut [u8], src: UserPtr) -> Result<(), BadAddress> {
    let n = dst.len() as u64;
    if !access_ok(src.0, n) {
        return Err(BadAddress);
    }
    // SAFETY: `dst` is a live `&mut [u8]`, so valid for `n` bytes of writes,
    // and no other reference to it exists. `access_ok` passed, so the
    // source lies below `TASK_SIZE`.
    match unsafe { arch::copy_from_user(dst.as_mut_ptr(), src.0, n) } {
        0 => Ok(()),
        _ => Err(BadAddress),
    }
}

/// Copies `src` to user address `dst` (Linux `copy_to_user`). On an
/// error, part of it may already be written.
pub fn copy_to_user(dst: UserPtr, src: &[u8]) -> Result<(), BadAddress> {
    let n = src.len() as u64;
    if !access_ok(dst.0, n) {
        return Err(BadAddress);
    }
    // SAFETY: `src` is a live `&[u8]`, so valid for `n` bytes of reads.
    // `access_ok` passed, so the destination lies below `TASK_SIZE`.
    match unsafe { arch::copy_to_user(dst.0, src.as_ptr(), n) } {
        0 => Ok(()),
        _ => Err(BadAddress),
    }
}

/// Reads a `u64` from user memory (Linux `get_user`). Byte by byte, so
/// not single-copy atomic: fine while no other thread shares the memory.
pub fn get_user_u64(src: UserPtr) -> Result<u64, BadAddress> {
    let mut bytes = [0; 8];
    copy_from_user(&mut bytes, src)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Writes an `i32` to user memory (Linux `put_user`).
pub fn put_user_i32(dst: UserPtr, v: i32) -> Result<(), BadAddress> {
    copy_to_user(dst, &v.to_le_bytes())
}

/// Copies a NUL-terminated string from user memory into `dst`, NUL
/// included if it fits (Linux `strncpy_from_user`,
/// `lib/strncpy_from_user.c:113-152`). Returns its length without the NUL;
/// `dst.len()` means no NUL was found in `dst.len()` bytes. Reading stops
/// at `TASK_SIZE`: a string that runs into it is `BadAddress`.
pub fn strncpy_from_user(dst: &mut [u8], src: UserPtr) -> Result<usize, BadAddress> {
    if src.0 >= TASK_SIZE {
        return Err(BadAddress);
    }
    let max = (TASK_SIZE - src.0).min(dst.len() as u64) as usize;
    for (i, slot) in dst.iter_mut().enumerate().take(max) {
        let mut c = [0; 1];
        copy_from_user(&mut c, UserPtr(src.0 + i as u64))?;
        *slot = c[0];
        if c[0] == 0 {
            return Ok(i);
        }
    }
    // The address space ended before `dst` did, with no NUL.
    if max < dst.len() {
        return Err(BadAddress);
    }
    Ok(dst.len())
}
