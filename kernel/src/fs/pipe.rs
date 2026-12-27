// SPDX-License-Identifier: GPL-2.0-only
//! Pipes. Linux counterpart: `fs/pipe.c`. The bytes and the rule for atomic
//! writes are `klib::fs::pipe`; this file adds the two ends, sleeping and
//! waking.
//!
//! The pipe's lock is a leaf: under it there is no user copy, no
//! `schedule()` and no wake-up. A call that sleeps follows the steps in
//! `kernel::sched::wait`.
//!
//! A read copies the bytes out while they are still in the pipe, and takes
//! them out only after the copy, so that a bad address loses none. So one
//! reader at a time has the turn, `read_turn`, from its look at the pipe to
//! the end of its last copy. It never sleeps for a writer with it. (Linux
//! holds one mutex, `pipe->mutex`, for readers and writers.) A writer needs no
//! turn: each piece goes in under the pipe's lock.

use crate::fs::file::get_unused_fd;
use crate::fs::file_table::{File, FileOps};
use crate::kernel::locking::mutex::{Mutex, MutexGuard};
use crate::kernel::sched::core::current;
use crate::kernel::sched::wait::{WaitQueue, sleep_interruptible, wake_all};
use crate::kernel::signal::send_sigpipe;
use crate::kernel::task::{Task, TaskState};
use alloc::boxed::Box;
use alloc::sync::Arc;
use foundation::sync::{SpinLock, SpinLockGuard};
use foundation::uaccess::{Dest, Source, UserPtr, copy_to_user};
use klib::fs::open::{OpenFlags, pipe2_flags};
use klib::fs::pipe::{PIPE_BUF, PipeRing, writable_now};
use klib::signal::ERESTARTSYS;
use klib::uapi::errno::{EAGAIN, EBADF, EFAULT, ENFILE, ENOMEM, EPIPE};
use klib::uapi::poll::{POLLERR, POLLHUP, POLLIN, POLLOUT};

/// The most pipes in the whole system.
pub const PIPE_MAX: usize = 64;

/// How many `Pipe`s exist. A leaf lock.
static NR_PIPES: SpinLock<usize> = SpinLock::new(0);

/// How many pipes exist in the whole system.
pub fn nr_pipes() -> usize {
    *NR_PIPES.lock()
}

/// How much a read copies to user memory at a time (M5 plan, Decision 11).
const CHUNK: usize = 256;

/// One pipe (Linux `struct pipe_inode_info`). Its two ends keep it alive.
struct Pipe {
    /// Who has it is the only one that takes bytes out. Taken before `inner`.
    read_turn: Mutex,
    inner: SpinLock<PipeInner>,
}

struct PipeInner {
    ring: PipeRing,
    /// How many read ends and write ends are open: 1 or 0 each, as every
    /// fd for an end shares one `File`.
    readers: u32,
    writers: u32,
    /// Readers that wait for bytes, or for the last writer to go.
    rd_wait: WaitQueue,
    /// Writers that wait for space, or for the last reader to go.
    wr_wait: WaitQueue,
}

impl Pipe {
    /// A new pipe's two ends (`alloc_pipe_info`). `-ENFILE` if there are
    /// `PIPE_MAX` pipes already, `-ENOMEM` if there is no memory.
    fn new_ends() -> Result<(PipeReader, PipeWriter), i64> {
        let ring = PipeRing::new().ok_or(-ENOMEM)?;
        {
            let mut n = NR_PIPES.lock();
            if *n >= PIPE_MAX {
                return Err(-ENFILE);
            }
            *n += 1;
        }
        let (rd_wait, wr_wait) = (WaitQueue::new(), WaitQueue::new());
        let inner = PipeInner { ring, readers: 1, writers: 1, rd_wait, wr_wait };
        let pipe = Arc::new(Pipe { read_turn: Mutex::new(), inner: SpinLock::new(inner) });
        Ok((PipeReader(pipe.clone()), PipeWriter(pipe)))
    }

