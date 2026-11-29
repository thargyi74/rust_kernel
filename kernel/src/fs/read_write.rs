// SPDX-License-Identifier: GPL-2.0-only
//! `write`. Linux counterpart: `fs/read_write.c` (`ksys_write`,
//! `vfs_write`).

use foundation::console;
use foundation::user::{access_ok, copy_from_user};
use klib::uapi::errno::{EBADF, EFAULT};

/// How much `sys_write` copies from user memory at a time, on the stack.
const CHUNK: usize = 256;

/// `write(fd, buf, count)` (`fs/read_write.c:747-751`, `:728-745`,
/// `:667-689`). fds 0, 1 and 2 are the console, as Linux's init has
/// `/dev/console` open read-write on all three (`init/main.c:1632-1644`);
/// any other fd is `-EBADF`. A buffer outside the user window is `-EFAULT`,
/// before any output, as `vfs_write`'s `access_ok` check is. Returns
/// `count`.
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
        // `access_ok` passed for the whole range, so every chunk is inside.
        if copy_from_user(&mut chunk[..n], buf + done).is_err() {
            return -EFAULT;
        }
        console::write_bytes(&chunk[..n]);
        done += n as u64;
    }
    count as i64
}
