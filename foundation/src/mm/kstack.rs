// SPDX-License-Identifier: GPL-2.0-only
//! Kernel stacks: `THREAD_SIZE` bytes each, mapped read-write in their own
//! slot of the kernel-stack area in `TTBR1`, with an unmapped `THREAD_SIZE`
//! below, and aligned to `THREAD_ALIGN`, so an overflow faults and the
//! entry code's `THREAD_SHIFT` check reports it. Linux counterpart:
//! `alloc_thread_stack_node` and `free_thread_stack` with `VMAP_STACK`
//! (`kernel/fork.c:333`).

use crate::mm::kernel_pt::{map_kernel, unmap_kernel};
use crate::mm::{Pages, alloc_pages, free_pages, kernel_roots};
use crate::sync::SpinLock;
use klib::bitmap::Bitmap;
use klib::mm::addr::{PAGE_SHIFT, PAGE_SIZE, VirtAddr};
use klib::mm::layout::{KSTACK_SLOTS, THREAD_SHIFT, THREAD_SIZE, kstack_base};
use klib::mm::map::{Access, Attrs, Mapping, MemType};

/// What every word of a new stack holds, so the deepest use can be found
/// later (Linux: `STACK_END_MAGIC` marks only the end; its
/// `stack_not_used` counts zero words from the bottom).
pub(crate) const STACK_PAINT: u64 = 0x57ac_6e9d_57ac_6e9d;

/// The buddy order of one stack.
const ORDER: u8 = (THREAD_SHIFT - PAGE_SHIFT) as u8;

const _: () = assert!(KSTACK_SLOTS.is_multiple_of(64));

/// Which slots of the kernel-stack area are in use.
static SLOTS: SpinLock<Bitmap<{ KSTACK_SLOTS / 64 }>> = SpinLock::new(Bitmap::new());

/// One kernel stack. Dropping it unmaps the stack, flushes the TLB, then
/// frees its pages and its slot, so nothing can reach the old pages: code
/// still running on a dropped stack faults instead of using freed memory.
pub struct KernelStack {
    slot: usize,
    base: VirtAddr,
    /// `Some` until `drop` frees it.
    pages: Option<Pages>,
}

impl KernelStack {
    /// A new, painted stack, or `None` if no slot or no memory is left.
    pub fn new() -> Option<KernelStack> {
        let slot = SLOTS.lock().alloc()?;
        let Some(base) = kstack_base(slot) else {
            SLOTS.lock().free(slot);
            return None;
        };
        let Some(pages) = alloc_pages(ORDER) else {
            SLOTS.lock().free(slot);
            return None;
        };
        let words = kernel_roots().lm.phys_to_virt(pages.addr()).as_u64() as usize as *mut u64;
        for i in 0..(THREAD_SIZE / 8) as usize {
            // SAFETY: `alloc_pages` just gave us these `THREAD_SIZE` bytes,
            // so nothing else uses them, and the linear map covers all RAM
            // read-write. `words` is page-aligned, so aligned for `u64`.
            unsafe { words.add(i).write(STACK_PAINT) };
        }
        let attrs = Attrs { access: Access::ReadWrite, mem: MemType::Normal };
        if map_kernel(&Mapping { va: base, pa: pages.addr(), size: THREAD_SIZE, attrs }).is_err() {
            // Take back whatever part got mapped before the pages go.
            for page in 0..THREAD_SIZE / PAGE_SIZE {
                if let Some(va) = VirtAddr::new(base.as_u64() + page * PAGE_SIZE) {
                    let _ = unmap_kernel(va, PAGE_SIZE);
                }
            }
            free_pages(pages);
            SLOTS.lock().free(slot);
            return None;
        }
        Some(KernelStack { slot, base, pages: Some(pages) })
    }

    /// The lowest address of the stack.
    pub fn bottom(&self) -> u64 {
        self.base.as_u64()
    }

    /// One past the highest address: a new thread's first `sp`.
    pub fn top(&self) -> u64 {
        self.base.as_u64() + THREAD_SIZE
    }

    /// Bytes from the bottom that still hold the paint: never used yet.
    pub fn unused_bytes(&self) -> u64 {
        let Some(pages) = &self.pages else { return 0 };
        let words = kernel_roots().lm.phys_to_virt(pages.addr()).as_u64() as usize as *const u64;
        // SAFETY: the pages are this stack's (`pages` is `Some`), mapped
        // in the linear map for as long as the kernel runs, and
        // `THREAD_SIZE` long.
        unsafe { painted_bytes(words, THREAD_SIZE) }
    }
}

impl Drop for KernelStack {
    fn drop(&mut self) {
        if let Err(e) = unmap_kernel(self.base, THREAD_SIZE) {
            panic!("KernelStack: unmapping slot {} failed: {:?}", self.slot, e);
        }
        if let Some(pages) = self.pages.take() {
            free_pages(pages);
        }
        SLOTS.lock().free(self.slot);
    }
}

/// The painted bytes at the bottom of the `size`-byte stack at `words`,
/// counted up to the first word that is not [`STACK_PAINT`].
///
/// # Safety
///
/// `[words, words + size)` is mapped, readable and 8-byte aligned. It may
/// be a live stack: each word is read once, volatile, and no reference to
/// the memory is made.
pub(crate) unsafe fn painted_bytes(words: *const u64, size: u64) -> u64 {
    let mut n = 0;
    while n < size / 8 {
        // SAFETY: `n < size / 8`, inside the range the caller vouches for.
        if unsafe { words.add(n as usize).read_volatile() } != STACK_PAINT {
            break;
        }
        n += 1;
    }
    n * 8
}
