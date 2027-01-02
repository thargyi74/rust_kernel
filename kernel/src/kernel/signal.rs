// SPDX-License-Identifier: GPL-2.0-only
//! Signals: sending them, and acting on them on the way back to user mode.
//! The rules are in `klib::signal`; here are the locks, the wake-ups and
//! the user copies. Linux counterpart: `kernel/signal.c`,
//! `arch_do_signal_or_restart`, `setup_rt_frame` and `rt_sigreturn`
//! (`arch/arm64/kernel/signal.c:1132-1701`), and `arm64_force_sig_fault` with
//! `arm64_show_signal` (`arch/arm64/kernel/traps.c:237-269`).

use crate::kernel::exit::do_exit;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::{current, schedule, set_current_state, wake_up_process, wake_up_stopped};
use crate::kernel::sched::wait::sleep_interruptible;
use crate::kernel::task::{Pid, RestartBlock, Task, TaskState};
use crate::mm::memory::fault_was_oom;
use crate::mm::mmap::current_mm;
use crate::time::hrtimer::nanosleep_until;
use crate::{pr_err, pr_info};
use alloc::sync::Arc;
use alloc::vec::Vec;
use foundation::task::{UserRegs, fp_state, interrupted_syscall, set_fp_state, set_user_regs, user_regs};
use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user, get_user_u64};
use foundation::user::UserFault;
use klib::arch::native::signal::{FRAME_SIZE, SigContext, build_frame, frame_address, parse_frame};
use klib::arch::native::syscall::NR_RESTART_SYSCALL;
use klib::process::{INIT_PID, ProcessTree, Report, signal_status};
use klib::signal::{
    DefaultAction, ERESTARTNOHAND, Forced, Restart, SigAction, SigFields, SigInfo, SigSet, SignalState, Taken, Wake,
    default_action, restart,
};
use klib::uapi::errno::{EFAULT, EINTR, EINVAL, ESRCH};
use klib::uapi::signal::{
    BUS_ADRALN, CLD_CONTINUED, CLD_EXITED, CLD_KILLED, CLD_STOPPED, ILL_ILLOPC, NSIG, SA_NOCLDSTOP, SA_NOCLDWAIT,
    SA_SIGINFO, SEGV_ACCERR, SEGV_MAPERR, SI_KERNEL, SI_TKILL, SI_USER, SIG_IGN, SIGBUS, SIGCHLD, SIGCONT, SIGILL,
    SIGKILL, SIGPIPE, SIGSEGV, SIGTRAP, TRAP_BRKPT,
};

/// The size of a signal set, which every `rt_` call must give.
pub const SIGSET_SIZE: u64 = 8;
/// The size of the `svc` instruction, to run it again.
const SVC_SIZE: u64 = 4;
/// Where `ucontext` is in the signal frame (after `siginfo_t`).
const UCONTEXT: u64 = 128;

/// Whether a signal waits that the running task does not block (Linux
/// `signal_pending`).
pub fn signal_pending() -> bool {
    current().signal.lock().pending()
}

/// Whether a signal waits that will end the running task (Linux
/// `fatal_signal_pending`).
pub fn fatal_signal_pending() -> bool {
    current().signal.lock().fatal_pending()
}

/// Whether the running task leaves a system call whose result is a restart
/// code.
pub fn restart_pending() -> bool {
    interrupted_syscall().is_some() && restart(user_regs().regs[0] as i64, None) != Restart::No
}

/// Sends `info`, a `SIGCHLD` or `SIGPIPE`, to `t`, and wakes it if it sleeps
/// and does not block the signal (`send_signal_locked` → `complete_signal`,
/// `kernel/signal.c:1206`, `:969`). The caller may hold `TASKLIST`, but no lock
/// that comes later. All other signals go through [`send_in_tree`].
///
/// # Panics
///
/// If the signal stops a process, continues or kills it. That needs `TASKLIST`
/// (M7 leftovers plan, Decision 6).
fn send_signal(t: &Arc<Task>, info: SigInfo) {
    let sig = info.signo;
    let needs_tree = matches!(sig, SIGCONT | SIGKILL) || default_action(sig) == DefaultAction::Stop;
    assert!(!needs_tree, "send_signal: signal {sig} needs the lock of the process tree");
    if send_to_task(t, info, SignalState::send) != Wake::No {
        wake_up_process(t);
    }
}

