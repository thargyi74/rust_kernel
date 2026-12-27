// SPDX-License-Identifier: GPL-2.0-only
//! Linux counterpart: none exactly; like the page and `kmalloc` checks of
//! `lib/test_meminit.c`, run on the real allocators.

use crate::pr_info;
use alloc::boxed::Box;
use alloc::format;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use foundation::mm::kstack::KernelStack;
use foundation::mm::user_pt::{UserMapError, UserPageTable, activate_kernel_table};
use foundation::mm::{Pages, alloc_pages, free_pages, kernel_translate, nr_free_pages};
use foundation::uaccess::{
    BadAddress, Dest, Source, UserPtr, copy_from_user, copy_to_user, get_user_u64, put_user_i32, strncpy_from_user,
};
use klib::mm::addr::VirtAddr;
use klib::mm::layout::{TASK_SIZE, THREAD_ALIGN, THREAD_SIZE};
use klib::mm::buddy::MAX_PAGE_ORDER;
use klib::mm::map::Access;
use klib::prandom::XorShift64;

/// Blocks the random test holds at most.
const HELD: usize = 64;
/// Blocks one drain may hold. The drain takes the biggest blocks first, so
/// a few hundred blocks hold all of memory, not ~130,000 single pages. A
/// heap `Vec` would take its pages from the pool being drained, and the
/// boot stack is only 64 KiB.
const DRAINED: usize = 512;

/// Checks the page allocator once it holds all free memory.
pub fn page_alloc_selftest() {
    let start = nr_free_pages();
    // The blocks before anything is split. A top-down drain splits
    // nothing, so it also leaves the free lists as they were.
    let pristine = drain();
    assert_eq!(pristine.1, start, "page allocator self-test: drained pages != free pages");

    // 1. Random alloc/free steps, which split blocks, then free everything.
    let mut rng = XorShift64::new(7);
    let mut held: [Option<Pages>; HELD] = [const { None }; HELD];
    for _ in 0..2_000 {
        let slot = &mut held[rng.below(HELD as u64) as usize];
        match slot.take() {
            Some(pages) => free_pages(pages),
            None => *slot = alloc_pages(rng.below(MAX_PAGE_ORDER as u64 + 1) as u8),
        }
    }
    held.iter_mut().filter_map(Option::take).for_each(free_pages);
    assert_eq!(nr_free_pages(), start, "page allocator self-test: random steps lost pages");

    // 2. Freeing must have merged every split block back: a drain finds
    //    the same blocks as before step 1.
    assert_eq!(drain(), pristine, "page allocator self-test: blocks did not merge back");
    assert_eq!(nr_free_pages(), start, "page allocator self-test: draining lost pages");
    pr_info!("rust_kernel: page allocator self-test OK ({} pages)", pristine.1);
}

/// Allocates blocks from order `MAX_PAGE_ORDER` down to 0, each order until
/// `None`, checks that no page is left, frees them all and returns
/// (blocks, pages).
fn drain() -> (usize, u64) {
    let mut held: [Option<Pages>; DRAINED] = [const { None }; DRAINED];
    let (mut blocks, mut pages) = (0, 0);
    for order in (0..=MAX_PAGE_ORDER).rev() {
        while let Some(block) = alloc_pages(order) {
            let slot = held.get_mut(blocks).expect("page allocator self-test: more blocks than the drain holds");
            pages += block.size() / 4096;
            *slot = Some(block);
            blocks += 1;
        }
    }
    assert_eq!(nr_free_pages(), 0, "page allocator self-test: pages left after the drain");
    held.iter_mut().filter_map(Option::take).for_each(free_pages);
    (blocks, pages)
}

/// Checks the heap: the slab path, the page path and alignment.
pub fn heap_selftest() {
    let mut v: Vec<u32> = Vec::new();
    for i in 0..10_000 {
        v.push(i);
    }
    assert_eq!(v.iter().sum::<u32>(), 49_995_000, "heap self-test: Vec sum");
    let b = Box::new([7u8; 100]);
    assert!(b.iter().all(|&x| x == 7), "heap self-test: Box contents");
    let a = Arc::new(5u32);
    let a2 = Arc::clone(&a);
    assert_eq!(Arc::strong_count(&a), 2, "heap self-test: Arc strong_count");
    drop(a2);
    let s = format!("{}-{}", "heap", 42);
    assert_eq!(s, "heap-42", "heap self-test: format!");

    // The page path: more than the largest size class. Its pages go back.
    let before = nr_free_pages();
    {
        let big = vec![0xa5u8; 100_000];
        assert!(big.capacity() >= 100_000 && big.iter().all(|&x| x == 0xa5), "heap self-test: big Vec");
    }
    assert_eq!(nr_free_pages(), before, "heap self-test: big Vec pages not given back");

    #[repr(align(4096))]
    struct Aligned([u8; 16]);
    let al = Box::new(Aligned([1; 16]));
    assert_eq!(&*al as *const Aligned as usize % 4096, 0, "heap self-test: Box alignment");
    assert_eq!(al.0[15], 1);
    pr_info!("rust_kernel: heap self-test OK");
}

