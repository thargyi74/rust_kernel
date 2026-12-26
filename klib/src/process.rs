// SPDX-License-Identifier: GPL-2.0-only
//! The process tree: who is whose parent, who has exited, and reaping.
//! Linux counterpart: `kernel/exit.c` — `exit_notify` and
//! `forget_original_parent` (`:647-789`), `wait_task_zombie` and
//! `do_wait` (`:1184-1291`, `:1684-1744`) — and the exit-status encoding
//! (`:1096`).
//!
//! Each node holds an item (the kernel's task) and its parent's PID; links
//! are PIDs, so there are no reference cycles (M4 plan, Decision 6). The
//! kernel keeps the tree under one lock, Linux's `tasklist_lock`. PID 0
//! (idle) is never in the tree, but may be a parent.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// A process ID.
pub type Pid = u32;

/// `init`, which adopts orphans and must never exit.
pub const INIT_PID: Pid = 1;

/// Which children a wait looks at (`wait4`'s `pid`: -1, or one PID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitFor {
    Any,
    Pid(Pid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    /// The PID is already in the tree.
    Exists,
    /// The parent is neither 0 nor a live process in the tree.
    NoParent,
    /// The PID is not in the tree.
    NotFound,
    /// The process has already exited.
    AlreadyZombie,
    /// `init` may not exit.
    Init,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitError {
    /// No child matches (`-ECHILD`).
    NoChild,
}

/// A reaped child: its PID, its wait status, and its item, which the tree
/// no longer holds.
#[derive(Debug)]
pub struct Reaped<T> {
    pub pid: Pid,
    pub status: u32,
    pub item: T,
}

/// What an exit changed: whose child it was (to wake), which children
/// `init` adopted, and whether one of them had already exited (so `init`
/// must be woken too, to reap it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitNotice {
    pub parent: Pid,
    pub adopted: Vec<Pid>,
    pub init_has_zombie: bool,
}

struct Node<T> {
    parent: Pid,
    /// The wait status once it has exited: a zombie.
    zombie: Option<u32>,
    item: T,
}

/// The processes, by PID.
pub struct ProcessTree<T> {
    nodes: BTreeMap<Pid, Node<T>>,
}

impl<T> Default for ProcessTree<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ProcessTree<T> {
    pub const fn new() -> Self {
        ProcessTree { nodes: BTreeMap::new() }
    }

    /// Adds `pid`, a child of `parent` (0, idle, or a live process).
    pub fn insert(&mut self, pid: Pid, parent: Pid, item: T) -> Result<(), TreeError> {
        if self.nodes.contains_key(&pid) {
            return Err(TreeError::Exists);
        }
        if parent != 0 && self.nodes.get(&parent).is_none_or(|p| p.zombie.is_some()) {
            return Err(TreeError::NoParent);
        }
        self.nodes.insert(pid, Node { parent, zombie: None, item });
        Ok(())
    }

    pub fn get(&self, pid: Pid) -> Option<&T> {
        self.nodes.get(&pid).map(|n| &n.item)
    }