    /// Sleeps on the queue that `queue` picks, until a waker of that queue,
    /// or anything else, wakes the running task `me`. Takes the guard under
    /// which the caller saw that it must wait, and a reader's `turn`, which it
    /// gives back before it sleeps. The caller checks again.
    /// `-ERESTARTSYS` if a signal waits; either way `me` is out of the queue.
    fn sleep(
        &self,
        // Before `inner`, so that an early return drops it after `inner`.
        turn: Option<MutexGuard<'_>>,
        mut inner: SpinLockGuard<'_, PipeInner>,
        me: &Arc<Task>,
        queue: fn(&mut PipeInner) -> &mut WaitQueue,
    ) -> Result<(), i64> {
        queue(&mut inner).add(me)?;
        // A plain store: `set_current_state` would take the run-queue lock.
        // The pipe's lock orders it: every waker changes the pipe under it.
        me.set_state(TaskState::Interruptible);
        drop(inner);
        drop(turn);
        let slept = sleep_interruptible();
        // A child's exit and a signal wake a task wherever it sleeps.
        queue(&mut self.inner.lock()).remove(me);
        slept.map_err(|_| -ERESTARTSYS)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        *NR_PIPES.lock() -= 1;
    }
}

/// The read end of a pipe. Its drop is the last reader's `pipe_release`.
struct PipeReader(Arc<Pipe>);

/// The write end of a pipe. Its drop is the last writer's `pipe_release`.
struct PipeWriter(Arc<Pipe>);

impl FileOps for PipeReader {
    /// `anon_pipe_read` (`pipe.c:343-479`): the bytes that are there at the
    /// first look, up to `count`. A writer on another CPU may add more
    /// meanwhile, but they are for the next call: otherwise one call could keep
    /// the readers' turn for as long as somebody writes. An empty pipe gives 0
    /// once it has no writer; until then the call sleeps, or gives `-EAGAIN`
    /// with `O_NONBLOCK`; a signal ends the sleep with `-ERESTARTSYS`, before
    /// any byte has moved. Bytes that could not be copied out stay in the pipe.
    fn read(&self, file: &File, to: &mut Dest<'_>, count: usize) -> Result<usize, i64> {
        if count == 0 {
            return Ok(0);
        }
        let me = current();
        // Until the end of the call: the bytes that it sees stay there.
        let (_turn, count) = loop {
            let turn = self.0.read_turn.lock();
            let inner = self.0.inner.lock();
            if !inner.ring.is_empty() {
                break (turn, count.min(inner.ring.len()));
            }
            if inner.writers == 0 {
                return Ok(0);
            }
            if file.nonblock() {
                return Err(-EAGAIN);
            }
            self.0.sleep(Some(turn), inner, &me, |p| &mut p.rd_wait)?;
        };
        let mut stage = [0; CHUNK];
        let mut done = 0;
        while done < count {
            let n = self.0.inner.lock().ring.peek(&mut stage[..(count - done).min(CHUNK)]);
            if n == 0 {
                break;
            }
            let arrived = to.put(done, &stage[..n]);
            if arrived > 0 {
                let writers = {
                    let mut inner = self.0.inner.lock();
                    // Still the same bytes: writers only add some, and this
                    // reader has the turn.
                    inner.ring.consume(arrived);
                    // Any space at all may be what a writer waits for.
                    inner.wr_wait.take()
                };
                wake_all(writers);
                done += arrived;
            }
            if arrived < n {
                return if done > 0 { Ok(done) } else { Err(-EFAULT) };
            }
        }
        Ok(done)
    }

    fn write(&self, _: &File, _: &Source<'_>, _: usize) -> Result<usize, i64> {
        Err(-EBADF)
    }

