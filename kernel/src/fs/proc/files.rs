// SPDX-License-Identifier: GPL-2.0-only
//! The files in `/proc`. Linux counterpart: `do_task_stat`
//! (`fs/proc/array.c:466`), `fs/proc/{stat,meminfo,loadavg}.c`, and
//! `fs/seq_file.c` for the text that an open file keeps. The form of each text is
//! in `klib::fs::proc`.
//!
//! Each function collects its values first, one lock after the other, and makes
//! the text when it holds none.

use super::{ProcFile, ProcNode, still};
use crate::drivers::tty::tty_io::with_tty;
use crate::fs::file_table::{File, FileOps};
use crate::fs::inode::{Inode, InodeKind};
use crate::kernel::pid::{TASKLIST, last_pid};
use crate::kernel::sched::core::nr_running;
use crate::kernel::sched::cputime::{cpu_ticks, nr_switches, task_cputime};
use crate::kernel::sched::loadavg::avenrun;
use crate::kernel::task::{Pid, Task, TaskState};
use crate::time::timekeeping::boot_time;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use foundation::mm::{heap, nr_free_pages, totalram_pages, user_floor};
use foundation::smp::online;
use foundation::sync::SpinLock;
use foundation::uaccess::{Dest, Source};
use klib::fs::proc::{self, MemInfo, PidStat, Stat};
use klib::fs::seek::Seek;
use klib::uapi::errno::{EFAULT, EINVAL, ESRCH};

impl ProcFile {
    /// `-ESRCH` if the file belongs to a process that is gone, or that the
    /// running task may not see.
    fn check(&self) -> Result<(), i64> {
        match self {
            ProcFile::PidStat(task, pid) | ProcFile::PidCmdline(task, pid) => still(task, *pid).map(drop),
            ProcFile::Stat | ProcFile::MemInfo | ProcFile::LoadAvg => Ok(()),
        }
    }

    /// What the file says now.
    fn text(&self) -> Result<Arc<[u8]>, i64> {
        match self {
            ProcFile::Stat => Ok(stat().into()),
            ProcFile::MemInfo => Ok(meminfo().into()),
            ProcFile::LoadAvg => Ok(loadavg().into()),
            ProcFile::PidStat(task, pid) => pid_stat(task, *pid).map(Arc::from),
            ProcFile::PidCmdline(task, pid) => {
                let t = still(task, *pid)?;
                let args = t.cmdline.lock().clone();
                Ok(args)
            }
        }
    }
}

/// `/proc/PID/stat` (`do_task_stat`, `array.c:466-669`).
fn pid_stat(task: &Weak<Task>, pid: Pid) -> Result<Vec<u8>, i64> {
    let t = still(task, pid)?;
    let family = {
        let tree = TASKLIST.lock();
        let ended = tree.zombie_status(pid).is_some();
        tree.parent(pid).zip(tree.pgid(pid)).zip(tree.sid(pid)).map(|ids| (ids, ended))
    };
    // It may have been reaped a moment ago.
    let (((ppid, pgid), sid), ended) = family.ok_or(-ESRCH)?;
    let state = match t.state() {
        _ if ended => b'Z',
        TaskState::Running => b'R',
        TaskState::Interruptible => b'S',
        TaskState::Stopped => b'T',
        TaskState::Dead => b'Z',
    };
    let tty = with_tty(|tty| (tty.session == Some(sid)).then_some(tty.pgrp)).ok().flatten();
    let mm = t.mm.lock().clone();
    let (vsize, rss) = mm.as_ref().map_or((0, 0), |mm| mm.lock().size());
    // Perhaps the last share by now: its pages go with no lock held.
    drop(mm);
    Ok(proc::pid_stat(&PidStat {
        pid,
        comm: t.comm().as_bytes(),
        state,
        ppid,
        pgid,
        sid,
        tty,
        time: task_cputime(&t),
        start_ns: t.start_ns,
        vsize,
        rss,
        // It moves from one CPU to another right now.
        cpu: t.cpu().unwrap_or(0) as u32,
    }))
}

