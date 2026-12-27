// SPDX-License-Identifier: GPL-2.0-only
//! The process tree: who is whose parent, who has exited, and what a parent
//! learns when it waits. Linux counterpart: `kernel/exit.c` — `exit_notify`
//! and `forget_original_parent` (`:647-789`), orphaned process groups
//! (`:351-430`), `wait_task_zombie`, `wait_task_stopped`,
//! `wait_task_continued` and `do_wait` (`:1184-1453`, `:1684-1744`) — and the
//! exit-status encoding (`:1096`); and the process groups and sessions of
//! `kernel/sys.c` (`:1114-1301`).
//!
//! Each node holds an item (the kernel's task) and its parent's PID; links
//! are PIDs, so there are no reference cycles (M4 plan, Decision 6). The
//! kernel keeps the tree under one lock, Linux's `tasklist_lock`. PID 0
//! (idle) is never in the tree, but may be a parent.

use crate::uapi::errno::{EACCES, EINVAL, EPERM, ESRCH};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// A process ID.
pub type Pid = u32;

/// `init`, which adopts orphans and must never exit.
pub const INIT_PID: Pid = 1;

/// Which children a wait looks at (`wait4`'s `pid`: -1, one PID, or a process
/// group).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitFor {
    Any,
    Pid(Pid),
    Group(Pid),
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

/// A change that a parent may ask for, besides the end of a child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// This signal stopped the child.
    Stopped(u8),
    /// It was stopped, and goes on.
    Continued,
}

impl Report {
    /// The wait status (`include/uapi/linux/wait.h`, and `wait_task_stopped`
    /// and `wait_task_continued`, `exit.c:1394`, `:1445`).
    pub fn status(self) -> u32 {
        match self {
            Report::Stopped(sig) => (u32::from(sig) << 8) | 0x7f,
            Report::Continued => 0xffff,
        }
    }
}

/// Which reports a wait asks for (`WUNTRACED` and `WCONTINUED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Also {
    pub stopped: bool,
    pub continued: bool,
}

impl Also {
    fn wants(self, report: Report) -> bool {
        match report {
            Report::Stopped(_) => self.stopped,
            Report::Continued => self.continued,
        }
    }
}

/// What a wait found.
#[derive(Debug)]
pub enum Waited<T> {
    /// A child has ended, and has left the tree.
    Ended(Reaped<T>),
    /// A child stopped or went on: its PID and the wait status.
    Changed(Pid, u32),
}

/// What an exit changed: whose child it was (to wake), which children
/// `init` adopted, and whether one of them had already exited (so `init`
/// must be woken too, to reap it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitNotice {
    pub parent: Pid,
    pub adopted: Vec<Pid>,
    pub init_has_zombie: bool,
    /// The groups that this exit has orphaned. If a member is stopped, nobody
    /// can continue it any more. A group may be in here that has no living
    /// member left.
    pub orphaned: Vec<Pid>,
}

struct Node<T> {
    parent: Pid,
    /// The process group, named after the process that made it; 0 for `init`
    /// and its children until one makes a group.
    pgid: Pid,
    /// The session, named after its leader, which called `setsid`. PIDs are
    /// never used twice, so the leader is the one process whose PID it is.
    sid: Pid,
    /// Whether the process has called `execve` (not `PF_FORKNOEXEC`).
    execed: bool,
    /// The wait status once it has exited: a zombie.
    zombie: Option<u32>,
    /// What its parent has not heard yet. A zombie has none.
    report: Option<Report>,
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

    /// Adds `pid`, a child of `parent` (0, idle, or a live process). It is in
    /// its parent's group and session; idle's are 0.
    pub fn insert(&mut self, pid: Pid, parent: Pid, item: T) -> Result<(), TreeError> {
        if self.nodes.contains_key(&pid) {
            return Err(TreeError::Exists);
        }
        let (pgid, sid) = match self.nodes.get(&parent) {
            _ if parent == 0 => (0, 0),
            Some(p) if p.zombie.is_none() => (p.pgid, p.sid),
            _ => return Err(TreeError::NoParent),
        };
        self.nodes.insert(pid, Node { parent, pgid, sid, execed: false, zombie: None, report: None, item });
        Ok(())
    }

