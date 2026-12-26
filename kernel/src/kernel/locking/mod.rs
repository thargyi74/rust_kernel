// SPDX-License-Identifier: GPL-2.0-only
//! Locks that sleep. Linux counterpart: `kernel/locking/`. The spinlock is
//! `foundation::sync::SpinLock`.

pub mod mutex;
