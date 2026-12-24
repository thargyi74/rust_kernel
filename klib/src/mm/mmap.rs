// SPDX-License-Identifier: GPL-2.0-only
//! The rules for the arguments of `mmap`, `munmap` and `brk`: what is
//! refused, with which error, and which pages are meant. Linux counterpart:
//! `mm/mmap.c` (`do_mmap`, `sys_brk`) and `mm/vma.c` (`do_vmi_munmap`).
//!
//! Only private memory without a file, never writable and executable at the
//! same time, and never near page 0 (M6 plan, Decision 5).

use crate::mm::addr::PAGE_SIZE;
use crate::mm::layout::{MMAP_MIN_ADDR, TASK_SIZE};
use crate::mm::vma::Prot;
use crate::uapi::errno::{EACCES, EINVAL, ENODEV, ENOMEM, EPERM};
use crate::uapi::mman::{
    MAP_ANONYMOUS, MAP_FIXED, MAP_FIXED_NOREPLACE, MAP_NORESERVE, MAP_PRIVATE, MAP_STACK, PROT_EXEC, PROT_READ,
    PROT_WRITE,
};

const KNOWN_PROT: i32 = PROT_READ | PROT_WRITE | PROT_EXEC;
const KNOWN_FLAGS: i32 = MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED | MAP_FIXED_NOREPLACE | MAP_NORESERVE | MAP_STACK;

/// A checked `mmap` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmapRequest {
    /// Page-aligned. With `fixed`, the place. Otherwise a hint, or 0.
    pub addr: u64,
    /// In whole pages, and not 0.
    pub len: u64,
    pub prot: Prot,
    pub fixed: bool,
    /// With `fixed`: fail if something is there already.
    pub noreplace: bool,
}

/// `len` in whole pages, or `None` if that wraps.
fn page_align(len: u64) -> Option<u64> {
    len.checked_next_multiple_of(PAGE_SIZE)
}

/// Check the arguments of `mmap` (`do_mmap`, `mm/mmap.c:338-579`). The
/// error is that of the first broken rule.
pub fn check_mmap(addr: u64, len: u64, prot: i32, flags: i32) -> Result<MmapRequest, i64> {
    if len == 0 || prot & !KNOWN_PROT != 0 || flags & !KNOWN_FLAGS != 0 || flags & MAP_PRIVATE == 0 {
        return Err(-EINVAL);
    }
    if flags & MAP_ANONYMOUS == 0 {
        return Err(-ENODEV);
    }
    let prot = Prot { read: prot & PROT_READ != 0, write: prot & PROT_WRITE != 0, exec: prot & PROT_EXEC != 0 };
    if prot.write && prot.exec {
        return Err(-EACCES);
    }
    let len = page_align(len).filter(|&len| len <= TASK_SIZE).ok_or(-ENOMEM)?;
    let fits = addr <= TASK_SIZE - len;
    let noreplace = flags & MAP_FIXED_NOREPLACE != 0;
    let fixed = noreplace || flags & MAP_FIXED != 0;
    let addr = if !fixed {
        // A hint that cannot be used is no error.
        if fits && addr >= MMAP_MIN_ADDR { addr & !(PAGE_SIZE - 1) } else { 0 }
    } else if !addr.is_multiple_of(PAGE_SIZE) {
        return Err(-EINVAL);
    } else if addr < MMAP_MIN_ADDR {
        return Err(-EPERM);
    } else if !fits {
        return Err(-ENOMEM);
    } else {
        addr
    };
    Ok(MmapRequest { addr, len, prot, fixed, noreplace })
}

/// Check the arguments of `munmap` (`do_vmi_munmap`, `mm/vma.c:1710-1733`):
/// the start and end of the pages to remove.
pub fn check_munmap(addr: u64, len: u64) -> Result<(u64, u64), i64> {
    if !addr.is_multiple_of(PAGE_SIZE) || len == 0 || addr > TASK_SIZE || len > TASK_SIZE - addr {
        return Err(-EINVAL);
    }
    // `TASK_SIZE` is a multiple of the page size, so this stays below it.
    Ok((addr, addr + len.next_multiple_of(PAGE_SIZE)))
}

/// What a move of the heap's end means for its pages: `(start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrkChange {
    Same,
    /// These pages come in.
    Grow(u64, u64),
    /// These pages go away.
    Shrink(u64, u64),
}

