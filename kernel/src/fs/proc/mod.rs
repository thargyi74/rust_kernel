// SPDX-License-Identifier: GPL-2.0-only
//! `/proc`: a directory for each process, and files that tell about the
//! machine. Linux counterpart: `fs/proc/{root,base,generic}.c`, cut down to what
//! `ps`, `top` and `free` read. All of it is read-only.
//!
//! Nothing in it is stored. Each lookup looks for the process and makes a new
//! inode, and each read makes its text ([`files`]). An inode belongs to one
//! process, and not to a number: if that process is gone, a file gives `-ESRCH`
//! and a directory `-ENOENT`, whoever has the number then.
//!
//! **Who may see whom.** Only [`process`], [`still`] and [`next_process`] look for
//! a process, and each of them asks [`may_see`]. It asks about the task that
//! makes the call, not about the one that opened the file. A process that may not
//! be seen looks in every way as if there were none.

pub mod files;

use crate::fs::inode::{Inode, InodeKind};
use crate::fs::ramfs::{Ramfs, root};
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::current;
use crate::kernel::task::{Pid, Task};
use alloc::format;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use klib::fs::path::Tree;
use klib::fs::proc::{PID_POS, ProcName, root_name};
use klib::process::INIT_PID;
use klib::uapi::errno::{ENOENT, ENOTDIR, ESRCH};
use klib::uapi::stat::{DIRENT_MAX, S_IFDIR, S_IFREG, dirent_type, dirent64};

/// The name of this tree in `/`.
pub const NAME: &[u8] = b"proc";

/// The inode number of `/proc`. It is far above those of the other files, so no
/// number appears twice in the list of `/`. The numbers after it follow a rule,
/// so a file has the same one after each lookup. No PID is ever used twice, and
/// so no number is.
const FIRST_INO: u64 = 1 << 32;

/// The files in `/proc`, and those in the directory of a process, in the order of
/// their list. The first one has the inode number after that of its directory.
const ROOT_FILES: &[&[u8]] = &[b"stat", b"meminfo", b"loadavg"];
const PID_FILES: &[&[u8]] = &[b"stat", b"cmdline"];

/// The positions of `.` and `..` in a list.
const DOTS: u64 = 2;

/// What an inode of `/proc` stands for.
pub enum ProcNode {
    /// `/proc` itself.
    Root,
    /// The directory of a process.
    Process(Weak<Task>, Pid),
    File(ProcFile),
}

/// A file of `/proc`.
pub enum ProcFile {
    Stat,
    MemInfo,
    LoadAvg,
    /// `stat` and `cmdline` of a process.
    PidStat(Weak<Task>, Pid),
    PidCmdline(Weak<Task>, Pid),
}

/// The inode number of the directory of process `pid`. Its files have the next
/// ones.
fn pid_ino(pid: Pid) -> u64 {
    FIRST_INO + 8 + 4 * u64::from(pid)
}

impl ProcNode {
    fn ino(&self) -> u64 {
        match self {
            ProcNode::Root => FIRST_INO,
            ProcNode::Process(_, pid) => pid_ino(*pid),
            ProcNode::File(file) => match file {
                ProcFile::Stat => FIRST_INO + 1,
                ProcFile::MemInfo => FIRST_INO + 2,
                ProcFile::LoadAvg => FIRST_INO + 3,
                ProcFile::PidStat(_, pid) => pid_ino(*pid) + 1,
                ProcFile::PidCmdline(_, pid) => pid_ino(*pid) + 2,
            },
        }
    }

    /// Everybody may read, and nobody may write.
    fn mode(&self) -> u32 {
        match self {
            ProcNode::Root | ProcNode::Process(..) => S_IFDIR | 0o555,
            ProcNode::File(_) => S_IFREG | 0o444,
        }
    }

    /// The link count. That of `/proc` is 1: "not counted". A program that takes
    /// 2 for "no directory in it" would find no process.
    pub fn nlink(&self) -> u32 {
        match self {
            ProcNode::Process(..) => 2,
            ProcNode::Root | ProcNode::File(_) => 1,
        }
    }

    /// A new inode for it.
    pub fn into_inode(self) -> Arc<Inode> {
        Arc::new(Inode::with_ino(self.ino(), self.mode(), InodeKind::Proc(self)))
    }
}

/// Whether `viewer` may see `target` in `/proc`. This is the only place that
/// decides it (Linux `has_pid_permissions`, `base.c:726-743`). Everybody may see
/// everybody, until there are users (M11).
///
/// In the scenario `proc-hidden`, who has the `umask` 707 may not see PID 1.
pub fn may_see(viewer: &Task, target: &Task) -> bool {
    if cfg!(feature = "test-proc-hidden") && target.pid == INIT_PID {
        return viewer.umask() != 0o707;
    }
    true
}

/// Process `pid`, for a lookup. `-ENOENT` if there is none, or if the running
/// task may not see it.
fn process(pid: Pid) -> Result<Arc<Task>, i64> {
    let me = current();
    let t = TASKLIST.lock().get(pid).cloned().ok_or(-ENOENT)?;
    if may_see(&me, &t) { Ok(t) } else { Err(-ENOENT) }
}