    /// Every process, by PID, the zombies too (`for_each_process`).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.nodes.values().map(|n| &n.item)
    }

    pub fn parent(&self, pid: Pid) -> Option<Pid> {
        self.nodes.get(&pid).map(|n| n.parent)
    }

    /// `pid` exits with wait status `status` (`exit_notify`): its children
    /// go to `init` (`forget_original_parent`), and it stays in the tree as
    /// a zombie until its parent reaps it.
    pub fn exit(&mut self, pid: Pid, status: u32) -> Result<ExitNotice, TreeError> {
        if pid == INIT_PID {
            return Err(TreeError::Init);
        }
        let node = self.nodes.get(&pid).ok_or(TreeError::NotFound)?;
        if node.zombie.is_some() {
            return Err(TreeError::AlreadyZombie);
        }
        let parent = node.parent;
        let mut adopted = Vec::new();
        let mut init_has_zombie = false;
        for (&child, n) in self.nodes.iter_mut().filter(|(_, n)| n.parent == pid) {
            n.parent = INIT_PID;
            adopted.push(child);
            init_has_zombie |= n.zombie.is_some();
        }
        if let Some(n) = self.nodes.get_mut(&pid) {
            n.zombie = Some(status);
        }
        Ok(ExitNotice { parent, adopted, init_has_zombie })
    }

    /// The wait status of `pid`, if it is a zombie.
    pub fn zombie_status(&self, pid: Pid) -> Option<u32> {
        self.nodes.get(&pid)?.zombie
    }

    /// Removes `pid` if it is a zombie, and returns its item: its parent does
    /// not want to wait for it (`exit_notify` → `release_task`,
    /// `exit.c:748-789`). `None` for a live process or an unknown PID; then
    /// nothing changes.
    pub fn reap_self(&mut self, pid: Pid) -> Option<T> {
        self.zombie_status(pid)?;
        self.nodes.remove(&pid).map(|n| n.item)
    }

    /// Reaps one exited child of `parent` that `which` matches, the lowest
    /// PID first (`do_wait` → `wait_task_zombie`), and removes it.
    /// `Ok(None)`: some child matches, but none has exited yet.
    pub fn reap(&mut self, parent: Pid, which: WaitFor) -> Result<Option<Reaped<T>>, WaitError> {
        let matches = |pid: Pid| match which {
            WaitFor::Any => true,
            WaitFor::Pid(p) => p == pid,
        };
        let mut any = false;
        let mut zombie = None;
        for (&pid, n) in self.nodes.iter().filter(|&(&pid, n)| n.parent == parent && matches(pid)) {
            any = true;
            if let Some(status) = n.zombie {
                zombie = Some((pid, status));
                break;
            }
        }
        if !any {
            return Err(WaitError::NoChild);
        }
        let Some((pid, status)) = zombie else { return Ok(None) };
        let node = self.nodes.remove(&pid).map(|n| n.item);
        Ok(node.map(|item| Reaped { pid, status, item }))
    }
}

/// The wait status of `exit(code)`: the low 8 bits of the code, shifted
/// left 8 (`exit.c:1096`).
pub fn exit_status(code: i32) -> u32 {
    ((code & 0xff) as u32) << 8
}