/// `brk`: the heap starts at `start`, and its end moves from `old` to `new`
/// (`mm/mmap.c:117-216`). `None` if `new` is refused, because it lies in
/// front of the heap or past user space. The caller checks that the new
/// pages are free.
pub fn brk_change(start: u64, old: u64, new: u64) -> Option<BrkChange> {
    if new < start || new > TASK_SIZE {
        return None;
    }
    let (old, new) = (page_align(old)?, page_align(new)?);
    Some(match new.cmp(&old) {
        core::cmp::Ordering::Equal => BrkChange::Same,
        core::cmp::Ordering::Greater => BrkChange::Grow(old, new),
        core::cmp::Ordering::Less => BrkChange::Shrink(new, old),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uapi::mman::MAP_SHARED;

    const RW: Prot = Prot { read: true, write: true, exec: false };
    const ANON: i32 = MAP_PRIVATE | MAP_ANONYMOUS;

    #[test]
    fn mmap_errors_in_order() {
        let err = |addr, len, prot, flags| check_mmap(addr, len, prot, flags).unwrap_err();
        // Each line breaks the named rule and all the later ones it can.
        assert_eq!(err(1, 0, 7, MAP_FIXED), -EINVAL, "no length");
        assert_eq!(err(1, 0, PROT_WRITE | PROT_EXEC, ANON), -EINVAL, "no length comes before W+X");
        assert_eq!(err(1, u64::MAX, 8, ANON), -EINVAL, "an unknown prot bit");
        assert_eq!(err(1, u64::MAX, -1, ANON), -EINVAL);
        for flag in [MAP_SHARED, 0x8, 0x100, 0x2000, 0x8000, 0x4_0000, i32::MIN] {
            assert_eq!(err(0, 4096, 3, ANON | flag), -EINVAL, "flag {flag:#x}");
        }
        assert_eq!(err(0, 4096, 3, MAP_SHARED | MAP_ANONYMOUS), -EINVAL);
        assert_eq!(err(0, 4096, 3, MAP_ANONYMOUS), -EINVAL, "neither shared nor private");
        assert_eq!(err(1, u64::MAX, 7, MAP_PRIVATE), -ENODEV, "a file");
        assert_eq!(err(1, u64::MAX, 6, ANON | MAP_FIXED), -EACCES, "W+X");
        assert_eq!(err(1, u64::MAX, 3, ANON | MAP_FIXED), -ENOMEM, "the rounded length wraps");
        assert_eq!(err(1, TASK_SIZE + 1, 3, ANON | MAP_FIXED), -ENOMEM, "longer than user space");
        for fixed in [MAP_FIXED, MAP_FIXED_NOREPLACE, MAP_FIXED | MAP_FIXED_NOREPLACE] {
            assert_eq!(err(0xfff, TASK_SIZE, 3, ANON | fixed), -EINVAL, "unaligned");
            assert_eq!(err(0, TASK_SIZE, 3, ANON | fixed), -EPERM, "page 0");
            assert_eq!(err(MMAP_MIN_ADDR - 4096, 4096, 3, ANON | fixed), -EPERM);
            assert_eq!(err(TASK_SIZE - 4096, 4097, 3, ANON | fixed), -ENOMEM, "past the end");
            assert_eq!(err(!0xfff, 4096, 3, ANON | fixed), -ENOMEM, "the end wraps");
        }
    }

    #[test]
    fn mmap_accepts_what_musl_sends() {
        let heap = 0x1011_0000;
        assert_eq!(
            check_mmap(0, 4096, 3, 0x22),
            Ok(MmapRequest { addr: 0, len: 4096, prot: RW, fixed: false, noreplace: false })
        );
        assert_eq!(
            check_mmap(heap, 4096, 0, 0x32),
            Ok(MmapRequest { addr: heap, len: 4096, prot: Prot::default(), fixed: true, noreplace: false })
        );
        // The length is rounded up, and the flags that are only hints pass.
        let r = check_mmap(0, 4097, PROT_READ | PROT_EXEC, ANON | MAP_NORESERVE | MAP_STACK).unwrap();
        assert_eq!((r.len, r.prot), (8192, Prot { read: true, write: false, exec: true }));
        // The two ends of the range that a fixed address can have.
        let r = check_mmap(MMAP_MIN_ADDR, TASK_SIZE - MMAP_MIN_ADDR, 3, ANON | MAP_FIXED_NOREPLACE).unwrap();
        assert!(r.fixed && r.noreplace);
    }

    #[test]
    fn a_hint_is_rounded_or_forgotten() {
        let hint = |addr, len| check_mmap(addr, len, 3, ANON).map(|r| r.addr);
        assert_eq!(hint(0x2000_0fff, 4096), Ok(0x2000_0000));
        assert_eq!(hint(MMAP_MIN_ADDR, 4096), Ok(MMAP_MIN_ADDR));
        assert_eq!(hint(MMAP_MIN_ADDR - 1, 4096), Ok(0));
        assert_eq!(hint(TASK_SIZE - 4096, 4096), Ok(TASK_SIZE - 4096));
        assert_eq!(hint(TASK_SIZE - 4096, 4097), Ok(0));
        assert_eq!(hint(u64::MAX, 4096), Ok(0));
    }

    #[test]
    fn munmap_and_brk_tables() {
        assert_eq!(check_munmap(0x1_0000, 4096), Ok((0x1_0000, 0x1_1000)));
        assert_eq!(check_munmap(0x1_0000, 4097), Ok((0x1_0000, 0x1_2000)));
        assert_eq!(check_munmap(0, TASK_SIZE), Ok((0, TASK_SIZE)));
        assert_eq!(check_munmap(TASK_SIZE - 4096, 1), Ok((TASK_SIZE - 4096, TASK_SIZE)));
        for (addr, len) in [
            (0x1_0001, 4096),
            (0x1_0000, 0),
            (TASK_SIZE, 1),
            (TASK_SIZE, 0),
            (TASK_SIZE - 4096, 4097),
            (TASK_SIZE + 4096, 4096),
            (0x1_0000, u64::MAX),
            (!0xfff, 4096),
        ] {
            assert_eq!(check_munmap(addr, len), Err(-EINVAL), "{addr:#x}, {len:#x}");
        }

        use BrkChange::*;
        let start = 0x1011_0000;
        for (old, new, want) in [
            (start, start - 1, None),
            (start, 0, None),
            (start, start, Some(Same)),
            (start, start + 1, Some(Grow(start, start + 0x1000))),
            (start + 1, start + 0x1000, Some(Same)),
            (start + 0x1000, start + 0x1001, Some(Grow(start + 0x1000, start + 0x2000))),
            (start + 0x2001, start + 0x1000, Some(Shrink(start + 0x1000, start + 0x3000))),
            (start + 0x2001, start, Some(Shrink(start, start + 0x3000))),
            (start, TASK_SIZE, Some(Grow(start, TASK_SIZE))),
            (start, TASK_SIZE + 1, None),
            (start, u64::MAX, None),
        ] {
            assert_eq!(brk_change(start, old, new), want, "{old:#x} to {new:#x}");
        }
    }
}
