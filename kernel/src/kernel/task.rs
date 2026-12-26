// SPDX-License-Identifier: GPL-2.0-only
//! A task: a thread that the scheduler runs, with its PID, its state and
//! its name. Linux counterpart: `struct task_struct`
//! (`include/linux/sched.h:835`), cut down.

use crate::fs::file_table::File;
use crate::fs::inode::Inode;
use crate::mm::mmap::SharedMm;
use alloc::sync::{Arc, Weak};
use core::fmt;
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};
use foundation::sync::SpinLock;
use foundation::task::Thread;
use klib::fs::fdtable::FdTable;
use klib::sched::NICE_0_WEIGHT;
use klib::process::INIT_PID;
use klib::sched::fair::Entity;
use klib::signal::SignalState;

/// A process ID. 0 is the idle task.
pub type Pid = u32;

/// The size of a task's name, its NUL included (`TASK_COMM_LEN`,
/// `sched.h:325`).
pub const TASK_COMM_LEN: usize = 16;

/// What a task is doing (Linux `__state`: `TASK_RUNNING`,
/// `TASK_INTERRUPTIBLE`, `TASK_DEAD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Running, or ready to run.
    Running,
    /// Asleep until `wake_up_process`.
    Interruptible,
    /// Exited; never runs again.
    Dead,
}

impl TaskState {
    const fn to_u8(self) -> u8 {
        match self {
            TaskState::Running => 0,
            TaskState::Interruptible => 1,
            TaskState::Dead => 2,
        }
    }

    fn from_u8(v: u8) -> TaskState {
        match v {
            0 => TaskState::Running,
            1 => TaskState::Interruptible,
            _ => TaskState::Dead,
        }
    }
}

pub struct Task {
    pub pid: Pid,
    pub thread: Arc<Thread>,
    /// A [`TaskState`]. A plain load and store: a task sets its own state,
    /// and a wake-up sets it under the run-queue lock.
    state: AtomicU8,
    /// The task's EEVDF entity while it is not queued. While it is queued,
    /// the entity lives in the run queue and this is `None`.
    se: SpinLock<Option<Entity>>,
    /// The name, NUL-padded (Linux `comm`).
    comm: SpinLock<[u8; TASK_COMM_LEN]>,
    /// The user address space; `None` for a kernel thread, which runs on
    /// the kernel's own low table (Linux `mm`). Clone the `Arc` out of the
    /// slot, then lock the space. Neither lock is held across a user copy,
    /// `schedule()`, a `TASKLIST` or `RQ` lock, or the drop of a `SharedMm`.
    pub mm: SpinLock<Option<SharedMm>>,
    /// The file descriptors (Linux `files`). A leaf lock; a file that
    /// leaves the table is dropped after the guard.
    pub files: SpinLock<FdTable<Arc<File>>>,
    /// The working directory; `None` is the root (Linux `fs->pwd`). A leaf
    /// lock; the old directory is dropped after the guard.
    pub cwd: SpinLock<Option<Arc<Inode>>>,
    /// For a `vfork` child that still uses its parent's memory: the parent,
    /// which sleeps until `mm_release` takes this (Linux `vfork_done`). A
    /// leaf lock.
    pub vfork_parent: SpinLock<Option<Weak<Task>>>,
    /// The signals: what each one does, which are blocked and which wait
    /// (Linux `sighand`, `pending`, `blocked` and `signal`). A leaf lock:
    /// wake the task after the guard is gone, because that takes `RQ`.
    pub signal: SpinLock<SignalState>,
}

/// `name` cut to 15 bytes and NUL-padded, as `strscpy` cuts it.
fn comm_bytes(name: &[u8]) -> [u8; TASK_COMM_LEN] {
    let mut comm = [0; TASK_COMM_LEN];
    let n = name.len().min(TASK_COMM_LEN - 1);
    comm[..n].copy_from_slice(&name[..n]);
    comm
}

impl Task {
    /// A running, not yet queued task of nice 0, named `comm` (cut to 15
    /// bytes, as `strscpy` cuts it), with no address space and no files. Its signals
    /// all have the default action; PID 1 is safe from those.
    pub fn new(pid: Pid, thread: Arc<Thread>, comm: &str) -> Task {
        Task {
            pid,
            thread,
            state: AtomicU8::new(TaskState::Running.to_u8()),
            se: SpinLock::new(Some(Entity::new(NICE_0_WEIGHT))),
            comm: SpinLock::new(comm_bytes(comm.as_bytes())),
            mm: SpinLock::new(None),
            files: SpinLock::new(FdTable::new()),
            cwd: SpinLock::new(None),
            vfork_parent: SpinLock::new(None),
            signal: SpinLock::new(SignalState::new(pid == INIT_PID)),
        }
    }

    pub fn state(&self) -> TaskState {
        TaskState::from_u8(self.state.load(Relaxed))
    }

    pub fn set_state(&self, s: TaskState) {
        self.state.store(s.to_u8(), Relaxed);
    }

    /// The task's name.
    pub fn comm(&self) -> Comm {
        Comm(*self.comm.lock())
    }

    /// Renames the task (Linux `__set_task_comm`, from exec).
    pub fn set_comm(&self, name: &[u8]) {
        *self.comm.lock() = comm_bytes(name);
    }

    /// Takes the entity out, for queueing; `None` if it is queued.
    pub(crate) fn take_se(&self) -> Option<Entity> {
        self.se.lock().take()
    }

    /// Puts the entity back after a dequeue.
    pub(crate) fn put_se(&self, se: Entity) {
        *self.se.lock() = Some(se);
    }

    /// The entity's run time, while the task is not queued.
    pub(crate) fn se_runtime(&self) -> Option<u64> {
        self.se.lock().map(|se| se.sum_exec_runtime)
    }
}

/// A copy of a task's name, printable.
#[derive(Clone, Copy)]
pub struct Comm([u8; TASK_COMM_LEN]);

impl Comm {
    /// The name's bytes, without the NUL padding.
    pub fn as_bytes(&self) -> &[u8] {
        let len = self.0.iter().position(|&b| b == 0).unwrap_or(TASK_COMM_LEN);
        &self.0[..len]
    }
}

impl fmt::Display for Comm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match core::str::from_utf8(self.as_bytes()) {
            Ok(s) => f.write_str(s),
            Err(_) => f.write_str("?"),
        }
    }
}
