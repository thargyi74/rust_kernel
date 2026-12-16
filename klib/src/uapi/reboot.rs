// SPDX-License-Identifier: GPL-2.0-only
//! `reboot`'s magic numbers and commands. Linux counterpart:
//! `include/uapi/linux/reboot.h`.

/// The first magic number `reboot` requires (`reboot.h:9`). It does not
/// fit an `int`, so the kernel compares it as unsigned, as C's promotion
/// does.
pub const LINUX_REBOOT_MAGIC1: u32 = 0xfee1_dead;
/// The second magic number: any one of these four (`reboot.h:10-13`).
pub const LINUX_REBOOT_MAGIC2: i32 = 672_274_793;
pub const LINUX_REBOOT_MAGIC2A: i32 = 85_072_278;
pub const LINUX_REBOOT_MAGIC2B: i32 = 369_367_448;
pub const LINUX_REBOOT_MAGIC2C: i32 = 537_993_216;
/// Stop the system and power it off (`reboot.h:33`): the only command M4
/// knows (M4 plan, Decision 15).
pub const LINUX_REBOOT_CMD_POWER_OFF: u32 = 0x4321_fedc;