/// `send` for the signals of `t`. A task without user memory, a kernel thread
/// or one that has ended, never gets a signal (M6 plan, Decision 13).
fn send_to_task(t: &Arc<Task>, info: SigInfo, send: fn(&mut SignalState, SigInfo) -> Wake) -> Wake {
    if t.mm.lock().is_none() {
        return Wake::No;
    }
    send(&mut t.signal.lock(), info)
}

/// Sends `info` to process `pid`, if there is one, and wakes it as the signal
/// asks. The caller holds `TASKLIST`, for `tree`. So a process that is about to
/// stop has either stopped by now, or sees a `SIGCONT` or `SIGKILL` first
/// ([`do_signal_stop`]).
///
/// `to_group`: the signal goes to a whole group, or to all processes, and the
/// caller keeps the lock for all of them together. Then a child that is being
/// made is either in the tree already, or gets the signal from its parent
/// (`add_to_tree` in `fork.rs`).
///
/// The sender of `SIGCONT` tells the parent, and not the process that goes on,
/// as in Linux (Decision 7): a parent that calls `wait4` right after `kill`
/// gets a definite answer.
pub fn send_in_tree(tree: &mut ProcessTree<Arc<Task>>, pid: Pid, info: SigInfo, to_group: bool) {
    // The tree keeps its own count for as long as the caller has the lock, so
    // the drop of this one frees nothing.
    let Some(t) = tree.get(pid).cloned() else { return };
    let send = if to_group { SignalState::send_to_group } else { SignalState::send };
    match send_to_task(&t, info, send) {
        Wake::No => {}
        Wake::Sleeper => {
            wake_up_process(&t);
        }
        Wake::Killed => {
            tree.set_report(pid, None);
            wake_up_stopped(&t);
        }
        Wake::Continued => {
            tree.set_report(pid, Some(Report::Continued));
            wake_up_stopped(&t);
            notify_parent_stop(tree, pid, Report::Continued);
        }
    }
}

/// Sends `SIGPIPE` to `me`, the running task, which wrote to a pipe that has
/// no reader (`send_sig(SIGPIPE, current, 0)`, `fs/pipe.c:536-539`,
/// `:576-582`). The caller holds no lock.
pub fn send_sigpipe(me: &Arc<Task>) {
    send_signal(me, SigInfo { signo: SIGPIPE, code: SI_USER, fields: SigFields::Kill { pid: me.pid, uid: 0 } });
}

/// Tells `parent` with `SIGCHLD` that its child `pid` has ended with wait
/// status `status` (`do_notify_parent`, `kernel/signal.c:2241-2341`). Returns
/// whether the parent does not want to wait for the child, because it
/// ignores `SIGCHLD` or has set `SA_NOCLDWAIT`: then the caller must remove
/// the child from the tree. The caller holds `TASKLIST`, and wakes the
/// parent in any case.
pub fn do_notify_parent(parent: &Arc<Task>, pid: Pid, status: u32) -> bool {
    let killed_by = status & 0x7f;
    let (code, detail) = if killed_by == 0 { (CLD_EXITED, (status >> 8) & 0xff) } else { (CLD_KILLED, killed_by) };
    // Only looks: with no new action, and a good number, it cannot fail.
    let act = parent.signal.lock().action(SIGCHLD, None).unwrap_or(SigAction::DEFAULT);
    // An ignored signal is dropped here.
    let fields = SigFields::Chld { pid, uid: 0, status: detail as i32 };
    send_signal(parent, SigInfo { signo: SIGCHLD, code, fields });
    act.handler == SIG_IGN || act.flags & SA_NOCLDWAIT != 0
}

/// Tells the parent of `pid` that its child stopped or goes on
/// (`do_notify_parent_cldstop`, `kernel/signal.c:2356-2415`): with `SIGCHLD`,
/// unless it ignores that or has set `SA_NOCLDSTOP`. It is woken in any case,
/// because it may wait in `wait4`. The caller holds `TASKLIST`, for `tree`.
fn notify_parent_stop(tree: &ProcessTree<Arc<Task>>, pid: Pid, report: Report) {
    let Some(parent) = tree.parent(pid).and_then(|parent| tree.get(parent)) else { return };
    let (code, status) = match report {
        Report::Stopped(sig) => (CLD_STOPPED, sig),
        Report::Continued => (CLD_CONTINUED, SIGCONT),
    };
    // As in `do_notify_parent`, this only looks.
    let act = parent.signal.lock().action(SIGCHLD, None).unwrap_or(SigAction::DEFAULT);
    if act.handler != SIG_IGN && act.flags & SA_NOCLDSTOP == 0 {
        let fields = SigFields::Chld { pid, uid: 0, status: i32::from(status) };
        send_signal(parent, SigInfo { signo: SIGCHLD, code, fields });
    }
    wake_up_process(parent);
}

