// SPDX-License-Identifier: GPL-2.0-only
//! Powering the machine off from user space. Linux counterpart:
//! `kernel/reboot.c` (`SYSCALL_DEFINE4(reboot, ...)` at `:738-830`,
//! `kernel_power_off` at `:715-725`; its messages start with `reboot: `,
//! the `pr_fmt` at `:8`).

use crate::pr_emerg;
use klib::uapi::errno::EINVAL;
use klib::uapi::reboot::{
    LINUX_REBOOT_CMD_POWER_OFF, LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2, LINUX_REBOOT_MAGIC2A, LINUX_REBOOT_MAGIC2B,
    LINUX_REBOOT_MAGIC2C,
};

/// `reboot(magic1, magic2, cmd, arg)`: both magic numbers must be right,
/// or `-EINVAL` (`reboot.c:750-755`). `LINUX_REBOOT_CMD_POWER_OFF` prints
/// `reboot: Power down` and powers off; it does not return. Every other
/// command is `-EINVAL` in M4 (Decision 15). `arg` is used only by
/// commands M4 does not know.
///
/// Linux first requires `CAP_SYS_BOOT` (`-EPERM`, `reboot.c:746-747`).
/// M4 has no credentials, so any process may power off.
pub fn sys_reboot(magic1: i32, magic2: i32, cmd: u32, _arg: u64) -> i64 {
    // C compares the `int` with an unsigned constant as unsigned.
    let magic2_ok = [LINUX_REBOOT_MAGIC2, LINUX_REBOOT_MAGIC2A, LINUX_REBOOT_MAGIC2B, LINUX_REBOOT_MAGIC2C]
        .contains(&magic2);
    if magic1 as u32 != LINUX_REBOOT_MAGIC1 || !magic2_ok {
        return -EINVAL;
    }
    match cmd {
        LINUX_REBOOT_CMD_POWER_OFF => kernel_power_off(),
        _ => -EINVAL,
    }
}

/// Powers the machine off (`kernel_power_off`, `reboot.c:715-725`). There
/// are no devices to shut down yet.
pub fn kernel_power_off() -> ! {
    pr_emerg!("reboot: Power down");
    foundation::power::power_off()
}
