// SPDX-License-Identifier: GPL-2.0-only
//! Signal numbers. Linux counterpart: `include/uapi/asm-generic/signal.h`.
//! (Lines: `SIGILL` `:14` to `SIGSEGV` `:22`, `SIGCHLD` `:28`.)

pub const SIGILL: u8 = 4;
pub const SIGTRAP: u8 = 5;
pub const SIGBUS: u8 = 7;
pub const SIGKILL: u8 = 9;
pub const SIGSEGV: u8 = 11;
/// Sent to the parent when a child exits (`signal.h:28`): the only exit
/// signal `clone` accepts in M4.
pub const SIGCHLD: u8 = 17;

/// The name of a signal, for messages.
pub fn signal_name(sig: u8) -> &'static str {
    match sig {
        SIGILL => "SIGILL",
        SIGTRAP => "SIGTRAP",
        SIGBUS => "SIGBUS",
        SIGKILL => "SIGKILL",
        SIGSEGV => "SIGSEGV",
        SIGCHLD => "SIGCHLD",
        _ => "SIG?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_names() {
        assert_eq!(signal_name(SIGSEGV), "SIGSEGV");
        assert_eq!(signal_name(SIGILL), "SIGILL");
        assert_eq!(signal_name(99), "SIG?");
    }
}
