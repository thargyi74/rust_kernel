// SPDX-License-Identifier: GPL-2.0-only
//! A task: a thread that the scheduler runs, with its PID, its state and
//! its name. Linux counterpart: `struct task_struct`
//! (`include/linux/sched.h:835`), cut down.

use crate::fs::file_table::File;
use crate::fs::inode::Inode;
use crate::mm::mmap::SharedMm;
use crate::time::timekeeping::ktime_get;
use crate::time::timer::Deadline;
use alloc::sync::{Arc, Weak};
use core::fmt;
use core::sync::atomic::{
    AtomicU8, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release, SeqCst},
    fence,
};
use foundation::smp::NR_CPUS;
use foundation::sync::SpinLock;
use foundation::task::Thread;
use klib::cpumask::CpuMask;
use klib::fs::fdtable::FdTable;
use klib::sched::NICE_0_WEIGHT;
use klib::sched::cputime::CpuTime;
use klib::process::INIT_PID;
use klib::sched::fair::Entity;
use klib::signal::SignalState;

/// A process ID. 0 is the idle task.
pub type Pid = u32;

/// The size of a task's name, its NUL included (`TASK_COMM_LEN`,
/// `sched.h:325`).
pub const TASK_COMM_LEN: usize = 16;

/// [`Task::cpu`] while a task is on its way from one CPU's run queue to
/// another's. It is no CPU's number, so nothing may use it as an index.
const MOVING: u32 = NR_CPUS as u32;

/// What a task is doing (Linux `__state`: `TASK_RUNNING`,
/// `TASK_INTERRUPTIBLE`, `TASK_STOPPED`, `TASK_DEAD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Running, or ready to run.
    Running,
    /// Asleep until `wake_up_process`.
    Interruptible,
    /// Stopped by a signal, until `SIGCONT` or `SIGKILL` comes: only
    /// `wake_up_stopped` ends it. A task gets this state under `TASKLIST`.
    Stopped,
    /// Exited; never runs again.
    Dead,
}

impl TaskState {
    const fn to_u8(self) -> u8 {
        match self {
            TaskState::Running => 0,
            TaskState::Interruptible => 1,
            TaskState::Stopped => 2,
            TaskState::Dead => 3,
        }
    }

    fn from_u8(v: u8) -> TaskState {
        match v {
            0 => TaskState::Running,
            1 => TaskState::Interruptible,
            2 => TaskState::Stopped,
            _ => TaskState::Dead,
        }
    }
}

/// What `restart_syscall` goes on with: a call that a signal interrupted, and
/// that must not simply start again (Linux `struct restart_block`, with a
/// function pointer, `include/linux/restart_block.h:26`).
#[derive(Debug, Clone, Copy)]
pub enum RestartBlock {
    Nothing,
    /// A sleep until `until`. What is left goes to user address `rmtp`, if that
    /// is not 0, when the next signal comes.
    Nanosleep { until: Deadline, rmtp: u64 },
}

pub struct Task {
    pub pid: Pid,
    pub thread: Arc<Thread>,
    /// A [`TaskState`]. A plain load and store: a task sets its own state,
    /// and a wake-up sets it under the run-queue lock.
    state: AtomicU8,
    /// The CPU whose run queue the task belongs to (Linux `task_cpu`), or
    /// [`MOVING`]. Written under that queue's lock.
    cpu: AtomicU32,
    /// The CPUs on which the task may run, as [`CpuMask::bits`] (Linux
    /// `cpus_mask`). Only the task itself changes it, while it runs, under
    /// the lock of its run queue.
    cpus_allowed: AtomicU64,
    /// The task's EEVDF entity while it is not queued. While it is queued,
    /// the entity lives in the run queue and this is `None`.
    se: SpinLock<Option<Entity>>,
    /// The ticks that found the task in user mode, and in the kernel, up to its
    /// last switch (Linux `utime` and `stime`, in nanoseconds). Plain loads and
    /// stores: written under the lock of its run queue.
    user_ticks: AtomicU64,
    system_ticks: AtomicU64,
    /// The last answer of `sched::cputime::task_cputime` (Linux
    /// `prev_cputime`). A leaf lock.
    pub cputime: SpinLock<CpuTime>,
    /// When the task was made, in nanoseconds since the boot (Linux
    /// `start_time`). An `execve` does not change it.
    pub start_ns: u64,
    /// The name, NUL-padded (Linux `comm`).
    comm: SpinLock<[u8; TASK_COMM_LEN]>,
    /// The arguments of the last `execve`, for `/proc/PID/cmdline`
    /// (`klib::fs::proc::cmdline`): empty for a kernel thread and after the exit.
    /// A `fork` shares them. A leaf lock; the old ones are dropped after the guard.
    pub cmdline: SpinLock<Arc<[u8]>>,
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
    /// The rights that a new file or directory does not get (Linux
    /// `fs->umask`). A plain load and store: only the task itself changes it.
    umask: AtomicU32,
    /// For a `vfork` child that still uses its parent's memory: the parent,
    /// which sleeps until `mm_release` takes this (Linux `vfork_done`). A
    /// leaf lock.
    pub vfork_parent: SpinLock<Option<Weak<Task>>>,
    /// For the feature `measure` only: when the task was woken, and how
    /// (`sched::measure::woken`); 0 once it runs.
    pub woken: AtomicU64,
    /// The signals: what each one does, which are blocked and which wait
    /// (Linux `sighand`, `pending`, `blocked` and `signal`). A leaf lock:
    /// wake the task after the guard is gone, because that takes `RQ`.
    pub signal: SpinLock<SignalState>,
    /// The rest of an interrupted call (Linux `restart_block`). Only the task
    /// itself uses it. A leaf lock.
    pub restart: SpinLock<RestartBlock>,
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
    /// bytes, as `strscpy` cuts it), with no address space and no files, that
    /// may run on the CPUs of `allowed`: its creator's mask, as in Linux. Its
    /// signals all have the default action; PID 1 is safe from those.
    pub fn new(pid: Pid, thread: Arc<Thread>, comm: &str, allowed: CpuMask) -> Task {
        Task {
            pid,
            thread,
            state: AtomicU8::new(TaskState::Running.to_u8()),
            // Until its first queue, which sets it: nobody looks at it there.
            cpu: AtomicU32::new(0),
            cpus_allowed: AtomicU64::new(allowed.bits()),
            se: SpinLock::new(Some(Entity::new(NICE_0_WEIGHT))),
            user_ticks: AtomicU64::new(0),
            system_ticks: AtomicU64::new(0),
            cputime: SpinLock::new(CpuTime::default()),
            start_ns: ktime_get(),
            comm: SpinLock::new(comm_bytes(comm.as_bytes())),
            cmdline: SpinLock::new(Arc::default()),
            mm: SpinLock::new(None),
            files: SpinLock::new(FdTable::new()),
            cwd: SpinLock::new(None),
            // `init_fs` (`fs/fs_struct.c:225`).
            umask: AtomicU32::new(0o022),
            vfork_parent: SpinLock::new(None),
            woken: AtomicU64::new(0),
            signal: SpinLock::new(SignalState::new(pid == INIT_PID)),
            // For a child too: its parent's sleep is not its own.
            restart: SpinLock::new(RestartBlock::Nothing),
        }
    }