    /// `pipe_poll` (`pipe.c:733-789`).
    fn poll(&self) -> u16 {
        let inner = self.0.inner.lock();
        let bytes = if inner.ring.is_empty() { 0 } else { POLLIN };
        bytes | if inner.writers == 0 { POLLHUP } else { 0 }
    }

    fn poll_wait(&self, t: &Arc<Task>) -> Result<(), i64> {
        self.0.inner.lock().rd_wait.add(t)
    }

    fn poll_unwait(&self, t: &Arc<Task>) {
        self.0.inner.lock().rd_wait.remove(t);
    }
}

/// A write that goes on: who writes, to which open file, how many bytes in all,
/// and whether it may sleep while the pipe is full. `O_NONBLOCK` forbids that
/// too.
struct Writing<'a> {
    me: &'a Arc<Task>,
    file: &'a File,
    total: usize,
    may_sleep: bool,
}

impl PipeWriter {
    /// Puts `bytes`, a part of the write `w`, into the pipe, and sleeps while
    /// it is full. Returns how many went in, and why it stopped before the end,
    /// if it did: the last reader has gone (`-EPIPE`, and the writer gets
    /// `SIGPIPE`), or the pipe is full and it may not sleep (`-EAGAIN`) or got a
    /// signal (`-ERESTARTSYS`). A write of at most `PIPE_BUF` bytes goes in
    /// whole or not at all.
    fn push(&self, w: &Writing<'_>, bytes: &[u8]) -> (usize, Result<(), i64>) {
        let mut rest = bytes;
        let done = |rest: &[u8]| bytes.len() - rest.len();
        while !rest.is_empty() {
            let mut inner = self.0.inner.lock();
            if inner.readers == 0 {
                // No signal is sent under a pipe's lock.
                drop(inner);
                send_sigpipe(w.me);
                return (done(rest), Err(-EPIPE));
            }
            let n = writable_now(inner.ring.space(), rest.len(), w.total);
            if n == 0 {
                if !w.may_sleep || w.file.nonblock() {
                    return (done(rest), Err(-EAGAIN));
                }
                if let Err(e) = self.0.sleep(None, inner, w.me, |p| &mut p.wr_wait) {
                    return (done(rest), Err(e));
                }
                continue;
            }
            inner.ring.push(&rest[..n]);
            let readers = inner.rd_wait.take();
            drop(inner);
            wake_all(readers);
            rest = &rest[n..];
        }
        (done(rest), Ok(()))
    }

    /// `anon_pipe_write` (`pipe.c:507-676`): all `w.total` bytes. It ends early
    /// when [`push`](Self::push) stops, or when a piece cannot be copied in;
    /// then it returns the bytes written before that, or the reason if there are
    /// none.
    fn write_all(&self, w: &Writing<'_>, from: &Source<'_>) -> Result<usize, i64> {
        let mut stage = [0; PIPE_BUF];
        let mut done = 0;
        let end = |done: usize, e: i64| if done > 0 { Ok(done) } else { Err(e) };
        while done < w.total {
            let piece = &mut stage[..(w.total - done).min(PIPE_BUF)];
            if from.get(done, piece).is_err() {
                return end(done, -EFAULT);
            }
            let (n, stopped) = self.push(w, piece);
            done += n;
            if let Err(e) = stopped {
                return end(done, e);
            }
        }
        Ok(done)
    }
}

impl FileOps for PipeWriter {
    fn read(&self, _: &File, _: &mut Dest<'_>, _: usize) -> Result<usize, i64> {
        Err(-EBADF)
    }