/// Checks a vmapped kernel stack: its size and alignment, the unmapped
/// guard below it, its paint, and that dropping it gives every page back.
pub fn kstack_selftest() {
    // The first stack makes the area's page tables, which stay. After it,
    // a stack costs only its own pages.
    drop(KernelStack::new().expect("kernel stack self-test: no stack"));
    let before = nr_free_pages();
    let stack = KernelStack::new().expect("kernel stack self-test: no stack");
    let (bottom, top) = (stack.bottom(), stack.top());
    assert_eq!(top - bottom, THREAD_SIZE, "kernel stack self-test: size");
    assert_eq!(bottom % THREAD_ALIGN, 0, "kernel stack self-test: alignment");
    let va = |a: u64| VirtAddr::new(a).expect("kernel stack self-test: bad address");
    assert!(kernel_translate(va(bottom)).is_some(), "kernel stack self-test: bottom not mapped");
    assert!(kernel_translate(va(top - 8)).is_some(), "kernel stack self-test: top not mapped");
    assert!(kernel_translate(va(bottom - 4096)).is_none(), "kernel stack self-test: guard page mapped");
    assert_eq!(stack.unused_bytes(), THREAD_SIZE, "kernel stack self-test: not painted");
    assert!(nr_free_pages() < before, "kernel stack self-test: no pages taken");
    drop(stack);
    assert!(kernel_translate(va(bottom)).is_none(), "kernel stack self-test: still mapped after drop");
    assert_eq!(nr_free_pages(), before, "kernel stack self-test: pages not given back");
    pr_info!("rust_kernel: kernel stack self-test OK");
}

/// Checks a process page table: map, write and read across a page
/// boundary, `duplicate`, and a real hardware walk with the copy loaded,
/// read with `LDTR` through the exception-table copy. The kernel keeps
/// running while the copy is loaded, so the shared kernel slot works.
/// Dropping both gives every page back. Linux has no such boot test.
pub fn user_page_table_selftest() {
    const VA: u64 = 0x1000_0000;
    let before = nr_free_pages();
    let mut pt = UserPageTable::new().expect("user page table self-test: no table");
    for page in [VA, VA + 4096] {
        pt.map_zeroed(page, Access::UserReadWrite).expect("user page table self-test: map");
    }
    assert_eq!(pt.mapped_pages(), 2, "user page table self-test: mapped pages");
    assert_eq!(
        pt.map_zeroed(VA, Access::UserReadWrite),
        Err(UserMapError::AlreadyMapped),
        "user page table self-test: mapped twice"
    );
    assert_eq!(
        pt.map_zeroed(VA + 8192, Access::ReadWrite),
        Err(UserMapError::NotUser),
        "user page table self-test: kernel access"
    );
    assert_eq!(pt.write(VA + 8000, &[0; 400]), Err(UserMapError::NotMapped), "user page table self-test: past the end");
    let first: [u8; 64] = core::array::from_fn(|i| i as u8 + 1);
    let second: [u8; 64] = core::array::from_fn(|i| 200 - i as u8);
    let at = VA + 4096 - 32;
    pt.write(at, &first).expect("user page table self-test: write");
    let mut buf = [0u8; 64];
    pt.read(at, &mut buf).expect("user page table self-test: read");
    assert_eq!(buf, first, "user page table self-test: read back");

    let copy = pt.duplicate().expect("user page table self-test: duplicate");
    assert_eq!(copy.mapped_pages(), 2, "user page table self-test: copy's pages");
    pt.write(at, &second).expect("user page table self-test: write");
    copy.read(at, &mut buf).expect("user page table self-test: read the copy");
    assert_eq!(buf, first, "user page table self-test: the copy shares a page");

    copy.activate();
    buf.fill(0);
    let read = copy_from_user(&mut buf[..32], UserPtr(VA + 0xff0));
    activate_kernel_table();
    read.expect("user page table self-test: copy_from_user with the copy loaded");
    // `at` is `VA + 0xfe0`, so the read starts 16 bytes into `first`.
    assert_eq!(buf[..32], first[16..48], "user page table self-test: LDTR through the copy");

    // A table dropped while it is loaded loads the kernel's own first (M4
    // plan, Decision 8): the read after the drop walks the kernel table,
    // which maps nothing at `VA`.
    copy.activate();
    drop(copy);
    assert_eq!(
        copy_from_user(&mut buf[..8], UserPtr(VA + 0xff0)),
        Err(BadAddress),
        "user page table self-test: a dropped table is still loaded"
    );
    drop(pt);
    assert_eq!(nr_free_pages(), before, "user page table self-test: pages not given back");
    pr_info!("rust_kernel: user page table self-test OK");
}

