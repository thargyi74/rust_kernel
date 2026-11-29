// SPDX-License-Identifier: GPL-2.0-only
//! User mode: the fixed user window that every program runs in (M3 plan,
//! Decision 2). Linux counterpart: `start_thread`
//! (`arch/arm64/include/asm/processor.h`) and the user-access helpers of
//! `arch/arm64/include/asm/uaccess.h`.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use klib::mm::addr::PhysAddr;
use klib::mm::layout::UserWindow;

/// No window yet. No page-aligned address equals it.
const NONE: u64 = u64::MAX;

/// The window's physical pages, written once by `paging_init` when the MMU
/// is on. Plain loads and stores: one writer, one CPU until M7.
static TEXT: AtomicU64 = AtomicU64::new(NONE);
static STACK: AtomicU64 = AtomicU64::new(NONE);

/// Records where the user window's pages are, once they are mapped.
pub(crate) fn set_window(w: UserWindow) {
    STACK.store(w.stack.as_u64(), Relaxed);
    TEXT.store(w.text.as_u64(), Relaxed);
}

/// The user window, if `paging_init` has mapped it.
#[allow(dead_code)] // first read by run_user in Task 10
pub(crate) fn window() -> Option<UserWindow> {
    let text = TEXT.load(Relaxed);
    if text == NONE {
        return None;
    }
    Some(UserWindow { text: PhysAddr::new(text), stack: PhysAddr::new(STACK.load(Relaxed)) })
}