    /// The rights that a new file or directory does not get.
    pub fn umask(&self) -> u32 {
        self.umask.load(Relaxed)
    }

    /// Sets [`umask`](Self::umask): the running task's own, or that of a child
    /// that has not run yet.
    pub fn set_umask(&self, mask: u32) {
        self.umask.store(mask, Relaxed);
    }

    pub fn state(&self) -> TaskState {
        TaskState::from_u8(self.state.load(Relaxed))
    }

    /// Sets the state, without any order to other memory (Linux
    /// `__set_current_state`). To go to sleep with it, the condition must lie
    /// under a lock that the waker takes too; else use
    /// [`set_state_mb`](Self::set_state_mb).
    pub fn set_state(&self, s: TaskState) {
        self.state.store(s.to_u8(), Relaxed);
    }

    /// Sets the state, then a full barrier (`smp_store_mb`, the body of
    /// Linux's `set_current_state`): what the task reads next, it reads after
    /// others can see the state. Unlike `sched::core::set_current_state` it
    /// takes no run-queue lock.
    ///
    /// The waker does the same the other way round: it makes the condition
    /// true, then `wake_up_process` has a full barrier, then it reads the
    /// state. So either the sleeper sees the condition, or the waker sees the
    /// sleeper. Without the two barriers both could miss.
    pub fn set_state_mb(&self, s: TaskState) {
        self.set_state(s);
        fence(SeqCst);
    }

    /// The CPU whose run queue the task belongs to, or `None` while it moves
    /// to another one. `Acquire`: with the number come the entity and the
    /// state that the last queue left. The answer may be old at once, so look
    /// again under that queue's lock.
    pub fn cpu(&self) -> Option<usize> {
        match self.cpu.load(Acquire) {
            MOVING => None,
            cpu => Some(cpu as usize),
        }
    }

    /// Under the lock of `cpu`'s run queue, which has just got the task.
    pub(crate) fn set_cpu(&self, cpu: usize) {
        self.cpu.store(cpu as u32, Release);
    }

    /// Under the lock of the run queue that the task has left: it is on its
    /// way to another one. `Release`, for [`cpu`](Self::cpu).
    pub(crate) fn set_moving(&self) {
        self.cpu.store(MOVING, Release);
    }

    /// Under the lock of the task's run queue, for the running task.
    pub(crate) fn set_allowed(&self, mask: CpuMask) {
        self.cpus_allowed.store(mask.bits(), Relaxed);
    }

    /// The CPUs on which the task may run.
    pub fn allowed(&self) -> CpuMask {
        CpuMask::from_bits(self.cpus_allowed.load(Relaxed))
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

    /// Under the lock of the run queue that the task has just run on: it gets
    /// the ticks since its last switch.
    pub(crate) fn add_ticks(&self, user: u64, system: u64) {
        self.user_ticks.store(self.user_ticks.load(Relaxed) + user, Relaxed);
        self.system_ticks.store(self.system_ticks.load(Relaxed) + system, Relaxed);
    }

    /// The ticks in user mode and in the kernel, up to the last switch. Under
    /// the lock of the task's run queue.
    pub(crate) fn ticks(&self) -> (u64, u64) {
        (self.user_ticks.load(Relaxed), self.system_ticks.load(Relaxed))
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
