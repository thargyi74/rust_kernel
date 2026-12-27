// SPDX-License-Identifier: GPL-2.0-only
//! `wait4` options. Linux counterpart: `include/uapi/linux/wait.h`.

// Linux's `__WNOTHREAD`, `__WCLONE` and `__WALL` (`wait.h:12-14`) are `-EINVAL`
// here (M4 plan, Decision 15).
/// Return 0 at once if no child has exited yet (`wait.h:5`).
pub const WNOHANG: i32 = 1;
/// Report stopped children too (`wait.h:6`).
pub const WUNTRACED: i32 = 2;
/// Report children that go on after a stop too (`wait.h:9`).
pub const WCONTINUED: i32 = 8;
