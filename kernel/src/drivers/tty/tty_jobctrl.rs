// SPDX-License-Identifier: GPL-2.0-only
//! Job control: which session owns the terminal, and which of its process
//! groups is in front. That group gets the signals of Ctrl-C, Ctrl-\ and Ctrl-Z,
//! and only it may read. Linux counterpart: `drivers/tty/tty_jobctrl.c`.
//!
//! The lock order is `TASKLIST`, then `TTY`. The terminal's session and its
//! front group change only with both held. A signal is sent with `TTY` unlocked.

use crate::drivers::tty::tty_io::{Tty, with_tty};
use crate::fs::file_table::File;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::current;
use crate::kernel::signal::kill_pgrp_in;
use crate::kernel::smp::Deadline;
use crate::kernel::task::{Pid, Task};
use alloc::sync::Arc;
use foundation::uaccess::{UserPtr, copy_from_user, put_user_i32};
use klib::drivers::tty::jobctrl::{Access, background_access};
use klib::process::ProcessTree;
use klib::signal::{ERESTARTSYS, SigFields, SigInfo};
use klib::uapi::errno::{EFAULT, EINVAL, EIO, ENOTTY, ENXIO, EPERM, ESRCH};
use klib::uapi::signal::{SI_KERNEL, SIG_IGN, SIGCONT, SIGHUP, SIGTTIN, SIGTTOU};

/// How long [`wait_in_the_gap`] waits.
const GAP_MS: u64 = 50;

/// Runs `f` with the process tree and the terminal locked, in this order;
/// `-EIO` if there is no terminal.
fn with_tree_and_tty<R>(f: impl FnOnce(&ProcessTree<Arc<Task>>, &mut Tty) -> R) -> Result<R, i64> {
    let tree = TASKLIST.lock();
    with_tty(|tty| f(&tree, tty))
}

/// Sends signal `signo` from the kernel to group `pgrp`; 0 is nobody.
pub fn signal_front_group(pgrp: Pid, signo: u8) {
    signal_group(&mut TASKLIST.lock(), pgrp, signo);
}

/// [`signal_front_group`] for a caller that holds `TASKLIST`, for `tree`.
fn signal_group(tree: &mut ProcessTree<Arc<Task>>, pgrp: Pid, signo: u8) {
    if pgrp != 0 {
        // `-ESRCH`: the group has ended, and the terminal still names it.
        kill_pgrp_in(tree, pgrp, SigInfo { signo, code: SI_KERNEL, fields: SigFields::None });
    }
}

/// Runs `f` if the caller may use the terminal now (`__tty_check_change`,
/// `:33-67`): `sig` is `SIGTTIN` to read, and `SIGTTOU` to change it or to write.
/// It may if its group is in front, or if the terminal belongs to another
/// session or to none. If its group is behind, `klib::drivers::tty::jobctrl`
/// knows the answer: `f` runs all the same, or the call gives `-EIO`, or the
/// whole group gets `sig`, which stops it, and the call starts again afterwards
/// (`-ERESTARTSYS`).
///
/// `TASKLIST` and `TTY` are held from the check to the end of `f`. A `setpgid`
/// or `setsid` needs the first one, and `tcsetpgrp` both. So none of them can
/// come between the check and what `f` does. Linux has this gap.
///
/// `f` copies nothing from or to user memory, does not sleep and wakes nobody.
pub fn with_front<R>(
    sig: u8,
    f: impl FnOnce(&ProcessTree<Arc<Task>>, &mut Tty) -> Result<R, i64>,
) -> Result<R, i64> {
    let me = current();
    let mut tree = TASKLIST.lock();
    let pgid = tree.pgid(me.pid).unwrap_or(0);
    let sid = tree.sid(me.pid).unwrap_or(0);
    let unwanted = {
        let mut signal = me.signal.lock();
        signal.blocked().has(sig) || signal.action(sig, None).is_ok_and(|a| a.handler == SIG_IGN)
    };
    let answer = with_tty(|tty| {
        let behind = tty.session == Some(sid) && tty.pgrp != pgid;
        let access =
            if behind { background_access(sig, unwanted, tree.is_orphaned(pgid)) } else { Access::Allowed };
        if access != Access::Allowed {
            return Err(access);
        }
        if cfg!(feature = "test-tty-race") && sig == SIGTTIN {
            wait_in_the_gap();
        }
        Ok(f(&tree, tty))
    })?;
    match answer {
        Ok(result) => result,
        Err(Access::Signal) => {
            // The terminal is free again, but the group is still the one that
            // was behind.
            signal_group(&mut tree, pgid, sig);
            Err(-ERESTARTSYS)
        }
        Err(_) => Err(-EIO),
    }
}

