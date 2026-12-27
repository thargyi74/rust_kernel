// SPDX-License-Identifier: GPL-2.0-only
//! From a device number to its driver. Linux counterpart:
//! `fs/char_dev.c` (`chrdev_open` at `:370-416`).

use crate::drivers::char::mem::NullFile;
use crate::drivers::tty::tty_io::ConsoleFile;
use crate::drivers::tty::tty_jobctrl::check_own_terminal;
use crate::fs::file_table::FileOps;
use alloc::boxed::Box;
use klib::uapi::errno::ENXIO;

/// The operations of character device `major:minor`; `-ENXIO` if it has no
/// driver. Device 5:0, `/dev/tty`, is the terminal of the caller's session, and
/// `-ENXIO` if that has none.
pub fn chrdev_open(major: u32, minor: u32) -> Result<Box<dyn FileOps>, i64> {
    match (major, minor) {
        (1, 3) => Ok(Box::new(NullFile)),
        (5, 0) => {
            check_own_terminal()?;
            Ok(Box::new(ConsoleFile))
        }
        (5, 1) => Ok(Box::new(ConsoleFile)),
        _ => Err(-ENXIO),
    }
}
