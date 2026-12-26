// SPDX-License-Identifier: GPL-2.0-only
//! Signals: sending them, and acting on them on the way back to user mode.
//! The rules are in `klib::signal`; here are the locks, the wake-ups and
//! the user copies. Linux counterpart: `kernel/signal.c`,
//! `arch_do_signal_or_restart` (`arch/arm64/kernel/signal.c:1632-1701`), and
//! `arm64_force_sig_fault` with `arm64_show_signal`
//! (`arch/arm64/kernel/traps.c:237-269`).

use crate::kernel::exit::do_exit;
use crate::kernel::pid::TASKLIST;
use crate::kernel::sched::core::{current, wake_up_process};
use crate::kernel::task::{Pid, Task};
use crate::mm::memory::fault_was_oom;
use crate::mm::mmap::current_mm;
use crate::{pr_err, pr_info};
use alloc::sync::Arc;
use foundation::task::{interrupted_syscall, set_user_regs, user_regs};
use foundation::uaccess::{UserPtr, copy_from_user, copy_to_user, get_user_u64};
use foundation::user::UserFault;
use klib::process::{INIT_PID, signal_status};
use klib::signal::{Forced, Restart, SigAction, SigFields, SigInfo, SigSet, Taken, restart};
use klib::uapi::errno::{EFAULT, EINTR, EINVAL, ESRCH};
use klib::uapi::signal::{
    BUS_ADRALN, ILL_ILLOPC, NSIG, SEGV_ACCERR, SEGV_MAPERR, SI_KERNEL, SI_TKILL, SI_USER, SIG_DFL, SIG_IGN, SIGBUS,
    SIGILL, SIGKILL, SIGSEGV, SIGTRAP, TRAP_BRKPT,
};

/// The size of a signal set, which every `rt_` call must give.
const SIGSET_SIZE: u64 = 8;
/// The size of the `svc` instruction, to run it again.
const SVC_SIZE: u64 = 4;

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

/// Sends `info` to `t`, and wakes it if it sleeps and does not block the
/// signal (`send_signal_locked` → `complete_signal`,
/// `kernel/signal.c:1206`, `:969`). A task without user memory, a kernel thread
/// or one that has ended, never gets a signal (M6 plan, Decision 13). The
/// caller may hold `TASKLIST`, but no lock that comes later.
pub fn send_signal(t: &Arc<Task>, info: SigInfo) {
    if t.mm.lock().is_none() {
        return;
    }
    let wake = t.signal.lock().send(info);
    if wake {
        wake_up_process(t);
    }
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
            pr_info!("{}[{}]: unhandled exception: {}", comm, pid, f);
            pr_info!("pc : {:016x}", f.pc);
            pr_info!("lr : {:016x}", f.lr);
            pr_info!("sp : {:016x}", f.sp);
            do_exit(signal_status(f.signal))
        }
    }
}

/// `si_code` for `f`.
fn fault_code(f: &UserFault) -> i32 {
    match f.signal {
        SIGSEGV => {
            // An area that does not allow the access, or no area at all.
            let covered = current_mm().is_some_and(|mm| mm.lock().find_vma(f.addr).is_some());
            if covered { SEGV_ACCERR } else { SEGV_MAPERR }
        }
        SIGBUS => BUS_ADRALN,
        SIGILL => ILL_ILLOPC,
        SIGTRAP => TRAP_BRKPT,
        _ => SI_KERNEL,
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
        // `rt_sigaction` accepts no handler yet.
        Taken::Handle(info, _) => panic!("do_signal: a handler for signal {}", info.signo),
        Taken::None => {
            finish_syscall(None);
            me.signal.lock().restore_mask();
        }
    }
}

/// If the running task leaves an interrupted system call, prepares its
/// registers: to run the same call again (`x0` as it was, and `pc` back on
/// the `svc`), or to return `-EINTR`. `handler_flags` are those of the
/// handler that starts now, if one does.
fn finish_syscall(handler_flags: Option<u64>) {
    let Some(orig_x0) = interrupted_syscall() else { return };
    let mut regs = user_regs();
    match restart(regs.regs[0] as i64, handler_flags) {
        Restart::No => return,
        Restart::Again => {
            regs.regs[0] = orig_x0;
            regs.pc = regs.pc.wrapping_sub(SVC_SIZE);
        }
        Restart::Interrupted => regs.regs[0] = -EINTR as u64,
    }
    set_user_regs(&regs);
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
    let tree = TASKLIST.lock();
    let Some(t) = tree.get(pid) else { return -ESRCH };
    if info.signo != 0 {
        send_signal(t, info);
    }
    0
}

/// `kill(pid, sig)` (`kill_something_info`, `kernel/signal.c:1615-1649`): one
/// process, or with -1 every process but PID 1 and the caller. There are no
/// process groups yet, so 0 and the other negative numbers find nobody. All
/// processes belong to user 0, so there is no permission to check.
pub fn sys_kill(pid: i32, sig: i32) -> i64 {
    let Some(sig) = kill_signal(sig) else { return -EINVAL };
    let info = kill_info(sig, SI_USER);
    if pid > 0 {
        return kill_one(pid as Pid, info);
    }
    if pid != -1 {
        return -ESRCH;
    }
    let me = current().pid;
    let tree = TASKLIST.lock();
    let mut found = false;
    for t in tree.iter().filter(|t| t.pid != INIT_PID && t.pid != me && t.mm.lock().is_some()) {
        found = true;
        if sig != 0 {
            send_signal(t, info);
        }
    }
    if found { 0 } else { -ESRCH }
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
    // No handler can run yet.
    if new.is_some_and(|new| !matches!(new.handler, SIG_DFL | SIG_IGN)) {
        return -EINVAL;
    }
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
