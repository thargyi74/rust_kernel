// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: `kernel/` (the hardware-independent core).

pub mod entry;
pub mod exit;
pub mod fork;
pub mod irq;
pub mod locking;
pub mod panic;
pub mod pid;
pub mod printk;
pub mod reboot;
pub mod sched;
pub mod signal;
pub mod smp;
pub mod softirq;
pub mod sys;
pub mod syscall;
pub mod task;
pub mod umh;
