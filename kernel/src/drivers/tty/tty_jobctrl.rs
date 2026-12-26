// SPDX-License-Identifier: GPL-2.0-only
//! Job control: which session owns the terminal, and which of its process
//! groups is in front. That group gets the signals of Ctrl-C and Ctrl-\, and
//! only it may read. Linux counterpart: `drivers/tty/tty_jobctrl.c`.
//!
//! The lock order is `TASKLIST`, then `TTY`. A signal is sent with `TTY`
//! unlocked.

use crate::drivers::tty::tty_io::with_tty;
use crate::fs::file_table::File;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::current;
use crate::kernel::signal::kill_pgrp;
use crate::kernel::task::Pid;
use foundation::uaccess::{UserPtr, copy_from_user, put_user_i32};
use klib::signal::{SigFields, SigInfo};
use klib::uapi::errno::{EFAULT, EINVAL, EIO, ENOTTY, EPERM, ESRCH};
use klib::uapi::signal::{SI_KERNEL, SIG_IGN, SIGCONT, SIGHUP, SIGTTOU};

/// The caller's process group and session.
fn my_group_and_session() -> (Pid, Pid) {
    let me = current().pid;
    let tree = TASKLIST.lock();
    (tree.pgid(me).unwrap_or(0), tree.sid(me).unwrap_or(0))
}

/// Sends signal `signo` from the kernel to group `pgrp`; 0 is nobody.
pub fn signal_front_group(pgrp: Pid, signo: u8) {
    if pgrp != 0 {
        // `-ESRCH`: the group has ended, and the terminal still names it.
        let _ = kill_pgrp(pgrp, SigInfo { signo, code: SI_KERNEL, fields: SigFields::None });
    }
}

/// Whether the caller may read the terminal (`sig` is `SIGTTIN`) or change it
/// (`SIGTTOU`) (`__tty_check_change`, `:33-67`). It may if its group is in
/// front, or if the terminal belongs to another session or to none. Else
/// `-EIO`; but a change is fine if the caller blocks or ignores `SIGTTOU`, as
/// a shell does.
///
/// Linux sends `sig` to the group in place of most of these errors, which
/// stops it. We have no "stop" (M6 plan, Decisions 8 and 20). And Linux lets
/// everybody read `/dev/console` (`n_tty.c:2097`); we do not.
pub fn tty_check_change(sig: u8) -> Result<(), i64> {
    let (pgid, sid) = my_group_and_session();
    let behind = with_tty(|tty| tty.session == Some(sid) && tty.pgrp != pgid)?;
    if !behind {
        return Ok(());
    }
    let me = current();
    let mut signal = me.signal.lock();
    let ignored = signal.blocked().has(sig) || signal.action(sig, None).is_ok_and(|a| a.handler == SIG_IGN);
    if sig == SIGTTOU && ignored { Ok(()) } else { Err(-EIO) }
}

/// `TIOCSCTTY` (`tiocsctty`, `:365-412`): the terminal becomes the controlling
/// terminal of the caller's session, with the caller's group in front. Only a
/// session leader may ask, with a `file` that it can read. Nobody can take the
/// terminal from another session, whatever the argument is (M6 plan,
/// Decision 21).
pub fn tiocsctty(file: &File) -> Result<i64, i64> {
    let me = current().pid;
    let (pgid, sid) = my_group_and_session();
    with_tty(|tty| {
        if sid != me {
            return Err(-EPERM);
        }
        if tty.session == Some(sid) {
            return Ok(0);
        }
        if tty.session.is_some() || !file.readable() {
            return Err(-EPERM);
        }
        (tty.session, tty.pgrp) = (Some(sid), pgid);
        Ok(0)
    })?
}

/// `TIOCGPGRP` (`tiocgpgrp`, `:466-481`): writes the group in front to `p`.
/// `-ENOTTY` unless this is the caller's controlling terminal.
pub fn tiocgpgrp(p: UserPtr) -> Result<i64, i64> {
    let (_, sid) = my_group_and_session();
    let pgrp = with_tty(|tty| (tty.session == Some(sid)).then_some(tty.pgrp))?.ok_or(-ENOTTY)?;
    put_user_i32(p, pgrp as i32).map_err(|_| -EFAULT)?;
    Ok(0)
}

/// `TIOCSPGRP` (`tiocspgrp`, `:493-526`): puts the group whose number is at `p`
/// in front. It must be in the caller's session, which must own the terminal.
/// As in Linux, the number may also be a process that has made no group yet.
pub fn tiocspgrp(p: UserPtr) -> Result<i64, i64> {
    tty_check_change(SIGTTOU).map_err(|e| if e == -EIO { -ENOTTY } else { e })?;
    let mut bytes = [0; 4];
    copy_from_user(&mut bytes, p).map_err(|_| -EFAULT)?;
    let pgrp = Pid::try_from(i32::from_le_bytes(bytes)).map_err(|_| -EINVAL)?;
    let me = current().pid;
    let tree = TASKLIST.lock();
    let sid = tree.sid(me).unwrap_or(0);
    with_tty(|tty| {
        if tty.session != Some(sid) {
            return Err(-ENOTTY);
        }
        // `session_of_pgrp`, `:440-452`. Group 0 has no number in Linux.
        let member = tree.group(pgrp).next().map_or(pgrp, |(pid, _)| pid);
        match tree.sid(member) {
            Some(s) if pgrp != 0 && s == sid => tty.pgrp = pgrp,
            Some(_) if pgrp != 0 => return Err(-EPERM),
            _ => return Err(-ESRCH),
        }
        Ok(0)
    })?
}

/// Process `sid` ends. If it leads the session that owns the terminal, the
/// terminal is free again, and the group in front gets `SIGHUP` and `SIGCONT`
/// (`disassociate_ctty`, `:265-333`). The caller holds no lock.
pub fn disassociate_ctty(sid: Pid) {
    let front = with_tty(|tty| {
        if tty.session != Some(sid) {
            return 0;
        }
        tty.session = None;
        core::mem::take(&mut tty.pgrp)
    });
    let front = front.unwrap_or(0);
    signal_front_group(front, SIGHUP);
    signal_front_group(front, SIGCONT);
}