/// For the scenario `tty-race`: a long time between the check and what follows.
/// So a change of the front group falls into it, if there is a gap.
fn wait_in_the_gap() {
    Deadline::after_ms(GAP_MS).wait_until(|| false);
}

/// `/dev/tty` can be opened only by a program whose session owns the terminal;
/// else `-ENXIO` (`tty_open_current_tty`, `tty_io.c:1842`).
pub fn check_own_terminal() -> Result<(), i64> {
    let me = current().pid;
    let owns = with_tree_and_tty(|tree, tty| tty.session.is_some() && tty.session == tree.sid(me))?;
    if owns { Ok(()) } else { Err(-ENXIO) }
}

/// `TIOCSCTTY` (`tiocsctty`, `:365-412`): the terminal becomes the controlling
/// terminal of the caller's session, with the caller's group in front. Only a
/// session leader may ask, with a `file` that it can read. Nobody can take the
/// terminal from another session, whatever the argument is (M6 plan,
/// Decision 21).
pub fn tiocsctty(file: &File) -> Result<i64, i64> {
    let me = current().pid;
    with_tree_and_tty(|tree, tty| {
        if tree.sid(me) != Some(me) {
            return Err(-EPERM);
        }
        if tty.session == Some(me) {
            return Ok(0);
        }
        if tty.session.is_some() || !file.readable() {
            return Err(-EPERM);
        }
        (tty.session, tty.pgrp) = (Some(me), tree.pgid(me).unwrap_or(0));
        Ok(0)
    })?
}

/// `TIOCGPGRP` (`tiocgpgrp`, `:466-481`): writes the group in front to `p`.
/// `-ENOTTY` unless this is the caller's controlling terminal.
pub fn tiocgpgrp(p: UserPtr) -> Result<i64, i64> {
    let me = current().pid;
    let front = with_tree_and_tty(|tree, tty| {
        let owns = tty.session.is_some() && tty.session == tree.sid(me);
        owns.then_some(tty.pgrp)
    })?;
    let pgrp = front.ok_or(-ENOTTY)?;
    put_user_i32(p, pgrp as i32).map_err(|_| -EFAULT)?;
    Ok(0)
}

/// `TIOCSPGRP` (`tiocspgrp`, `:493-526`): puts the group whose number is at `p`
/// in front. It must be in the caller's session, which must own the terminal.
/// As in Linux, the number may also be a process that has made no group yet. It
/// is copied in before the check of [`with_front`], which Linux makes first.
pub fn tiocspgrp(p: UserPtr) -> Result<i64, i64> {
    let mut bytes = [0; 4];
    copy_from_user(&mut bytes, p).map_err(|_| -EFAULT)?;
    let me = current().pid;
    let changed = with_front(SIGTTOU, |tree, tty| {
        let pgrp = Pid::try_from(i32::from_le_bytes(bytes)).map_err(|_| -EINVAL)?;
        let sid = tree.sid(me).unwrap_or(0);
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
    });
    changed.map_err(|e| if e == -EIO { -ENOTTY } else { e })
}

/// Process `sid` ends. If it leads the session that owns the terminal, the
/// terminal is free again, and the group in front gets `SIGHUP` and `SIGCONT`
/// (`disassociate_ctty`, `:265-333`). The caller holds no lock.
pub fn disassociate_ctty(sid: Pid) {
    let mut tree = TASKLIST.lock();
    let front = with_tty(|tty| {
        if tty.session != Some(sid) {
            return 0;
        }
        tty.session = None;
        core::mem::take(&mut tty.pgrp)
    });
    let front = front.unwrap_or(0);
    signal_group(&mut tree, front, SIGHUP);
    signal_group(&mut tree, front, SIGCONT);
}
