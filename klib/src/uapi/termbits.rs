// SPDX-License-Identifier: GPL-2.0-only
//! The fields of `struct termios`. Linux counterparts:
//! `include/uapi/asm-generic/termbits.h` and `termbits-common.h`.

// Indexes into `c_cc`, the control characters (`termbits.h:42-58`). A
// character with the value 0 is switched off.
pub const VINTR: usize = 0;
pub const VQUIT: usize = 1;
pub const VERASE: usize = 2;
pub const VKILL: usize = 3;
pub const VEOF: usize = 4;
pub const VTIME: usize = 5;
pub const VMIN: usize = 6;
pub const VSTART: usize = 8;
pub const VSTOP: usize = 9;
pub const VSUSP: usize = 10;
pub const VEOL: usize = 11;
pub const VWERASE: usize = 14;
pub const VEOL2: usize = 16;

// `c_iflag` (`termbits-common.h:17`, `termbits.h:62`).
/// `\r` from the keyboard becomes `\n`.
pub const ICRNL: u32 = 0x100;
/// Ctrl-S and Ctrl-Q stop and start the output.
pub const IXON: u32 = 0x400;

// `c_oflag` (`termbits-common.h:21`, `termbits.h:69`).
/// Process the output.
pub const OPOST: u32 = 1;
/// `\n` is written as `\r\n`.
pub const ONLCR: u32 = 4;

// `c_lflag` (`termbits.h:127-141`).
/// Ctrl-C, Ctrl-\ and Ctrl-Z send signals.
pub const ISIG: u32 = 1;
/// Line mode: a reader sees a line when it is finished.
pub const ICANON: u32 = 2;
pub const ECHO: u32 = 8;
/// Erase draws over the byte.
pub const ECHOE: u32 = 0x10;
/// `VKILL` echoes a new line.
pub const ECHOK: u32 = 0x20;
/// Echo `\n` even without `ECHO`.
pub const ECHONL: u32 = 0x40;
/// A write from a program in the background stops it.
pub const TOSTOP: u32 = 0x100;
/// A signal does not empty the input.
pub const NOFLSH: u32 = 0x80;
/// Echo control characters as `^X`.
pub const ECHOCTL: u32 = 0x200;
/// `VKILL` draws over the line.
pub const ECHOKE: u32 = 0x800;
/// The extra characters `VWERASE` and `VEOL2`.
pub const IEXTEN: u32 = 0x8000;