    /// All `count` bytes, sleeping while the pipe is full. It ends early when
    /// the last reader goes, when a piece cannot be copied in, or, when the pipe
    /// is full, with `O_NONBLOCK` or for a signal; then it returns the bytes
    /// written before that, or `-EPIPE`, `-EFAULT`, `-EAGAIN` or `-ERESTARTSYS`
    /// if there are none. With no reader the writer also gets `SIGPIPE`, even if
    /// some bytes were written.
    fn write(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> {
        self.write_all(&Writing { me: &current(), file, total: count, may_sleep: true }, from)
    }

    fn write_now(&self, file: &File, from: &Source<'_>, count: usize) -> Result<usize, i64> {
        self.write_all(&Writing { me: &current(), file, total: count, may_sleep: false }, from)
    }

    fn wait_room(&self, count: usize) -> Result<(), i64> {
        let me = current();
        loop {
            let inner = self.0.inner.lock();
            if inner.readers == 0 || inner.ring.space() >= count.min(PIPE_BUF) {
                return Ok(());
            }
            self.0.sleep(None, inner, &me, |p| &mut p.wr_wait)?;
        }
    }

    /// One record: [`writable_now`] never splits it, so an error means that
    /// nothing went in.
    fn write_record(&self, file: &File, bytes: &[u8]) -> Option<Result<usize, i64>> {
        debug_assert!(bytes.len() <= PIPE_BUF);
        let writing = Writing { me: &current(), file, total: bytes.len(), may_sleep: true };
        let (n, stopped) = self.push(&writing, bytes);
        Some(stopped.map(|()| n))
    }

    /// `pipe_poll`. There must be room for the largest atomic write, so that
    /// one of any size does not sleep, or does not give `-EAGAIN`.
    fn poll(&self) -> u16 {
        let inner = self.0.inner.lock();
        let room = if inner.ring.space() >= PIPE_BUF { POLLOUT } else { 0 };
        room | if inner.readers == 0 { POLLERR } else { 0 }
    }

    fn poll_wait(&self, t: &Arc<Task>) -> Result<(), i64> {
        self.0.inner.lock().wr_wait.add(t)
    }

    fn poll_unwait(&self, t: &Arc<Task>) {
        self.0.inner.lock().wr_wait.remove(t);
    }
}

impl Drop for PipeReader {
    /// Writers that sleep will never have space: they get `-EPIPE`
    /// (`pipe_release`, `pipe.c:808-829`).
    fn drop(&mut self) {
        let writers = {
            let mut inner = self.0.inner.lock();
            inner.readers -= 1;
            inner.wr_wait.take()
        };
        wake_all(writers);
    }
}

impl Drop for PipeWriter {
    /// Readers that sleep will never have more bytes: they get EOF.
    fn drop(&mut self) {
        let readers = {
            let mut inner = self.0.inner.lock();
            inner.writers -= 1;
            inner.rd_wait.take()
        };
        wake_all(readers);
    }
}

/// `pipe2(fildes, flags)` (`do_pipe2`, `pipe.c:1115-1140`): makes a pipe,
/// and writes the fds of its read end and its write end to `fildes`. A call
/// that fails takes no fd: every step before the two `install`s gives back
/// what it took when it is dropped.
pub fn sys_pipe2(fildes: u64, flags: i32) -> i64 {
    match do_pipe2(fildes, flags) {
        Ok(()) => 0,
        Err(e) => e,
    }
}

fn do_pipe2(fildes: u64, flags: i32) -> Result<(), i64> {
    let flags = pipe2_flags(flags)?;
    let r = get_unused_fd()?;
    let w = get_unused_fd()?;
    let (reader, writer) = Pipe::new_ends()?;
    let end = OpenFlags { nonblock: flags.nonblock, ..OpenFlags::default() };
    let reader = File::new(Box::new(reader), &OpenFlags { read: true, ..end }, None)?;
    let writer = File::new(Box::new(writer), &OpenFlags { write: true, ..end }, None)?;
    let mut fds = [0; 8];
    fds[..4].copy_from_slice(&(r.fd() as i32).to_le_bytes());
    fds[4..].copy_from_slice(&(w.fd() as i32).to_le_bytes());
    copy_to_user(UserPtr(fildes), &fds).map_err(|_| -EFAULT)?;
    r.install(reader, flags.cloexec);
    w.install(writer, flags.cloexec);
    Ok(())
}
