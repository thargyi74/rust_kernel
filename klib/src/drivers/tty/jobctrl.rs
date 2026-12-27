// SPDX-License-Identifier: GPL-2.0-only
//! What happens to a program in the background that uses the terminal. Linux
//! counterpart: `__tty_check_change` in `drivers/tty/tty_jobctrl.c:33-67`.

use crate::uapi::signal::SIGTTIN;

/// The answer to a process whose group is not in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// It may, as if it were in front.
    Allowed,
    /// `-EIO`.
    Refused,
    /// Its group gets the signal, which stops it by default. The call starts
    /// again afterwards.
    Signal,
}

/// The rule for `sig`: `SIGTTIN` for a read, `SIGTTOU` for a change or a write.
/// `blocked_or_ignored` is what the caller does with `sig`, and `orphaned` is
/// whether nobody could continue its group.
pub fn background_access(sig: u8, blocked_or_ignored: bool, orphaned: bool) -> Access {
    if blocked_or_ignored {
        if sig == SIGTTIN { Access::Refused } else { Access::Allowed }
    } else if orphaned {
        Access::Refused
    } else {
        Access::Signal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uapi::signal::SIGTTOU;

    #[test]
    fn background_table() {
        for (sig, blocked_or_ignored, orphaned, want) in [
            (SIGTTIN, false, false, Access::Signal),
            (SIGTTIN, false, true, Access::Refused),
            (SIGTTIN, true, false, Access::Refused),
            (SIGTTIN, true, true, Access::Refused),
            (SIGTTOU, false, false, Access::Signal),
            (SIGTTOU, false, true, Access::Refused),
            (SIGTTOU, true, false, Access::Allowed),
            (SIGTTOU, true, true, Access::Allowed),
        ] {
            let got = background_access(sig, blocked_or_ignored, orphaned);
            assert_eq!(got, want, "signal {sig}, {blocked_or_ignored}, {orphaned}");
        }
    }
}
