// SPDX-License-Identifier: GPL-2.0-only
//! A process's file descriptors. Linux counterpart: `fs/file.c` and
//! `struct fdtable`.
//!
//! The table only decides which slot holds which file. It never drops a
//! file itself: every file that leaves a slot goes back to the caller, who
//! holds a lock here and must drop the file after it.

use crate::uapi::errno::{EBADF, EBUSY, EINVAL, EMFILE};
use alloc::vec::Vec;

/// How many fds a process can have (Linux `NR_OPEN_DEFAULT`,
/// `include/linux/fdtable.h:24`; Linux grows the table beyond it).
pub const FD_SLOTS: usize = 64;

enum Slot<T> {
    Free,
    /// Taken by a call that has not got its file yet: the number is used,
    /// but there is nothing to read, close or copy.
    Reserved,
    Installed { file: T, cloexec: bool },
}

impl<T> Slot<T> {
    /// Frees an installed slot and gives back its file. A slot without a
    /// file stays as it is.
    fn take(&mut self) -> Option<T> {
        match core::mem::replace(self, Slot::Free) {
            Slot::Installed { file, .. } => Some(file),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// `FD_SLOTS` slots, numbered by fd. `T` is a reference to an open file.
pub struct FdTable<T> {
    slots: [Slot<T>; FD_SLOTS],
}

impl<T> Default for FdTable<T> {
    fn default() -> FdTable<T> {
        FdTable::new()
    }
}

impl<T> FdTable<T> {
    /// An empty table.
    pub fn new() -> FdTable<T> {
        FdTable { slots: core::array::from_fn(|_| Slot::Free) }
    }

    /// Takes the lowest free slot, or gives `-EMFILE` (`alloc_fd`,
    /// `file.c:569-612`).
    pub fn reserve(&mut self) -> Result<u32, i64> {
        let fd = self.slots.iter().position(|slot| matches!(slot, Slot::Free)).ok_or(-EMFILE)?;
        self.slots[fd] = Slot::Reserved;
        Ok(fd as u32)
    }

    /// The slot `fd`, which its caller has reserved.
    fn reserved(&mut self, fd: u32) -> &mut Slot<T> {
        match self.slots.get_mut(fd as usize) {
            Some(slot @ Slot::Reserved) => slot,
            _ => panic!("fd {fd} is not reserved"),
        }
    }

    /// Puts `file` in the reserved slot `fd` (`fd_install`,
    /// `file.c:679-699`). Panics if `fd` is not reserved.
    pub fn install(&mut self, fd: u32, file: T, cloexec: bool) {
        *self.reserved(fd) = Slot::Installed { file, cloexec };
    }

    /// Frees the reserved slot `fd` (`put_unused_fd`). Panics if `fd` is
    /// not reserved.
    pub fn unreserve(&mut self, fd: u32) {
        *self.reserved(fd) = Slot::Free;
    }

    /// Puts `file` in the lowest free slot.
    pub fn alloc(&mut self, file: T, cloexec: bool) -> Result<u32, i64> {
        let fd = self.reserve()?;
        self.install(fd, file, cloexec);
        Ok(fd)
    }

    /// The file of `fd`. `None` if `fd` is free, reserved or out of range.
    pub fn get(&self, fd: u32) -> Option<&T> {
        match self.slots.get(fd as usize) {
            Some(Slot::Installed { file, .. }) => Some(file),
            _ => None,
        }
    }

    /// Empties the slot `fd` and gives back its file, for the caller to
    /// drop. `None` if there is no file; a reservation stays
    /// (`file_close_fd_locked`).
    pub fn close(&mut self, fd: u32) -> Option<T> {
        self.slots.get_mut(fd as usize)?.take()
    }

    /// Makes `new` a second fd for `old`'s file, with its own
    /// close-on-exec bit, and gives back the file that `new` held
    /// (`ksys_dup3` and `do_dup2`, `file.c:1423-1455`, `:1292-1343`). The
    /// caller checks the flags first.
    pub fn dup3(&mut self, old: u32, new: u32, cloexec: bool) -> Result<Option<T>, i64>
    where
        T: Clone,
    {
        if old == new {
            return Err(-EINVAL);
        }
        if new as usize >= FD_SLOTS {
            return Err(-EBADF);
        }
        let file = self.get(old).ok_or(-EBADF)?;
        if matches!(self.slots[new as usize], Slot::Reserved) {
            return Err(-EBUSY);
        }
        let new_slot = Slot::Installed { file: file.clone(), cloexec };
        let displaced = self.slots[new as usize].take();
        self.slots[new as usize] = new_slot;
        Ok(displaced)
    }

    /// The table of a forked child: the same files and bits. A reserved
    /// slot becomes free, as its call runs only in the parent (`dup_fd`,
    /// `file.c:436-472`).
    pub fn fork_copy(&self) -> FdTable<T>
    where
        T: Clone,
    {
        FdTable {
            slots: core::array::from_fn(|fd| match &self.slots[fd] {
                Slot::Installed { file, cloexec } => Slot::Installed { file: file.clone(), cloexec: *cloexec },
                Slot::Free | Slot::Reserved => Slot::Free,
            }),
        }
    }

    /// Empties every close-on-exec slot and gives back the files
    /// (`do_close_on_exec`, `file.c:890`).
    pub fn take_cloexec(&mut self) -> Vec<T> {
        let marked = self.slots.iter_mut().filter(|slot| matches!(slot, Slot::Installed { cloexec: true, .. }));
        marked.filter_map(Slot::take).collect()
    }

    /// How many slots hold a file.
    pub fn installed(&self) -> usize {
        self.slots.iter().filter(|slot| matches!(slot, Slot::Installed { .. })).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// A table with files named after their fds, 0 to `n` - 1.
    fn table(n: u32) -> FdTable<String> {
        let mut t = FdTable::new();
        for fd in 0..n {
            assert_eq!(t.alloc(format!("file {fd}"), false), Ok(fd));
        }
        t
    }

    /// What `fd` holds and its close-on-exec bit.
    fn slot<T>(t: &FdTable<T>, fd: usize) -> Option<(&T, bool)> {
        match &t.slots[fd] {
            Slot::Installed { file, cloexec } => Some((file, *cloexec)),
            _ => None,
        }
    }

    #[test]
    fn reserve_gives_lowest_free() {
        let mut t = table(4);
        assert_eq!(t.close(1).as_deref(), Some("file 1"));
        assert_eq!(t.close(2).as_deref(), Some("file 2"));
        assert_eq!(t.reserve(), Ok(1));
        // A reserved slot is taken, but holds nothing.
        assert_eq!(t.reserve(), Ok(2));
        assert_eq!(t.reserve(), Ok(4));
        assert_eq!((t.get(1), t.installed()), (None, 2));
        t.install(1, "new".into(), true);
        assert_eq!((slot(&t, 1), t.installed()), (Some((&"new".into(), true)), 3));
        assert_eq!(t.get(1).map(String::as_str), Some("new"));
    }

    #[test]
    fn full_table_is_emfile() {
        let mut t = table(64);
        assert_eq!(t.reserve(), Err(-EMFILE));
        assert_eq!(t.alloc("one more".into(), false), Err(-EMFILE));
        assert!(t.close(63).is_some());
        assert_eq!(t.reserve(), Ok(63));
        assert_eq!(t.reserve(), Err(-EMFILE));
    }

    #[test]
    fn unreserve_frees_the_slot() {
        let mut t = table(1);
        assert_eq!(t.reserve(), Ok(1));
        t.unreserve(1);
        assert_eq!(t.reserve(), Ok(1));
    }

    #[test]
    #[should_panic(expected = "fd 1 is not reserved")]
    fn install_needs_a_reservation() {
        let mut t = table(2);
        t.install(1, "x".into(), false);
    }

    #[test]
    #[should_panic(expected = "fd 64 is not reserved")]
    fn unreserve_needs_a_reservation() {
        table(2).unreserve(64);
    }

    #[test]
    fn close_twice_is_none() {
        let mut t = table(3);
        assert_eq!(t.close(1).as_deref(), Some("file 1"));
        assert_eq!(t.close(1), None);
        assert_eq!(t.installed(), 2);
        // A reservation is not a file, and it stays.
        assert_eq!(t.reserve(), Ok(1));
        assert_eq!(t.close(1), None);
        assert_eq!(t.reserve(), Ok(3));
        // User code picks any `u32`.
        for fd in [64, u32::MAX] {
            assert_eq!(t.get(fd), None);
            assert_eq!(t.close(fd), None);
        }
    }

    #[test]
    fn dup3_order_of_checks() {
        let mut t = table(3);
        assert_eq!(t.reserve(), Ok(3));
        // Each row breaks its own rule and the later ones.
        assert_eq!(t.dup3(64, 64, false), Err(-EINVAL));
        assert_eq!(t.dup3(1, 1, false), Err(-EINVAL));
        assert_eq!(t.dup3(9, 64, false), Err(-EBADF));
        assert_eq!(t.dup3(0, u32::MAX, false), Err(-EBADF));
        assert_eq!(t.dup3(9, 3, false), Err(-EBADF));
        assert_eq!(t.dup3(u32::MAX, 0, false), Err(-EBADF));
        assert_eq!(t.dup3(3, 0, false), Err(-EBADF));
        assert_eq!(t.dup3(0, 3, false), Err(-EBUSY));
        assert_eq!(t.installed(), 3);
    }

    #[test]
    fn dup3_shares_and_displaces() {
        let mut t = FdTable::new();
        let (a, b) = (Rc::new('a'), Rc::new('b'));
        assert_eq!(t.alloc(a.clone(), false), Ok(0));
        assert_eq!(t.alloc(b.clone(), false), Ok(1));
        let displaced = t.dup3(0, 1, true).unwrap().unwrap();
        assert!(Rc::ptr_eq(&displaced, &b));
        // Only the new slot gets the bit.
        assert!(matches!(slot(&t, 0), Some((f, false)) if Rc::ptr_eq(f, &a)));
        assert!(matches!(slot(&t, 1), Some((f, true)) if Rc::ptr_eq(f, &a)));
        // Onto a free slot, past a gap, and without the bit of `old`.
        assert!(matches!(t.dup3(1, 63, false), Ok(None)));
        assert!(matches!(slot(&t, 63), Some((f, false)) if Rc::ptr_eq(f, &a)));
        assert_eq!((t.installed(), t.reserve()), (3, Ok(2)));
    }

    #[test]
    fn dup3_onto_reserved_is_ebusy() {
        let mut t = table(1);
        assert_eq!(t.reserve(), Ok(1));
        assert_eq!(t.dup3(0, 1, false), Err(-EBUSY));
        // The reservation still works.
        t.install(1, "x".into(), false);
        assert_eq!(t.get(1).map(String::as_str), Some("x"));
    }

    #[test]
    fn fork_copy_drops_reservations_keeps_bits() {
        let mut t = FdTable::new();
        let file = Rc::new('f');
        assert_eq!(t.alloc(file.clone(), false), Ok(0));
        assert_eq!(t.reserve(), Ok(1));
        assert_eq!(t.alloc(file.clone(), true), Ok(2));
        let mut child = t.fork_copy();
        assert!(matches!(slot(&child, 0), Some((f, false)) if Rc::ptr_eq(f, &file)));
        assert!(matches!(slot(&child, 2), Some((f, true)) if Rc::ptr_eq(f, &file)));
        assert_eq!((child.installed(), child.reserve()), (2, Ok(1)));
        // The parent keeps its reservation, and its own slots.
        assert!(child.close(0).is_some());
        assert_eq!((t.installed(), t.reserve()), (2, Ok(3)));
    }

    #[test]
    fn take_cloexec_takes_only_marked() {
        let mut t = FdTable::new();
        for (name, cloexec) in [("a", false), ("b", true), ("c", false), ("d", true)] {
            t.alloc(name, cloexec).unwrap();
        }
        assert_eq!(t.reserve(), Ok(4));
        assert_eq!(t.take_cloexec(), ["b", "d"]);
        assert_eq!((t.get(0), t.get(1), t.get(2), t.get(3)), (Some(&"a"), None, Some(&"c"), None));
        assert_eq!(t.take_cloexec(), [""; 0]);
        assert_eq!((t.reserve(), t.reserve(), t.reserve()), (Ok(1), Ok(3), Ok(5)));
    }
}