/// Stops `me`, the running task, if its next signal still says so
/// (`do_signal_stop`, `kernel/signal.c:2627-2745`). Returns when a `SIGCONT` or
/// `SIGKILL` has come, or at once if the process does not stop.
///
/// Linux looks at the process group without the signal lock, and must then
/// notice a `SIGCONT` that came in between (`:3041-3073`). Here every `SIGCONT`
/// needs `TASKLIST`, which is held from the decision until the state is
/// `Stopped`. So it comes before both, and takes the stop signal away, or after
/// them, and finds a stopped process.
fn do_signal_stop(me: &Arc<Task>) {
    let mut tree = TASKLIST.lock();
    let orphaned = tree.pgid(me.pid).is_none_or(|pgid| tree.is_orphaned(pgid));
    let taken = me.signal.lock().take_stop(orphaned);
    let Some(sig) = taken else { return };
    let report = Report::Stopped(sig);
    tree.set_report(me.pid, Some(report));
    notify_parent_stop(&tree, me.pid, report);
    // The signal lock is free: this takes the run queue's lock, before it
    // stores the state. So no older wake-up can overwrite it, as in `do_exit`.
    set_current_state(TaskState::Stopped);
    drop(tree);
    schedule();
}

/// The signal for a fault of the running program
/// (`arm64_force_sig_fault`). Returns if the program has a handler for it,
/// which then starts on the way back to user mode. Otherwise it reports `f`
/// as `arm64_show_signal` does (with `__show_regs` cut down to pc, lr and
/// sp) and ends the process, PID 1 too. Linux prints the report only with
/// `debug.exception-trace=1` (`traps.c:150`); we always do (M3 study note).
///
/// If the program did nothing wrong but there was no page left for it, it is
/// killed by `SIGKILL`, with the kind of line that Linux's
/// `__oom_kill_process` prints (`mm/oom_kill.c:945`).
pub fn force_sig_fault(f: UserFault) {
    let me = current();
    let (comm, pid) = (me.comm(), me.pid);
    if fault_was_oom(&f) {
        drop(me);
        pr_err!("Out of memory: Killed process {} ({})", pid, comm);
        do_exit(signal_status(SIGKILL));
    }
    let info = SigInfo { signo: f.signal, code: fault_code(&f), fields: SigFields::Fault { addr: f.addr } };
    let forced = me.signal.lock().force(info);
    // `do_exit` never returns, so nothing may be left on this stack.
    drop(me);
    match forced {
        Forced::Queued => {}
        Forced::Fatal => {
            // One print, so that no other CPU's line gets into the report.
            pr_info!(
                "{}[{}]: unhandled exception: {}\npc : {:016x}\nlr : {:016x}\nsp : {:016x}",
                comm, pid, f, f.pc, f.lr, f.sp
            );
            do_exit(signal_status(f.signal))
        }
    }
}

/// `si_code` for `f`.
fn fault_code(f: &UserFault) -> i32 {
    match f.signal {
        SIGSEGV => segv_code(f.addr),
        SIGBUS => BUS_ADRALN,
        SIGILL => ILL_ILLOPC,
        SIGTRAP => TRAP_BRKPT,
        _ => SI_KERNEL,
    }
}

/// `si_code` for a bad access to `addr`: an area is there but does not allow
/// it, or there is none.
fn segv_code(addr: u64) -> i32 {
    let covered = current_mm().is_some_and(|mm| mm.lock().find_vma(addr).is_some());
    if covered { SEGV_ACCERR } else { SEGV_MAPERR }
}

/// Sends the running task a `SIGSEGV` that it cannot block or ignore. Without
/// a handler for it, or if `last`, the process ends here.
fn force_sigsegv(code: i32, fields: SigFields, last: bool) {
    let info = SigInfo { signo: SIGSEGV, code, fields };
    let fatal = last || current().signal.lock().force(info) == Forced::Fatal;
    if fatal {
        do_exit(signal_status(SIGSEGV));
    }
}

