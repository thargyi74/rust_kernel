// SPDX-License-Identifier: GPL-2.0-only
//! Time keeping. Linux counterpart: `kernel/time/`.

pub mod tick_common;

pub use tick_common::sched_clock;
