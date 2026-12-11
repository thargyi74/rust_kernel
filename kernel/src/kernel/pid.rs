// SPDX-License-Identifier: GPL-2.0-only
//! Process IDs. Linux counterpart: `alloc_pid` in `kernel/pid.c`, without
//! the IDR: PIDs count up from 1 and are never reused (M4 plan).

use crate::kernel::task::Pid;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The next PID to hand out.
static NEXT_PID: AtomicU32 = AtomicU32::new(1);

/// A new PID.
///
/// # Panics
///
/// When all 2^32 - 1 are used.
pub fn alloc_pid() -> Pid {
    // A plain load and store: tasks switch only inside `schedule()`, and no
    // interrupt handler allocates a PID, so nothing runs between the two on
    // the one CPU (until M7).
    let pid = NEXT_PID.load(Relaxed);
    let next = pid.checked_add(1).unwrap_or_else(|| panic!("alloc_pid: out of PIDs"));
    NEXT_PID.store(next, Relaxed);
    pid
}