/// Acts on the next waiting signal of the running task, or finishes an
/// interrupted system call (`arch_do_signal_or_restart`). Called only by
/// the exit loop, with IRQs on and no lock held; the loop calls again until
/// nothing waits.
pub fn do_signal() {
    let me = current();
    let taken = me.signal.lock().take();
    match taken {
        Taken::Kill(info) => {
            drop(me);
            do_exit(signal_status(info.signo));
        }
        // Afterwards the exit loop looks again: at the signals, and at a call
        // that the stop has interrupted.
        Taken::Stop => do_signal_stop(&me),
        Taken::Handle(info, act) => {
            let started = handle_signal(&me, &info, &act);
            drop(me);
            if !started {
                // No room for the frame. If that was `SIGSEGV`'s own, there is
                // no way left to tell the program (`force_sigsegv`,
                // `kernel/signal.c:1720-1727`).
                force_sigsegv(SI_KERNEL, SigFields::None, info.signo == SIGSEGV);
            }
        }
        Taken::None => {
            let mut regs = user_regs();
            if finish_syscall(&mut regs, None) {
                set_user_regs(&regs);
            }
            me.signal.lock().restore_mask();
        }
    }
}

/// If the running task leaves an interrupted system call, changes its
/// registers `regs`: to run the same call again (`x0` as it was, and `pc`
/// back on the `svc`), to run `restart_syscall` in its place (with its number
/// in `x8`, `setup_restart_syscall`), or to return `-EINTR`. `handler_flags`
/// are those of the handler that starts now, if one does. Returns whether it
/// changed anything.
fn finish_syscall(regs: &mut UserRegs, handler_flags: Option<u64>) -> bool {
    let Some(orig_x0) = interrupted_syscall() else { return false };
    match restart(regs.regs[0] as i64, handler_flags) {
        Restart::No => return false,
        Restart::Again => {
            regs.regs[0] = orig_x0;
            regs.pc = regs.pc.wrapping_sub(SVC_SIZE);
        }
        Restart::Stored => {
            regs.regs[0] = orig_x0;
            regs.regs[8] = NR_RESTART_SYSCALL;
            regs.pc = regs.pc.wrapping_sub(SVC_SIZE);
        }
        Restart::Interrupted => regs.regs[0] = -EINTR as u64,
    }
    true
}

/// Makes `me`, the running task, start the handler `act` of signal `info`
/// when it returns to user mode (`handle_signal` and `setup_rt_frame`,
/// `arch/arm64/kernel/signal.c:1481-1621`): its state goes into a frame on
/// its own stack, and the handler returns to `act.restorer`, which calls
/// `rt_sigreturn`. `false` if the frame cannot be written; then the
/// registers are as before.
fn handle_signal(me: &Task, info: &SigInfo, act: &SigAction) -> bool {
    let mut regs = user_regs();
    finish_syscall(&mut regs, Some(act.flags));
    let mask = me.signal.lock().mask_to_save();
    let fault_address = match info.fields {
        SigFields::Fault { addr } => addr,
        _ => 0,
    };
    let context = SigContext {
        regs: regs.regs,
        sp: regs.sp,
        pc: regs.pc,
        pstate: regs.pstate,
        fault_address,
        mask,
        fp: fp_state(),
    };
    let Some(frame) = frame_address(regs.sp) else { return false };
    let record = frame + FRAME_SIZE as u64;
    if !write_frame(frame, record, info, &context) {
        return false;
    }
    let with_info = act.flags & SA_SIGINFO != 0;
    regs.regs[0] = u64::from(info.signo);
    regs.regs[1] = if with_info { frame } else { 0 };
    regs.regs[2] = if with_info { frame + UCONTEXT } else { 0 };
    regs.regs[29] = record;
    regs.regs[30] = act.restorer;
    regs.sp = frame;
    regs.pc = act.handler;
    set_user_regs(&regs);
    me.signal.lock().delivered(info.signo, act);
    true
}

/// Writes the frame to `frame`, and the old `x29` and `x30` to `record`.
/// `false` if that is no writable user memory. The check is the user copy's
/// own; no lock is held.
fn write_frame(frame: u64, record: u64, info: &SigInfo, context: &SigContext) -> bool {
    let mut bytes = [0; FRAME_SIZE];
    build_frame(&mut bytes, info, context);
    let mut link = [0; 16];
    link[..8].copy_from_slice(&context.regs[29].to_le_bytes());
    link[8..].copy_from_slice(&context.regs[30].to_le_bytes());
    copy_to_user(UserPtr(frame), &bytes).is_ok() && copy_to_user(UserPtr(record), &link).is_ok()
}

