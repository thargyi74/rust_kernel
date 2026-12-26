// SPDX-License-Identifier: GPL-2.0-only
//! The terminal's `ioctl`s: its settings and its window size. Linux
//! counterpart: `drivers/tty/tty_ioctl.c` (`tty_mode_ioctl` at `:765`) and
//! `tty_ioctl` (`drivers/tty/tty_io.c:2658`).

use crate::drivers::tty::tty_io::with_tty;
use crate::kernel::sched::wait::wake_all;
use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user};
use klib::drivers::tty::n_tty::Termios;
use klib::uapi::errno::{EFAULT, ENOTTY};
use klib::uapi::ioctls::{TCGETS, TCSETS, TCSETSF, TCSETSW, TIOCGWINSZ};

/// `struct winsize`: rows, columns, and the size in pixels. All 0: nobody
/// has told us (`tiocgwinsz`, `tty_io.c:2281-2289`).
const WINSIZE: [u8; 8] = [0; 8];

/// Request `cmd` with argument `arg`, an address. `-ENOTTY` for a request
/// that we do not know. That is also the answer for the process groups, until
/// Task 22 of the M6 plan, and for `TIOCSTI`, for good.
pub fn tty_ioctl(cmd: u32, arg: u64) -> Result<i64, i64> {
    match cmd {
        TCGETS => {
            let termios = with_tty(|tty| tty.ldisc.termios().to_bytes())?;
            copy_to_user(UserPtr(arg), &termios).map_err(|_| -EFAULT)?;
        }
        // The output has no buffer, so nothing has to be waited for.
        TCSETS | TCSETSW => set_termios(arg, false)?,
        TCSETSF => set_termios(arg, true)?,
        TIOCGWINSZ => copy_to_user(UserPtr(arg), &WINSIZE).map_err(|_| -EFAULT)?,
        _ => return Err(-ENOTTY),
    }
    Ok(0)
}

/// Changes the settings (`set_termios`, `tty_ioctl.c`). With `flush` it
/// throws the unread input away first.
fn set_termios(arg: u64, flush: bool) -> Result<(), i64> {
    let mut bytes = [0; 36];
    copy_from_user(&mut bytes, UserPtr(arg)).map_err(|_| -EFAULT)?;
    let readers = with_tty(|tty| {
        if flush {
            tty.ldisc.flush_input();
        }
        tty.ldisc.set_termios(Termios::from_bytes(&bytes));
        // In raw mode a half-typed line can be read.
        tty.take_readers()
    })?;
    wake_all(readers);
    Ok(())
}
