// SPDX-License-Identifier: GPL-2.0-only
//! `write`. Linux counterpart: `fs/read_write.c` (`ksys_write`,
//! `vfs_write`).

use foundation::console;
use foundation::uaccess::{UserPtr, access_ok, copy_from_user};
use klib::uapi::errno::{EBADF, EFAULT};

/// How much `sys_write` copies from user memory at a time, on the stack.
const CHUNK: usize = 256;

/// `write(fd, buf, count)` (`fs/read_write.c:747-751`, `:728-745`,
/// `:667-689`). fds 0, 1 and 2 are the console, as Linux's init has
/// `/dev/console` open read-write on all three (`init/main.c:1632-1644`);
/// any other fd is `-EBADF`. A buffer that `access_ok` refuses is
/// `-EFAULT`, before any output, as in `vfs_write`.
///
/// Then it copies and writes `CHUNK` bytes at a time. A chunk that faults
/// is not written; the call returns the bytes written before it, or
/// `-EFAULT` if there are none, as the tty layer does (`tty_io.c:1004-1036`,
/// M4 plan Decision 16). Otherwise it returns `count`.
pub fn sys_write(fd: u32, buf: u64, count: u64) -> i64 {
    if fd > 2 {
        return -EBADF;
    }
    if !access_ok(buf, count) {
        return -EFAULT;
    }
    let mut chunk = [0u8; CHUNK];
    let mut done = 0;
    while done < count {
        let n = (count - done).min(CHUNK as u64) as usize;
        // `access_ok` passed for the whole range, so `buf + done` does not wrap.
        if copy_from_user(&mut chunk[..n], UserPtr(buf + done)).is_err() {
            return if done > 0 { done as i64 } else { -EFAULT };
        }
        console::write_bytes(&chunk[..n]);
        done += n as u64;
    }
    count as i64
}