/// `restart_syscall()` (`kernel/signal.c:3245-3254`): goes on with the call that
/// a signal has interrupted. Only the kernel calls it, through
/// [`finish_syscall`]; a program that does gets `-EINTR`, because nothing is
/// stored.
pub fn sys_restart_syscall() -> i64 {
    let block = core::mem::replace(&mut *current().restart.lock(), RestartBlock::Nothing);
    match block {
        RestartBlock::Nothing => -EINTR,
        RestartBlock::Nanosleep { until, rmtp } => match nanosleep_until(until, rmtp) {
            Ok(()) => 0,
            Err(e) => e,
        },
    }
}

/// `rt_sigsuspend(set, size)` (`kernel/signal.c:4902-4933`): blocks only
/// `set` and sleeps until a signal comes. The old mask is back when the call
/// returns: a handler's frame keeps it, or `do_signal` restores it. The call
/// gives `-EINTR` after a handler, and goes on sleeping if none ran.
pub fn sys_rt_sigsuspend(set: u64, size: u64) -> i64 {
    if size != SIGSET_SIZE {
        return -EINVAL;
    }
    let Ok(set) = get_user_u64(UserPtr(set)) else { return -EFAULT };
    current().signal.lock().suspend(SigSet(set));
    loop {
        // Before the check, so that a signal after it still wakes us.
        set_current_state(TaskState::Interruptible);
        if sleep_interruptible().is_err() {
            return -ERESTARTNOHAND;
        }
    }
}

/// `rt_sigreturn()` (`arch/arm64/kernel/signal.c:1132-1169`): the program goes
/// on where a signal interrupted it, with the state from the frame at its
/// stack pointer. The program can write anything there, so the whole frame
/// is copied in and checked before anything changes, and `set_user_regs`
/// keeps the program at EL0 whatever the frame says. A bad frame gives
/// `SIGSEGV`. Returns the restored `x0`, which the system-call path writes
/// back.
pub fn sys_rt_sigreturn() -> i64 {
    let now = user_regs();
    let Some(context) = read_frame(now.sp) else {
        let (comm, pid) = {
            let me = current();
            (me.comm(), me.pid)
        };
        pr_info!("{}[{}]: bad frame in rt_sigreturn: pc={:016x} sp={:016x}", comm, pid, now.pc, now.sp);
        force_sigsegv(segv_code(now.sp), SigFields::Fault { addr: now.sp }, false);
        return 0;
    };
    set_fp_state(&context.fp);
    current().signal.lock().set_blocked(context.mask);
    // The handler has ended the call that stored it (`signal.c:1139`).
    *current().restart.lock() = RestartBlock::Nothing;
    set_user_regs(&UserRegs { regs: context.regs, sp: context.sp, pc: context.pc, pstate: context.pstate });
    context.regs[0] as i64
}

/// The checked frame at `sp`; `None` if there is no good one.
fn read_frame(sp: u64) -> Option<SigContext> {
    if !sp.is_multiple_of(16) {
        return None;
    }
    let mut bytes = [0; FRAME_SIZE];
    copy_from_user(&mut bytes, UserPtr(sp)).ok()?;
    parse_frame(&bytes).ok()
}

/// `sig` as a signal number for `kill`: 0 only checks the target. The check
/// comes before the cast, which would make 265 a `SIGKILL`.
fn kill_signal(sig: i32) -> Option<u8> {
    u8::try_from(sig).ok().filter(|&sig| usize::from(sig) <= NSIG)
}

/// What `kill` and `tkill` send.
fn kill_info(sig: u8, code: i32) -> SigInfo {
    SigInfo { signo: sig, code, fields: SigFields::Kill { pid: current().pid, uid: 0 } }
}

/// Sends `info` to process `pid`; signal 0 only looks for it. A zombie is
/// still found, as in Linux.
fn kill_one(pid: Pid, info: SigInfo) -> i64 {
    let mut tree = TASKLIST.lock();
    if tree.get(pid).is_none() {
        return -ESRCH;
    }
    if info.signo != 0 {
        send_in_tree(&mut tree, pid, info, false);
    }
    0
}