/// The process of an inode that somebody has open: `task`, if it still is process
/// `pid`. `-ESRCH` once it has been reaped, and also if the running task may not
/// see it: the answer does not tell which of the two it is.
fn still(task: &Weak<Task>, pid: Pid) -> Result<Arc<Task>, i64> {
    // Perhaps the last share of it, so it goes after the guard.
    let t = task.upgrade().ok_or(-ESRCH)?;
    let me = current();
    let same = TASKLIST.lock().holds(pid, |other| Arc::ptr_eq(other, &t));
    if same && may_see(&me, &t) { Ok(t) } else { Err(-ESRCH) }
}

/// The first process with the PID `from` or a higher one that the running task
/// may see (`next_tgid`, `base.c:3528`).
fn next_process(mut from: Pid) -> Option<Pid> {
    let me = current();
    let tree = TASKLIST.lock();
    loop {
        let (pid, t) = tree.next_from(from)?;
        if may_see(&me, t) {
            return Some(pid);
        }
        from = pid.checked_add(1)?;
    }
}

/// `-ENOENT` for the directory of a process that is gone, or that the running
/// task may not see.
pub fn check_dir(dir: &ProcNode) -> Result<(), i64> {
    match dir {
        ProcNode::Process(task, pid) => still(task, *pid).map(drop).map_err(|_| -ENOENT),
        _ => Ok(()),
    }
}

/// The entry `name` of the directory `dir` (`proc_root_lookup`,
/// `proc_pid_lookup` and `proc_pident_lookup`).
pub fn lookup(dir: &ProcNode, name: &[u8]) -> Option<Arc<Inode>> {
    check_dir(dir).ok()?;
    let node = match dir {
        ProcNode::Root => match root_name(name)? {
            ProcName::Stat => ProcNode::File(ProcFile::Stat),
            ProcName::MemInfo => ProcNode::File(ProcFile::MemInfo),
            ProcName::LoadAvg => ProcNode::File(ProcFile::LoadAvg),
            ProcName::Pid(pid) => ProcNode::Process(Arc::downgrade(&process(pid).ok()?), pid),
        },
        ProcNode::Process(task, pid) => match name {
            b"stat" => ProcNode::File(ProcFile::PidStat(task.clone(), *pid)),
            b"cmdline" => ProcNode::File(ProcFile::PidCmdline(task.clone(), *pid)),
            _ => return None,
        },
        ProcNode::File(_) => return None,
    };
    Some(node.into_inode())
}

/// The directory that holds `dir`. It is there also for the directory of a
/// process that is gone, so `cd ..` works. `-ENOTDIR` for a file.
pub fn parent(dir: &ProcNode) -> Result<Option<Arc<Inode>>, i64> {
    match dir {
        ProcNode::Root => Ok(Some(root())),
        // Nobody can remove it from `/`.
        ProcNode::Process(..) => Ok(Ramfs.lookup(&root(), NAME)),
        ProcNode::File(_) => Err(-ENOTDIR),
    }
}

/// The name of the directory `dir` in `/proc`, for `getcwd`. `-ENOENT` as in
/// [`check_dir`].
pub fn name_of(dir: &ProcNode) -> Result<Vec<u8>, i64> {
    check_dir(dir)?;
    match dir {
        ProcNode::Process(_, pid) => Ok(format!("{pid}").into_bytes()),
        _ => Err(-ENOENT),
    }
}

/// Puts the `getdents64` record at position `pos` of `dir`, or the next one after
/// it, into `out`: after `.` and `..` the files, and in `/proc` then the
/// processes, by PID (`proc_root_readdir`, `root.c:423`, and `proc_pid_readdir`,
/// `base.c:3557`). Returns the record's length and the next position; `None`
/// after the last entry.
pub fn record_from(dir: &ProcNode, pos: u64, out: &mut [u8; DIRENT_MAX]) -> Option<(usize, u64)> {
    let files = match dir {
        ProcNode::Root => ROOT_FILES,
        ProcNode::Process(..) => PID_FILES,
        ProcNode::File(_) => return None,
    };
    let n = pos.checked_sub(DOTS)?;
    if let Some(name) = usize::try_from(n).ok().and_then(|n| files.get(n)) {
        let len = dirent64(dir.ino() + 1 + n, pos as i64 + 1, dirent_type(S_IFREG), name, out);
        return Some((len, pos + 1));
    }
    let ProcNode::Root = dir else { return None };
    // A program can seek to any position. Past the highest PID is the end.
    let pid = next_process(Pid::try_from(pos.saturating_sub(PID_POS)).ok()?)?;
    let next = PID_POS + u64::from(pid) + 1;
    let len = dirent64(pid_ino(pid), next as i64, dirent_type(S_IFDIR), format!("{pid}").as_bytes(), out);
    Some((len, next))
}