/// Checks the user copies on a process table of its own, loaded for the
/// test: a read-write page at `0x7f_f000` with nothing above it, and a
/// read-execute page at `0x40_0000`. Round trips through `LDTR`/`STTR`,
/// and faults that come back as `BadAddress` through the exception table,
/// not as an oops. It runs before the kernel's hooks are installed, so a
/// translation fault goes straight to the fix-up. Linux has no such boot
/// test; `lib/test_user_copy.c` is close.
pub fn uaccess_selftest() {
    const RW_PAGE: u64 = 0x7f_f000;
    const TEXT: u64 = 0x40_0000;
    let before = nr_free_pages();
    let mut pt = UserPageTable::new().expect("uaccess self-test: no table");
    pt.map_zeroed(RW_PAGE, Access::UserReadWrite).expect("uaccess self-test: map");
    pt.map_zeroed(TEXT, Access::UserReadExecute).expect("uaccess self-test: map");
    pt.activate();
    let stack = UserPtr(RW_PAGE);
    let last = UserPtr(RW_PAGE + 4096 - 8);
    put_user_i32(last, -5).expect("uaccess self-test: put_user");
    assert_eq!(get_user_u64(last).map(|v| v as u32 as i32), Ok(-5), "uaccess self-test: get_user");
    copy_to_user(stack, b"hello\0").expect("uaccess self-test: copy_to_user");
    let mut buf = [0xff_u8; 16];
    copy_from_user(&mut buf[..6], stack).expect("uaccess self-test: copy_from_user");
    assert_eq!(&buf[..6], b"hello\0", "uaccess self-test: round trip");
    buf.fill(0xff);
    assert_eq!(strncpy_from_user(&mut buf, stack), Ok(5), "uaccess self-test: strncpy");
    assert_eq!(&buf[..6], b"hello\0", "uaccess self-test: strncpy bytes");
    assert_eq!(strncpy_from_user(&mut buf[..3], stack), Ok(3), "uaccess self-test: strncpy without a NUL");

    // Each routine faults, and the fault comes back as `BadAddress`.
    let unmapped = UserPtr(0x50_0000);
    assert_eq!(copy_from_user(&mut buf[..1], unmapped), Err(BadAddress), "uaccess self-test: LDTR fault");
    assert_eq!(copy_to_user(unmapped, b"x"), Err(BadAddress), "uaccess self-test: STTR fault");
    assert_eq!(put_user_i32(UserPtr(TEXT), 1), Err(BadAddress), "uaccess self-test: read-only text");
    assert_eq!(copy_to_user(last, &[0; 16]), Err(BadAddress), "uaccess self-test: off the end");
    assert_eq!(strncpy_from_user(&mut buf, unmapped), Err(BadAddress), "uaccess self-test: strncpy fault");
    // `access_ok` refuses these before any access.
    assert_eq!(get_user_u64(UserPtr(0x4008_0000)), Err(BadAddress), "uaccess self-test: kernel address");
    assert_eq!(strncpy_from_user(&mut buf, UserPtr(TASK_SIZE)), Err(BadAddress), "uaccess self-test: TASK_SIZE");

    // The ways of a read and a write to a list of buffers, and to the kernel.
    let two = [(stack, 3), (last, 8)];
    assert_eq!(Dest::Pieces(&two).put(1, b"abcd"), 4, "uaccess self-test: put across a border");
    copy_from_user(&mut buf[..3], stack).expect("uaccess self-test: first piece");
    copy_from_user(&mut buf[3..5], last).expect("uaccess self-test: second piece");
    assert_eq!(&buf[..5], b"habcd", "uaccess self-test: put across a border, bytes");
    assert_eq!(Dest::Pieces(&two).put(10, b"xy"), 1, "uaccess self-test: put to the end");
    assert_eq!(Dest::Pieces(&two).put(11, b"x"), 0, "uaccess self-test: put past the last piece");
    let bad = [(stack, 3), (unmapped, 8)];
    assert_eq!(Dest::Pieces(&bad).put(0, b"abcdef"), 3, "uaccess self-test: put to a bad second piece");
    assert_eq!(Dest::User(UserPtr(u64::MAX)).put(1, b"x"), 0, "uaccess self-test: put wraps");
    assert_eq!(Dest::Kernel(&mut buf[..4]).put(2, b"xyz"), 0, "uaccess self-test: put past a slice");
    let source = Source::Kernel(b"abc");
    assert_eq!(source.get(1, &mut buf[..3]), Err(BadAddress), "uaccess self-test: get past a slice");
    assert_eq!(source.get(1, &mut buf[..2]), Ok(()), "uaccess self-test: get");
    assert_eq!(&buf[..2], b"bc", "uaccess self-test: get, bytes");
    activate_kernel_table();
    drop(pt);
    assert_eq!(nr_free_pages(), before, "uaccess self-test: pages not given back");
    pr_info!("rust_kernel: uaccess self-test OK");
}
