// SPDX-License-Identifier: GPL-2.0-only
//! The terminal `ioctl`s we answer. Linux counterpart:
//! `include/uapi/asm-generic/ioctls.h`.
//!
//! **`TIOCSTI` (0x5412) is left out on purpose**: it pushes fake keys into a
//! terminal, which lets one program type commands into another one's shell.

/// Read the settings (`:20`).
pub const TCGETS: u32 = 0x5401;
/// Write the settings now (`:21`).
pub const TCSETS: u32 = 0x5402;
/// The same, after the output is written (`:22`).
pub const TCSETSW: u32 = 0x5403;
/// The same, and throw away the input (`:23`).
pub const TCSETSF: u32 = 0x5404;
/// Make this the controlling terminal (`:33`).
pub const TIOCSCTTY: u32 = 0x540e;
/// Read the foreground process group (`:34`).
pub const TIOCGPGRP: u32 = 0x540f;
/// Set the foreground process group (`:35`).
pub const TIOCSPGRP: u32 = 0x5410;
/// Read the window size (`:38`).
pub const TIOCGWINSZ: u32 = 0x5413;
