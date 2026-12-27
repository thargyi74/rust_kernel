// SPDX-License-Identifier: GPL-2.0-only
//! Time keeping. Linux counterpart: `kernel/time/`.

pub mod hrtimer;
pub mod posix_timers;
pub mod tick_common;
pub mod timekeeping;
pub mod timer;

pub use tick_common::sched_clock;

use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user};
use klib::uapi::errno::EFAULT;

/// The `struct __kernel_timespec` at user address `at`: seconds and
/// nanoseconds, not checked (`get_timespec64`, `kernel/time/time.c:884`).
pub fn get_timespec64(at: u64) -> Result<(i64, i64), i64> {
    let mut b = [0; 16];
    copy_from_user(&mut b, UserPtr(at)).map_err(|_| -EFAULT)?;
    let word = |i: usize| i64::from_le_bytes(b.as_chunks::<8>().0[i]);
    Ok((word(0), word(1)))
}

/// Writes `(sec, nsec)` to user address `at` (`put_timespec64`,
/// `kernel/time/time.c:915`).
pub fn put_timespec64(at: u64, (sec, nsec): (i64, i64)) -> Result<(), i64> {
    let mut b = [0; 16];
    b[..8].copy_from_slice(&sec.to_le_bytes());
    b[8..].copy_from_slice(&nsec.to_le_bytes());
    copy_to_user(UserPtr(at), &b).map_err(|_| -EFAULT)
}
