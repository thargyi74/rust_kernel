// SPDX-License-Identifier: GPL-2.0-only
//! `ppoll`: waiting for one of several files. Linux counterpart:
//! `fs/select.c` (`do_poll` at `:883`, `do_sys_poll` at `:974`,
//! `poll_select_finish` at `:295`).

use crate::fs::file::fget;
use crate::fs::file_table::File;
use crate::kernel::sched::core::current;
use crate::kernel::signal::{SIGSET_SIZE, signal_pending};
use crate::kernel::task::{Task, TaskState};
use crate::time::timer::{Deadline, sleep_until};
use crate::time::{get_timespec64, put_timespec64};
use alloc::sync::Arc;
use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user, get_user_u64};
use klib::signal::{ERESTARTNOHAND, SigSet};
use klib::uapi::errno::{EFAULT, EINTR, EINVAL};
use klib::uapi::poll::{POLLERR, POLLHUP, POLLNVAL};

/// The most entries: as many as a process can have fds (`RLIMIT_NOFILE`).
const MAX_FDS: usize = 64;
/// The size of a `struct pollfd` (`poll.h:36-40`): the fd, then `events` and
/// `revents` with 16 bits each.
const POLLFD_SIZE: usize = 8;
/// Where `revents` is in it.
const REVENTS: u64 = 6;

/// One entry.
struct PollFd {
    /// `None` if the fd is negative or not open.
    file: Option<Arc<File>>,
    /// What the program wants to know.
    events: u16,
    /// What is so.
    revents: u16,
}

impl PollFd {
    const NONE: PollFd = PollFd { file: None, events: 0, revents: 0 };

    fn from_bytes(b: &[u8; POLLFD_SIZE]) -> PollFd {
        let fd = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let events = u16::from_le_bytes([b[4], b[5]]);
        match u32::try_from(fd).map(fget) {
            // A negative fd switches the entry off.
            Err(_) => PollFd::NONE,
            Ok(Err(_)) => PollFd { file: None, events, revents: POLLNVAL },
            Ok(Ok(file)) => PollFd { file: Some(file), events, revents: 0 },
        }
    }

    /// Asks the file again (`do_pollfd`, `select.c:860-881`). Returns whether
    /// there is anything to report.
    fn look(&mut self) -> bool {
        if let Some(file) = &self.file {
            self.revents = file.ops().poll() & (self.events | POLLERR | POLLHUP);
        }
        self.revents != 0
    }
}

/// `ppoll(ufds, nfds, tsp, sigmask, size)` (`select.c:1092-1114`): waits
/// until one of the files is ready, and returns how many are; 0 if the time
/// at `tsp` is over first. A NULL `tsp` is no limit, and a time of 0 only
/// looks. With a `sigmask` those signals, and no others, are blocked
/// meanwhile. A handler ends the wait with `-EINTR`. The time that is left
/// goes back to `tsp`.
pub fn sys_ppoll(ufds: u64, nfds: u32, tsp: u64, sigmask: u64, size: u64) -> i64 {
    match do_ppoll(ufds, nfds, tsp, sigmask, size) {
        Ok(n) => n as i64,
        Err(e) => e,
    }
}

fn do_ppoll(ufds: u64, nfds: u32, tsp: u64, sigmask: u64, size: u64) -> Result<usize, i64> {
    let mut only_look = false;
    let limit = if tsp == 0 {
        None
    } else {
        let (sec, nsec) = get_timespec64(tsp)?;
        only_look = (sec, nsec) == (0, 0);
        Some(Deadline::after(sec, nsec)?)
    };
    if sigmask != 0 {
        if size != SIGSET_SIZE {
            return Err(-EINVAL);
        }
        let set = get_user_u64(UserPtr(sigmask)).map_err(|_| -EFAULT)?;
        current().signal.lock().suspend(SigSet(set));
    }
    let ret = do_sys_poll(ufds, nfds, limit.as_ref());
    // `poll_select_finish`. After a signal the old mask must wait: the signal
    // may be one that only the new mask lets through. Then the handler's
    // frame keeps the old one, or `do_signal` restores it.
    let interrupted = ret == Err(-ERESTARTNOHAND);
    if !interrupted {
        current().signal.lock().restore_mask();
    }
    if let Some(limit) = &limit
        && !only_look
        && put_timespec64(tsp, limit.left()).is_err()
        && interrupted
    {
        // The call must not start again with the whole time.
        return Err(-EINTR);
    }
    ret
}

fn do_sys_poll(ufds: u64, nfds: u32, limit: Option<&Deadline>) -> Result<usize, i64> {
    let n = nfds as usize;
    if n > MAX_FDS {
        return Err(-EINVAL);
    }
    let mut bytes = [0; MAX_FDS * POLLFD_SIZE];
    copy_from_user(&mut bytes[..n * POLLFD_SIZE], UserPtr(ufds)).map_err(|_| -EFAULT)?;
    let mut fds = [PollFd::NONE; MAX_FDS];
    let fds = &mut fds[..n];
    for (fd, b) in fds.iter_mut().zip(bytes.as_chunks::<POLLFD_SIZE>().0) {
        *fd = PollFd::from_bytes(b);
    }
    let me = current();
    let ready = do_poll(&me, fds, limit);
    // On every way out.
    me.set_state(TaskState::Running);
    for file in fds.iter().filter_map(|fd| fd.file.as_ref()) {
        file.ops().poll_unwait(&me);
    }
    let ready = ready?;
    for (i, fd) in fds.iter().enumerate() {
        // The copy from there has checked that this does not wrap.
        let at = UserPtr(ufds + (i * POLLFD_SIZE) as u64 + REVENTS);
        copy_to_user(at, &fd.revents.to_le_bytes()).map_err(|_| -EFAULT)?;
    }
    Ok(ready)
}

/// Looks and sleeps until something is ready, a signal waits or the time is
/// over, in this order: what is ready is never lost to a signal.
fn do_poll(me: &Arc<Task>, fds: &mut [PollFd], limit: Option<&Deadline>) -> Result<usize, i64> {
    loop {
        let over = limit.is_some_and(Deadline::passed);
        if !over {
            for file in fds.iter().filter_map(|fd| fd.file.as_ref()) {
                file.ops().poll_wait(me)?;
            }
            // Before the look, so that a waker after it still wakes us. With
            // the barrier: the files have different locks, or none.
            me.set_state_mb(TaskState::Interruptible);
        }
        let ready: usize = fds.iter_mut().map(|fd| usize::from(fd.look())).sum();
        if ready > 0 {
            return Ok(ready);
        }
        if signal_pending() {
            return Err(-ERESTARTNOHAND);
        }
        if over {
            return Ok(0);
        }
        // The next round sees why it woke.
        let _ = sleep_until(limit.map(Deadline::expires));
    }
}