/// `/proc/stat` (`show_stat`, `stat.c:47-156`).
fn stat() -> Vec<u8> {
    let ticks = |cpu| {
        let ticks = cpu_ticks(cpu);
        (cpu, [ticks.user, ticks.system, ticks.idle])
    };
    let cpus: Vec<(usize, [u64; 3])> = online().iter().map(ticks).collect();
    proc::stat(&Stat {
        cpus: &cpus,
        switches: nr_switches(),
        boot_time: boot_time(),
        // No PID is used twice. A `fork` that fails uses one up too, so this can
        // be a little more than Linux would count.
        forks: u64::from(last_pid()),
        running: nr_running(),
    })
}

/// `/proc/meminfo` (`meminfo_proc_show`, `meminfo.c:34-110`).
fn meminfo() -> Vec<u8> {
    proc::meminfo(&MemInfo {
        total: totalram_pages(),
        free: nr_free_pages(),
        reserve: user_floor(),
        slab: heap::usage().slabs.iter().sum::<usize>() as u64,
    })
}

/// `/proc/loadavg` (`loadavg_proc_show`, `loadavg.c:14-27`).
fn loadavg() -> Vec<u8> {
    let all = TASKLIST.lock().len() as u64;
    proc::loadavg(avenrun(), nr_running(), all, last_pid())
}

/// How much a read copies to user memory at a time, as for a regular file.
const CHUNK: usize = 256;

/// An open file of `/proc` (Linux `struct seq_file`).
pub struct TextFile {
    inode: Arc<Inode>,
    /// The text that the last read at position 0 has made. So who reads it piece
    /// by piece gets one text, and not parts of several. A leaf lock: a read takes
    /// a share of the text and copies it out without the lock.
    text: SpinLock<Option<Arc<[u8]>>>,
}

impl TextFile {
    /// `inode` is a [`ProcNode::File`].
    pub fn new(inode: Arc<Inode>) -> TextFile {
        TextFile { inode, text: SpinLock::new(None) }
    }

    /// The text for a read at `pos`: a new one at the start, or if there is none
    /// yet.
    fn text_at(&self, file: &ProcFile, pos: u64) -> Result<Arc<[u8]>, i64> {
        let kept = self.text.lock().clone();
        match kept {
            Some(text) if pos > 0 => Ok(text),
            _ => {
                let text = file.text()?;
                let old = self.text.lock().replace(text.clone());
                // After the guard.
                drop(old);
                Ok(text)
            }
        }
    }

    /// Copies the text from `pos` on to `to`. A piece that faults does not count:
    /// the call returns the bytes before it, or `-EFAULT` if there are none.
    fn copy_out(&self, pos: u64, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        let InodeKind::Proc(ProcNode::File(file)) = &self.inode.kind else { return Err(-EINVAL) };
        // In every read, also if there is a text already: it tells about a process
        // that may be gone, or that this reader may not see.
        file.check()?;
        if count == 0 {
            return Ok(0);
        }
        let text = self.text_at(file, pos)?;
        let rest = usize::try_from(pos).ok().and_then(|pos| text.get(pos..)).unwrap_or(&[]);
        let mut done = 0;
        for piece in rest[..rest.len().min(count)].chunks(CHUNK) {
            let arrived = to.put(done, piece);
            done += arrived;
            if arrived < piece.len() {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
        }
        Ok(done)
    }
}

impl FileOps for TextFile {
    /// Copies from the file's position on, and moves it past the bytes that were
    /// copied. The caller has the position's lock.
    fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        let pos = file.pos();
        let n = self.copy_out(pos, to, count)?;
        file.set_pos(pos + n as u64);
        Ok(n)
    }

    fn read_at(&self, pos: u64, to: &mut Dest<'_>, count: usize) -> Option<Result<usize, i64>> {
        Some(self.copy_out(pos, to, count))
    }

    /// `vfs_open` opens no file of `/proc` for writing.
    fn write(&self, _: &File, _: &Source<'_>, _: usize) -> Result<usize, i64> {
        Err(-EINVAL)
    }

    /// Nobody knows the length before the text is made (`seq_lseek`,
    /// `seq_file.c:309`).
    fn seek(&self) -> Seek {
        Seek::Listing
    }
}
