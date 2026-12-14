// SPDX-License-Identifier: GPL-2.0-only
//! `wait4` options. Linux counterpart: `include/uapi/linux/wait.h`.

/// Return 0 at once if no child has exited yet (`wait.h:5`). With `0`,
/// the only option M4 accepts; Linux's `WUNTRACED`, `WCONTINUED`,
/// `__WNOTHREAD`, `__WCLONE` and `__WALL` (`wait.h:6-14`) are `-EINVAL`
/// here (M4 plan, Decision 15).
pub const WNOHANG: i32 = 1;
