// SPDX-License-Identifier: GPL-2.0-only
//! The events of `poll`. Linux counterpart:
//! `include/uapi/asm-generic/poll.h:6-11`.

/// There is something to read.
pub const POLLIN: u16 = 0x01;
/// A write will not sleep.
pub const POLLOUT: u16 = 0x04;
/// An error, for example a pipe with no reader. Reported without being asked
/// for, as the next two.
pub const POLLERR: u16 = 0x08;
/// The other side has gone.
pub const POLLHUP: u16 = 0x10;
/// The file descriptor is not open.
pub const POLLNVAL: u16 = 0x20;