    /// How many processes there are, zombies included.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn get(&self, pid: Pid) -> Option<&T> {
        self.nodes.get(&pid).map(|n| &n.item)
    }

    /// Every process, by PID, the zombies too (`for_each_process`).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.nodes.values().map(|n| &n.item)
    }

    /// The first process with this PID or a higher one, zombies too. A listing
    /// goes on with it, whoever has left the tree meanwhile (`next_tgid`,
    /// `fs/proc/base.c:3528`).
    pub fn next_from(&self, pid: Pid) -> Option<(Pid, &T)> {
        self.nodes.range(pid..).next().map(|(&pid, n)| (pid, &n.item))
    }

    /// Whether `pid` still belongs to the item that `same` knows. Somebody who
    /// has kept only the number could find another process there.
    pub fn holds(&self, pid: Pid, same: impl Fn(&T) -> bool) -> bool {
        self.get(pid).is_some_and(same)
    }

    pub fn parent(&self, pid: Pid) -> Option<Pid> {
        self.nodes.get(&pid).map(|n| n.parent)
    }

    /// The process group of `pid`.
    pub fn pgid(&self, pid: Pid) -> Option<Pid> {
        self.nodes.get(&pid).map(|n| n.pgid)
    }

    /// The session of `pid`.
    pub fn sid(&self, pid: Pid) -> Option<Pid> {
        self.nodes.get(&pid).map(|n| n.sid)
    }

    /// The members of group `pgid`, zombies too.
    pub fn group(&self, pgid: Pid) -> impl Iterator<Item = (Pid, &T)> {
        self.nodes.iter().filter(move |(_, n)| n.pgid == pgid).map(|(&pid, n)| (pid, &n.item))
    }

    /// Whether there is a group `pgid`, in session `sid`. All members of a
    /// group are in one session.
    pub fn group_in_session(&self, pgid: Pid, sid: Pid) -> bool {
        self.nodes.values().any(|n| n.pgid == pgid && n.sid == sid)
    }

    /// Whether nobody could continue a stopped member of group `pgid`: no
    /// living member has a parent in another group of the same session, or that
    /// parent is `init` (`will_become_orphaned_pgrp`, `exit.c:359-379`).
    pub fn is_orphaned(&self, pgid: Pid) -> bool {
        !self.nodes.values().filter(|n| n.pgid == pgid && n.zombie.is_none() && n.parent != INIT_PID).any(|n| {
            self.nodes.get(&n.parent).is_some_and(|parent| parent.pgid != pgid && parent.sid == n.sid)
        })
    }

    /// `pid` runs a new program, so its parent may not move it to another
    /// group any more (`begin_new_exec` clears `PF_FORKNOEXEC`).
    pub fn set_execed(&mut self, pid: Pid) {
        if let Some(n) = self.nodes.get_mut(&pid) {
            n.execed = true;
        }
    }

    /// `setsid` by `pid` (`ksys_setsid`, `kernel/sys.c:1268-1301`): it leads a
    /// new session with one new group, both with its PID, which is returned.
    /// `-EPERM` if there is a group with that number, so also for a session
    /// leader.
    pub fn setsid(&mut self, pid: Pid) -> Result<Pid, i64> {
        if self.group(pid).next().is_some() {
            return Err(-EPERM);
        }
        let n = self.nodes.get_mut(&pid).ok_or(-ESRCH)?;
        (n.sid, n.pgid) = (pid, pid);
        Ok(pid)
    }

    /// `setpgid(pid, pgid)` by `caller` (`kernel/sys.c:1114-1185`): moves
    /// `pid`, which is the caller or its child, to group `pgid`. A `pid` of 0
    /// is the caller, and a `pgid` of 0 the PID of the process that moves.
    /// - `-EINVAL`: `pgid` is negative;
    /// - `-ESRCH`: `pid` is neither the caller nor a child of it;
    /// - `-EACCES`: the child has called `execve`;
    /// - `-EPERM`: the child is in another session, the process leads its
    ///   session, or the caller's session has no group `pgid`.
    pub fn setpgid(&mut self, caller: Pid, pid: i32, pgid: i32) -> Result<(), i64> {
        // First what 0 means, and then the sign, as Linux does it: a negative
        // `pid` with a `pgid` of 0 is a negative group.
        let pgid = match (pid, pgid) {
            (0, 0) => caller,
            (pid, 0) => Pid::try_from(pid).map_err(|_| -EINVAL)?,
            (_, pgid) => Pid::try_from(pgid).map_err(|_| -EINVAL)?,
        };
        let pid = if pid == 0 { caller } else { Pid::try_from(pid).map_err(|_| -ESRCH)? };
        let session = self.sid(caller).ok_or(-ESRCH)?;
        let n = self.nodes.get(&pid).ok_or(-ESRCH)?;
        if n.parent == caller {
            if n.sid != session {
                return Err(-EPERM);
            }
            if n.execed {
                return Err(-EACCES);
            }
        } else if pid != caller {
            return Err(-ESRCH);
        }
        let leads = n.sid == pid;
        if leads || (pgid != pid && !self.group_in_session(pgid, session)) {
            return Err(-EPERM);
        }
        if let Some(n) = self.nodes.get_mut(&pid) {
            n.pgid = pgid;
        }
        Ok(())
    }

    /// `pid` stopped or goes on: what its parent has not heard yet, in place
    /// of an older report. `None`: there is nothing to say any more, because
    /// `pid` will die. A zombie keeps only its end.
    pub fn set_report(&mut self, pid: Pid, report: Option<Report>) {
        if let Some(n) = self.nodes.get_mut(&pid).filter(|n| n.zombie.is_none()) {
            n.report = report;
        }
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
        // Only its own group and those of its children can lose the parent that
        // kept them from being orphaned (`kill_orphaned_pgrp`,
        // `exit.c:407-430`).
        let children = self.nodes.values().filter(|n| n.parent == pid).map(|n| n.pgid);
        let mut orphaned: Vec<Pid> = children.chain([node.pgid]).collect();
        orphaned.sort_unstable();
        orphaned.dedup();
        orphaned.retain(|&pgid| !self.is_orphaned(pgid));
        let mut adopted = Vec::new();
        let mut init_has_zombie = false;
        for (&child, n) in self.nodes.iter_mut().filter(|(_, n)| n.parent == pid) {
            n.parent = INIT_PID;
            adopted.push(child);
            init_has_zombie |= n.zombie.is_some();
        }
        if let Some(n) = self.nodes.get_mut(&pid) {
            (n.zombie, n.report) = (Some(status), None);
        }
        orphaned.retain(|&pgid| self.is_orphaned(pgid));
        Ok(ExitNotice { parent, adopted, init_has_zombie, orphaned })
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

    /// Looks once at each child of `parent` that `which` matches, the lowest
    /// PID first (`do_wait` → `wait_consider_task`, `exit.c:1455-1565`). The
    /// first one that has something to say counts: a child that has exited is
    /// removed, and a report that `also` asks for is given once. `Ok(None)`:
    /// some child matches, but none has anything to say yet.
    pub fn wait(&mut self, parent: Pid, which: WaitFor, also: Also) -> Result<Option<Waited<T>>, WaitError> {
        let mut any = false;
        let mut ended = None;
        for (&pid, n) in self.nodes.iter_mut().filter(|(_, n)| n.parent == parent) {
            let matches = match which {
                WaitFor::Any => true,
                WaitFor::Pid(p) => p == pid,
                WaitFor::Group(pgid) => n.pgid == pgid,
            };
            if !matches {
                continue;
            }
            any = true;
            if let Some(status) = n.zombie {
                ended = Some((pid, status));
                break;
            }
            if let Some(report) = n.report.take_if(|report| also.wants(*report)) {
                return Ok(Some(Waited::Changed(pid, report.status())));
            }
        }
        if !any {
            return Err(WaitError::NoChild);
        }
        let Some((pid, status)) = ended else { return Ok(None) };
        let node = self.nodes.remove(&pid);
        Ok(node.map(|n| Waited::Ended(Reaped { pid, status, item: n.item })))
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

    /// `wait` for children that have ended, and for nothing else.
    fn reap<T>(t: &mut ProcessTree<T>, parent: Pid, which: WaitFor) -> Result<Option<Reaped<T>>, WaitError> {
        let waited = t.wait(parent, which, Also::default())?;
        Ok(waited.map(|w| match w {
            Waited::Ended(r) => r,
            Waited::Changed(pid, status) => panic!("PID {pid} has not ended: {status:#x}"),
        }))
    }

    /// The PID and the status that `wait` gives for any child of `parent`.
    fn waited(t: &mut ProcessTree<&'static str>, parent: Pid, stopped: bool, continued: bool) -> Option<(Pid, u32)> {
        t.wait(parent, WaitFor::Any, Also { stopped, continued }).unwrap().map(|w| match w {
            Waited::Ended(r) => (r.pid, r.status),
            Waited::Changed(pid, status) => (pid, status),
        })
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
        reap(&mut t, 1, WaitFor::Pid(2)).unwrap();
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["init", "b", "c", "d"]);
    }

    #[test]
    fn listing_goes_on_after_an_exit() {
        let mut t = ProcessTree::new();
        t.insert(1, 0, "init").unwrap();
        for (pid, item) in [(3, "a"), (5, "b"), (9, "c")] {
            t.insert(pid, 1, item).unwrap();
        }
        assert_eq!(t.next_from(0), Some((1, &"init")));
        assert_eq!(t.next_from(3), Some((3, &"a")));
        assert_eq!(t.next_from(4), Some((5, &"b")));
        t.exit(5, 0).unwrap();
        assert_eq!(t.next_from(4), Some((5, &"b")), "a zombie is still there");
        reap(&mut t, 1, WaitFor::Pid(5)).unwrap();
        assert_eq!(t.next_from(4), Some((9, &"c")));
        assert_eq!((t.next_from(10), t.next_from(Pid::MAX)), (None, None));
    }

    #[test]
    fn a_reused_pid_is_another_process() {
        let mut t = ProcessTree::new();
        t.insert(1, 0, "init").unwrap();
        t.insert(5, 1, "A").unwrap();
        assert!(t.holds(5, |&item| item == "A"));
        t.exit(5, 0).unwrap();
        assert!(t.holds(5, |&item| item == "A"), "a zombie is still itself");
        reap(&mut t, 1, WaitFor::Pid(5)).unwrap();
        assert!(!t.holds(5, |&item| item == "A"));
        t.insert(5, 1, "B").unwrap();
        assert!(!t.holds(5, |&item| item == "A") && t.holds(5, |&item| item == "B"));
    }

    #[test]
    fn reap_takes_zombies_lowest_first() {
        let mut t = tree();
        t.exit(3, exit_status(5)).unwrap();
        t.exit(2, exit_status(3)).unwrap();
        let r = reap(&mut t, 1, WaitFor::Any).unwrap().unwrap();
        assert_eq!((r.pid, r.status), (2, 0x300));
        let r = reap(&mut t, 1, WaitFor::Any).unwrap().unwrap();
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
        assert_eq!(reap(&mut t, 1, WaitFor::Pid(2)).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn reap_of_a_running_child_is_none() {
        let mut t = tree();
        assert!(reap(&mut t, 1, WaitFor::Any).unwrap().is_none());
        assert!(reap(&mut t, 1, WaitFor::Pid(2)).unwrap().is_none());
    }

    #[test]
    fn no_children_is_nochild() {
        let mut t = tree();
        assert_eq!(reap(&mut t, 2, WaitFor::Any).err(), Some(WaitError::NoChild));
        assert_eq!(reap(&mut t, 7, WaitFor::Any).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn a_non_child_pid_is_nochild() {
        let mut t = tree();
        t.exit(5, 0).unwrap();
        // 5 is a zombie, but 4's child, not 1's.
        assert_eq!(reap(&mut t, 1, WaitFor::Pid(5)).err(), Some(WaitError::NoChild));
        assert_eq!(reap(&mut t, 1, WaitFor::Pid(99)).err(), Some(WaitError::NoChild));
        assert_eq!(reap(&mut t, 4, WaitFor::Pid(5)).unwrap().map(|r| r.pid), Some(5));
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
        let r = reap(&mut t, 1, WaitFor::Pid(5)).unwrap().unwrap();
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
        let r = reap(&mut t, 1, WaitFor::Pid(3)).unwrap().unwrap();
        assert_eq!((r.pid, r.status, r.item), (3, 0x500, "b"));
        assert_eq!(t.get(3), None);
        assert_eq!(t.parent(3), None);
    }

    #[test]
    fn double_reap_is_nochild() {
        let mut t = tree();
        t.exit(3, 0).unwrap();
        assert!(reap(&mut t, 1, WaitFor::Pid(3)).unwrap().is_some());
        assert_eq!(reap(&mut t, 1, WaitFor::Pid(3)).err(), Some(WaitError::NoChild));
    }

    #[test]
    fn exit_of_init_is_refused() {
        let mut t = tree();
        assert_eq!(t.exit(INIT_PID, 0).err(), Some(TreeError::Init));
        assert_eq!(t.get(1), Some(&"init"));
    }

    #[test]
    fn children_inherit() {
        let mut t = tree();
        assert_eq!((t.pgid(1), t.sid(1), t.pgid(5), t.sid(5)), (Some(0), Some(0), Some(0), Some(0)));
        assert_eq!(t.setsid(4), Ok(4));
        // Only a new child is in the new session, not the one from before.
        t.insert(6, 4, "e").unwrap();
        assert_eq!((t.pgid(6), t.sid(6), t.pgid(5), t.sid(5)), (Some(4), Some(4), Some(0), Some(0)));
        assert_eq!(t.setpgid(6, 0, 0), Ok(()));
        t.insert(7, 6, "f").unwrap();
        assert_eq!((t.pgid(7), t.sid(7)), (Some(6), Some(4)));
        // A new parent changes neither.
        t.exit(6, 0).unwrap();
        assert_eq!((t.parent(7), t.pgid(7), t.sid(7)), (Some(1), Some(6), Some(4)));
        assert_eq!((t.pgid(42), t.sid(42)), (None, None));
        assert_eq!((t.len(), t.is_empty()), (7, false));
    }

    #[test]
    fn setsid_rules() {
        let mut t = tree();
        assert_eq!(t.setsid(1), Ok(1));
        assert_eq!((t.pgid(1), t.sid(1)), (Some(1), Some(1)));
        assert_eq!(t.setsid(1), Err(-EPERM), "a session leader");
        assert_eq!(t.setpgid(2, 0, 0), Ok(()));
        assert_eq!(t.setsid(2), Err(-EPERM), "a group leader");
        // 4's group has another member; 4 itself has left it.
        t.setpgid(4, 0, 0).unwrap();
        t.setpgid(4, 5, 4).unwrap();
        t.setpgid(4, 0, 2).unwrap();
        assert_eq!(t.setsid(4), Err(-EPERM), "a group with this number");
        // A zombie still counts, until it is reaped.
        t.exit(5, 0).unwrap();
        assert_eq!(t.setsid(4), Err(-EPERM));
        reap(&mut t, 4, WaitFor::Any).unwrap();
        assert_eq!(t.setsid(4), Ok(4));
        assert_eq!(t.setsid(42), Err(-ESRCH));
    }

    #[test]
    fn setpgid_rules() {
        // 1 leads a session with 2, 3 and 4; 5 is 4's child.
        let new = || {
            let mut t = ProcessTree::new();
            t.insert(1, 0, "init").unwrap();
            t.setsid(1).unwrap();
            for (pid, parent) in [(2, 1), (3, 1), (4, 1), (5, 4)] {
                t.insert(pid, parent, "x").unwrap();
            }
            t
        };
        let mut t = new();
        assert_eq!((t.setpgid(4, 0, 0), t.pgid(4)), (Ok(()), Some(4)), "0 is myself, and my own PID");
        assert_eq!((t.setpgid(4, 5, 0), t.pgid(5)), (Ok(()), Some(5)), "0 is the child's PID");
        assert_eq!((t.setpgid(4, 5, 4), t.pgid(5)), (Ok(()), Some(4)), "into a group that exists");
        assert_eq!((t.setpgid(4, 5, 1), t.pgid(5)), (Ok(()), Some(1)), "and into the first one");
        assert_eq!(t.setpgid(4, 0, -1), Err(-EINVAL), "a negative group");
        assert_eq!(t.setpgid(4, -5, 0), Err(-EINVAL), "the group would be negative");
        assert_eq!(t.setpgid(4, -5, 4), Err(-ESRCH), "a negative PID");
        assert_eq!(t.setpgid(4, 42, 0), Err(-ESRCH), "nobody");
        assert_eq!(t.setpgid(4, 2, 0), Err(-ESRCH), "a brother");
        assert_eq!(t.setpgid(1, 5, 0), Err(-ESRCH), "a grandchild");
        assert_eq!(t.setpgid(1, 0, 0), Err(-EPERM), "a session leader");
        assert_eq!(t.setpgid(4, 0, 42), Err(-EPERM), "a group that does not exist");
        assert_eq!(t.setpgid(4, 0, 3), Err(-EPERM), "a process, but no group");

        t.set_execed(5);
        assert_eq!(t.setpgid(4, 5, 0), Err(-EACCES), "a child after its exec");
        assert_eq!(t.setpgid(5, 0, 0), Ok(()), "but it may move itself");

        let mut t = new();
        t.setsid(5).unwrap();
        t.set_execed(5);
        assert_eq!(t.setpgid(4, 5, 0), Err(-EPERM), "a child in another session, whatever else it did");
        assert_eq!(t.setpgid(4, 0, 5), Err(-EPERM), "a group of another session");
        assert_eq!((t.pgid(4), t.pgid(5)), (Some(1), Some(5)), "a refused call changes nothing");
    }

    #[test]
    fn group_lists_members() {
        let mut t = tree();
        t.setpgid(1, 3, 0).unwrap();
        t.setpgid(1, 2, 3).unwrap();
        t.exit(2, 0).unwrap();
        // The zombie, too.
        assert_eq!(t.group(3).collect::<Vec<_>>(), [(2, &"a"), (3, &"b")]);
        assert_eq!(t.group(0).map(|(pid, _)| pid).collect::<Vec<_>>(), [1, 4, 5]);
        assert_eq!(t.group(4).count(), 0);
        assert!(t.group_in_session(3, 0) && !t.group_in_session(3, 1) && !t.group_in_session(4, 0));
    }

    #[test]
    fn reap_by_group() {
        let mut t = tree();
        t.setpgid(1, 3, 0).unwrap();
        t.setpgid(1, 4, 3).unwrap();
        t.exit(2, 0).unwrap();
        assert!(reap(&mut t, 1, WaitFor::Group(3)).unwrap().is_none(), "2 has ended, but is in another group");
        t.exit(4, exit_status(4)).unwrap();
        assert_eq!(reap(&mut t, 1, WaitFor::Group(3)).unwrap().map(|r| (r.pid, r.status)), Some((4, 0x400)));
        t.exit(3, 0).unwrap();
        assert_eq!(reap(&mut t, 1, WaitFor::Group(3)).unwrap().map(|r| r.pid), Some(3));
        assert_eq!(reap(&mut t, 1, WaitFor::Group(3)).err(), Some(WaitError::NoChild));
        assert_eq!(reap(&mut t, 1, WaitFor::Group(0)).unwrap().map(|r| r.pid), Some(2));
    }

    #[test]
    fn wait_reports_once() {
        let mut t = tree();
        t.set_report(3, Some(Report::Stopped(20)));
        assert_eq!(waited(&mut t, 1, false, false), None);
        assert_eq!(waited(&mut t, 1, false, true), None);
        assert_eq!(waited(&mut t, 1, true, false), Some((3, 0x147f)));
        assert_eq!(waited(&mut t, 1, true, true), None, "only once");

        t.set_report(3, Some(Report::Continued));
        assert_eq!(waited(&mut t, 1, true, false), None);
        assert_eq!(waited(&mut t, 1, false, true), Some((3, 0xffff)));
        assert_eq!(waited(&mut t, 1, true, true), None);

        // The newest one counts, and `None` takes it back.
        t.set_report(3, Some(Report::Stopped(19)));
        t.set_report(3, Some(Report::Continued));
        assert_eq!(waited(&mut t, 1, true, false), None);
        t.set_report(3, None);
        assert_eq!(waited(&mut t, 1, true, true), None);

        // Only the parent hears of it, and only for a child that matches.
        t.set_report(5, Some(Report::Stopped(19)));
        assert_eq!(waited(&mut t, 1, true, true), None);
        let also = Also { stopped: true, continued: true };
        assert!(t.wait(4, WaitFor::Pid(3), also).is_err());
        assert_eq!(waited(&mut t, 4, true, true), Some((5, 0x137f)));
        t.set_report(42, Some(Report::Continued));
    }

    #[test]
    fn an_ended_child_has_no_report() {
        let mut t = tree();
        t.set_report(2, Some(Report::Stopped(19)));
        t.exit(2, signal_status(9)).unwrap();
        t.set_report(2, Some(Report::Continued));
        assert_eq!(waited(&mut t, 1, true, true), Some((2, 9)));
        assert_eq!(waited(&mut t, 1, true, true), None);
        // The lowest PID comes first, whatever it has to say.
        t.exit(4, 0).unwrap();
        t.set_report(3, Some(Report::Stopped(19)));
        assert_eq!(waited(&mut t, 1, true, true), Some((3, 0x137f)));
        assert_eq!(waited(&mut t, 1, true, true), Some((4, 0)));
    }

    /// 1 (init) leads a session, and so does the shell 10, its child. The shell
    /// has the job 20, with 21 in it, and 22 below 21.
    fn jobs() -> ProcessTree<&'static str> {
        let mut t = ProcessTree::new();
        t.insert(1, 0, "init").unwrap();
        t.setsid(1).unwrap();
        t.insert(10, 1, "sh").unwrap();
        t.setsid(10).unwrap();
        t.insert(20, 10, "job").unwrap();
        t.setpgid(10, 20, 0).unwrap();
        t.insert(21, 10, "job").unwrap();
        t.setpgid(10, 21, 20).unwrap();
        t.insert(22, 21, "job").unwrap();
        t
    }

    #[test]
    fn orphaned_groups() {
        let mut t = jobs();
        assert!(t.is_orphaned(1), "init's own group");
        assert!(t.is_orphaned(10), "a child of init");
        assert!(!t.is_orphaned(20), "the shell can continue it");
        assert!(t.is_orphaned(42), "nobody");
        // One living member whose parent is the shell is enough.
        t.exit(20, 0).unwrap();
        assert!(!t.is_orphaned(20));
        t.exit(21, 0).unwrap();
        assert!(t.is_orphaned(20), "init has adopted 22");

        let mut t = jobs();
        t.exit(10, 0).unwrap();
        assert!(t.is_orphaned(20), "the shell is a zombie");

        // A parent in another session does not count, nor does one in the
        // group itself.
        let mut t = jobs();
        t.insert(23, 22, "d").unwrap();
        t.setsid(23).unwrap();
        assert!(t.is_orphaned(23));
        t.insert(24, 23, "e").unwrap();
        assert!(t.is_orphaned(23));
        assert_eq!(t.setpgid(24, 0, 0), Ok(()));
        assert!(!t.is_orphaned(24));
    }

    #[test]
    fn exit_names_the_groups_it_orphans() {
        let none: [Pid; 0] = [];
        let mut t = jobs();
        assert_eq!(t.exit(20, 0).unwrap().orphaned, none, "21 still has the shell");
        assert_eq!(t.exit(10, 0).unwrap().orphaned, [20], "but not the shell's own, orphaned before");
        assert_eq!(t.exit(21, 0).unwrap().orphaned, none, "orphaned before");

        // The last member with a parent outside.
        let mut t = jobs();
        t.exit(20, 0).unwrap();
        assert_eq!(t.exit(21, 0).unwrap().orphaned, [20]);

        // Two jobs at once.
        let mut t = jobs();
        t.insert(30, 10, "job").unwrap();
        t.setpgid(10, 30, 0).unwrap();
        assert_eq!(t.exit(10, 0).unwrap().orphaned, [20, 30]);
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
