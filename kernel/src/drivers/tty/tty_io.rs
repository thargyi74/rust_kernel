// SPDX-License-Identifier: GPL-2.0-only
//! `/dev/console` as an open file. Linux counterpart:
//! `drivers/tty/tty_io.c` (`tty_read` at `:903`, `file_tty_write` at
//! `:1037`). Output only: there is no terminal input before M6.

use crate::fs::file_table::{File, FileOps};
use foundation::console;
use foundation::uaccess::{UserPtr, copy_from_user};
use klib::uapi::errno::{EFAULT, EIO};

/// How much a write copies from user memory at a time, on the stack.
const CHUNK: usize = 256;

/// The console, device 5:1.
pub struct ConsoleFile;

impl FileOps for ConsoleFile {
    /// There is no input, so a read gives `-EIO`; a read of nothing gives 0.
    fn read(&self, _: &File, _: UserPtr, count: usize) -> Result<usize, i64> {
        if count == 0 { Ok(0) } else { Err(-EIO) }
    }

    /// Copies and prints `CHUNK` bytes at a time. A chunk that faults is
    /// not printed; the call returns the bytes printed before it, or
    /// `-EFAULT` if there are none (`iterate_tty_write`, `tty_io.c:1004-1036`,
    /// M4 plan Decision 16).
    fn write(&self, _: &File, buf: UserPtr, count: usize) -> Result<usize, i64> {
        let mut chunk = [0u8; CHUNK];
        let mut done = 0;
        while done < count {
            let n = (count - done).min(CHUNK);
            // `sys_write` checked the whole range, so this does not wrap.
            if copy_from_user(&mut chunk[..n], UserPtr(buf.0 + done as u64)).is_err() {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
            console::write_bytes(&chunk[..n]);
            done += n;
        }
        Ok(count)
    }
}