/// The wait status of a kill by signal `sig`: the signal in the low 7 bits.
pub fn signal_status(sig: u8) -> u32 {
    u32::from(sig & 0x7f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 (init) has children 2, 3 and 4; 4 has child 5.
    fn tree() -> ProcessTree<&'static str> {
        let mut t = ProcessTree::new();
        t.insert(1, 0, "init").unwrap();
        t.insert(2, 1, "a").unwrap();
        t.insert(3, 1, "b").unwrap();
        t.insert(4, 1, "c").unwrap();
        t.insert(5, 4, "d").unwrap();
        t
    }

    #[test]
    fn insert_checks_the_pid_and_the_parent() {
        let mut t = tree();
        assert_eq!(t.insert(2, 1, "again"), Err(TreeError::Exists));
        assert_eq!(t.insert(9, 8, "orphan"), Err(TreeError::NoParent));
        assert_eq!(t.get(5), Some(&"d"));
        assert_eq!(t.parent(5), Some(4));
        assert_eq!(t.parent(1), Some(0));
        assert_eq!(t.parent(9), None);
    }

    #[test]
    fn iter_gives_every_process_zombies_too() {
        let mut t = tree();
        t.exit(2, 0).unwrap();
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["init", "a", "b", "c", "d"]);
        t.reap(1, WaitFor::Pid(2)).unwrap();
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["init", "b", "c", "d"]);
    }

    #[test]
    fn reap_takes_zombies_lowest_first() {
        let mut t = tree();
        t.exit(3, exit_status(5)).unwrap();
        t.exit(2, exit_status(3)).unwrap();
        let r = t.reap(1, WaitFor::Any).unwrap().unwrap();
        assert_eq!((r.pid, r.status), (2, 0x300));
        let r = t.reap(1, WaitFor::Any).unwrap().unwrap();
        assert_eq!((r.pid, r.status), (3, 0x500));
    }

    #[test]
    fn reap_self_removes_only_a_zombie() {
        let mut t = tree();
        assert_eq!((t.zombie_status(2), t.reap_self(2), t.reap_self(42)), (None, None, None));
        assert_eq!(t.get(2), Some(&"a"));
        t.exit(2, exit_status(3)).unwrap();
        assert_eq!(t.zombie_status(2), Some(0x300));
        assert_eq!(t.reap_self(2), Some("a"));
        // Gone: nobody can reap it a second time.
        assert_eq!(t.get(2), None);
        assert_eq!(t.reap_self(2), None);
        assert_eq!(t.reap(1, WaitFor::Pid(2)).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn reap_of_a_running_child_is_none() {
        let mut t = tree();
        assert!(t.reap(1, WaitFor::Any).unwrap().is_none());
        assert!(t.reap(1, WaitFor::Pid(2)).unwrap().is_none());
    }

    #[test]
    fn no_children_is_nochild() {
        let mut t = tree();
        assert_eq!(t.reap(2, WaitFor::Any).err(), Some(WaitError::NoChild));
        assert_eq!(t.reap(7, WaitFor::Any).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn a_non_child_pid_is_nochild() {
        let mut t = tree();
        t.exit(5, 0).unwrap();
        // 5 is a zombie, but 4's child, not 1's.
        assert_eq!(t.reap(1, WaitFor::Pid(5)).err(), Some(WaitError::NoChild));
        assert_eq!(t.reap(1, WaitFor::Pid(99)).err(), Some(WaitError::NoChild));
        assert_eq!(t.reap(4, WaitFor::Pid(5)).unwrap().map(|r| r.pid), Some(5));
    }

    #[test]
    fn exit_gives_children_to_init() {
        let mut t = tree();
        let n = t.exit(4, exit_status(9)).unwrap();
        assert_eq!((n.parent, n.adopted.clone(), n.init_has_zombie), (1, vec![5], false));
        assert_eq!(t.parent(5), Some(1));
        // A zombie child given to init: init must be told.
        let mut t = tree();
        t.exit(5, exit_status(7)).unwrap();
        let n = t.exit(4, exit_status(9)).unwrap();
        assert_eq!((n.parent, n.adopted, n.init_has_zombie), (1, vec![5], true));
        let r = t.reap(1, WaitFor::Pid(5)).unwrap().unwrap();
        assert_eq!((r.pid, r.status, r.item), (5, 0x700, "d"));
    }

    #[test]
    fn exit_twice_or_of_a_stranger_is_refused() {
        let mut t = tree();
        t.exit(2, 0).unwrap();
        assert_eq!(t.exit(2, 0).err(), Some(TreeError::AlreadyZombie));
        assert_eq!(t.exit(42, 0).err(), Some(TreeError::NotFound));
    }

    #[test]
    fn reap_removes_the_node_and_returns_the_item() {
        let mut t = tree();
        t.exit(3, exit_status(5)).unwrap();
        let r = t.reap(1, WaitFor::Pid(3)).unwrap().unwrap();
        assert_eq!((r.pid, r.status, r.item), (3, 0x500, "b"));
        assert_eq!(t.get(3), None);
        assert_eq!(t.parent(3), None);
    }

    #[test]
    fn double_reap_is_nochild() {
        let mut t = tree();
        t.exit(3, 0).unwrap();
        assert!(t.reap(1, WaitFor::Pid(3)).unwrap().is_some());
        assert_eq!(t.reap(1, WaitFor::Pid(3)).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn exit_of_init_is_refused() {
        let mut t = tree();
        assert_eq!(t.exit(INIT_PID, 0).err(), Some(TreeError::Init));
        assert_eq!(t.get(1), Some(&"init"));
    }

    #[test]
    fn exit_status_encoding() {
        assert_eq!(exit_status(42), 0x2a00);
        assert_eq!(exit_status(-1), 0xff00);
        assert_eq!(exit_status(0x1234), 0x3400);
        assert_eq!(signal_status(11), 11);
        assert_eq!(signal_status(0xff), 0x7f);
    }
}