/// Sends `info` to every process in group `pgrp` (`__kill_pgrp_info`,
/// `kernel/signal.c:1472-1488`); signal 0 only looks for one. `-ESRCH` if there
/// is no such group. A zombie counts, but gets nothing.
pub fn kill_pgrp(pgrp: Pid, info: SigInfo) -> i64 {
    kill_pgrp_in(&mut TASKLIST.lock(), pgrp, info)
}

/// [`kill_pgrp`] for a caller that holds `TASKLIST`, for `tree`.
pub fn kill_pgrp_in(tree: &mut ProcessTree<Arc<Task>>, pgrp: Pid, info: SigInfo) -> i64 {
    let members = tree.group(pgrp).map(|(pid, _)| pid).collect();
    kill_all_in(tree, members, info)
}

/// Sends `info` to each of `pids`; signal 0 sends nothing. `-ESRCH` if there
/// are none.
fn kill_all_in(tree: &mut ProcessTree<Arc<Task>>, pids: Vec<Pid>, info: SigInfo) -> i64 {
    if info.signo != 0 {
        for &pid in &pids {
            send_in_tree(tree, pid, info, true);
        }
    }
    if pids.is_empty() { -ESRCH } else { 0 }
}

/// `kill(pid, sig)` (`kill_something_info`, `kernel/signal.c:1615-1649`): one
/// process; with 0 the caller's process group; with -1 every process but
/// PID 1 and the caller; with another negative number the group that it
/// names. All processes belong to user 0, so there is no permission to check.
pub fn sys_kill(pid: i32, sig: i32) -> i64 {
    let Some(sig) = kill_signal(sig) else { return -EINVAL };
    let info = kill_info(sig, SI_USER);
    if pid > 0 {
        return kill_one(pid as Pid, info);
    }
    let me = current().pid;
    if pid != -1 {
        let group = if pid == 0 { TASKLIST.lock().pgid(me) } else { Some(pid.unsigned_abs()) };
        return group.map_or(-ESRCH, |group| kill_pgrp(group, info));
    }
    let mut tree = TASKLIST.lock();
    let others = tree.iter().filter(|t| t.pid != INIT_PID && t.pid != me && t.mm.lock().is_some());
    let others = others.map(|t| t.pid).collect();
    kill_all_in(&mut tree, others, info)
}

/// `tkill(pid, sig)` (`kernel/signal.c:4258-4265`): a process has one thread,
/// so its PID is the thread's too.
pub fn sys_tkill(pid: i32, sig: i32) -> i64 {
    let (Some(sig), true) = (kill_signal(sig), pid > 0) else { return -EINVAL };
    kill_one(pid as Pid, kill_info(sig, SI_TKILL))
}

/// `rt_sigaction(sig, act, oact, size)` (`kernel/signal.c:4698-4720`): stores
/// the new action, if `act` is not NULL, and writes the old one to `oact`,
/// if that is not NULL.
pub fn sys_rt_sigaction(sig: i32, act: u64, oact: u64, size: u64) -> i64 {
    if size != SIGSET_SIZE {
        return -EINVAL;
    }
    let mut bytes = [0; 32];
    let new = if act == 0 {
        None
    } else {
        if copy_from_user(&mut bytes, UserPtr(act)).is_err() {
            return -EFAULT;
        }
        Some(SigAction::from_bytes(&bytes))
    };
    let Ok(sig) = u8::try_from(sig) else { return -EINVAL };
    let old = match current().signal.lock().action(sig, new) {
        Ok(old) => old,
        Err(e) => return e,
    };
    if oact != 0 && copy_to_user(UserPtr(oact), &old.to_bytes()).is_err() {
        return -EFAULT;
    }
    0
}

/// `rt_sigprocmask(how, nset, oset, size)` (`kernel/signal.c:3388-3416`):
/// changes the mask, if `nset` is not NULL, and writes the old one to
/// `oset`, if that is not NULL. A signal that this unblocks is taken before
/// the call returns to the program.
pub fn sys_rt_sigprocmask(how: i32, nset: u64, oset: u64, size: u64) -> i64 {
    if size != SIGSET_SIZE {
        return -EINVAL;
    }
    let me = current();
    let old = me.signal.lock().blocked();
    if nset != 0 {
        let Ok(set) = get_user_u64(UserPtr(nset)) else { return -EFAULT };
        if let Err(e) = me.signal.lock().change_mask(how, SigSet(set)) {
            return e;
        }
    }
    if oset != 0 && copy_to_user(UserPtr(oset), &old.0.to_le_bytes()).is_err() {
        return -EFAULT;
    }
    0
}
