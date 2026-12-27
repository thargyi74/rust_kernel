// SPDX-License-Identifier: GPL-2.0-only
//! The signal state of one process: which signals are blocked, what each
//! one does, which are waiting, and what a system call that a signal
//! interrupted does next. Only decisions, no locks and no wake-ups. Linux
//! counterpart: `kernel/signal.c`, and the restart rule of
//! `arch_do_signal_or_restart` in `arch/arm64/kernel/signal.c`.
//!
//! One process is one thread here, so there is one pending set, with one
//! `SigInfo` per signal. Real-time signals are not queued.

use crate::uapi::errno::EINVAL;
use crate::uapi::signal::{
    NSIG, SA_NOCLDSTOP, SA_NOCLDWAIT, SA_NODEFER, SA_ONSTACK, SA_RESETHAND, SA_RESTART, SA_RESTORER, SA_SIGINFO,
    SI_USER, SIG_BLOCK, SIG_DFL, SIG_IGN, SIG_SETMASK, SIG_UNBLOCK, SIGBUS, SIGCHLD, SIGCONT, SIGFPE, SIGILL, SIGKILL,
    SIGSEGV, SIGSTOP, SIGSYS, SIGTRAP, SIGTSTP, SIGTTIN, SIGTTOU, SIGURG, SIGWINCH,
};

// What a sleeping system call returns when a signal wakes it
// (`include/linux/errno.h:14-16`). A program must never see one.
/// Run the call again, unless a handler without `SA_RESTART` runs.
pub const ERESTARTSYS: i64 = 512;
/// Always run the call again.
pub const ERESTARTNOINTR: i64 = 513;
/// Run the call again only if no handler runs.
pub const ERESTARTNOHAND: i64 = 514;

/// A set of signals: signal `n` is bit `n - 1` (Linux `sigset_t`). A number
/// outside `1..=64` is in no set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SigSet(pub u64);

impl SigSet {
    pub const EMPTY: SigSet = SigSet(0);
    pub const ALL: SigSet = SigSet(u64::MAX);
    /// The two that no program can block, catch or ignore
    /// (`SIG_KERNEL_ONLY_MASK`, `include/linux/signal.h:419`).
    pub const KERNEL_ONLY: SigSet = SigSet::of(SIGKILL).union(SigSet::of(SIGSTOP));
    /// The ones a fault sends. They are taken first (`SYNCHRONOUS_MASK`,
    /// `kernel/signal.c:181-183`).
    const SYNCHRONOUS: SigSet = SigSet::of(SIGSEGV)
        .union(SigSet::of(SIGBUS))
        .union(SigSet::of(SIGILL))
        .union(SigSet::of(SIGTRAP))
        .union(SigSet::of(SIGFPE))
        .union(SigSet::of(SIGSYS));

    pub const fn of(sig: u8) -> SigSet {
        if sig >= 1 && sig as usize <= NSIG { SigSet(1 << (sig - 1)) } else { SigSet::EMPTY }
    }

    pub const fn has(self, sig: u8) -> bool {
        self.0 & SigSet::of(sig).0 != 0
    }

    pub fn add(&mut self, sig: u8) {
        *self = self.union(SigSet::of(sig));
    }

    pub fn del(&mut self, sig: u8) {
        *self = self.minus(SigSet::of(sig));
    }

    pub const fn union(self, other: SigSet) -> SigSet {
        SigSet(self.0 | other.0)
    }

    pub const fn minus(self, other: SigSet) -> SigSet {
        SigSet(self.0 & !other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The lowest signal in the set.
    fn first(self) -> Option<u8> {
        (!self.is_empty()).then(|| self.0.trailing_zeros() as u8 + 1)
    }
}

/// What a program wants for one signal (Linux `struct sigaction`, 32 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SigAction {
    /// An address, or `SIG_DFL` or `SIG_IGN`.
    pub handler: u64,
    pub flags: u64,
    /// The function a handler returns to: it calls `rt_sigreturn`.
    pub restorer: u64,
    /// Blocked too while the handler runs.
    pub mask: SigSet,
}

/// The `sa_flags` we know (`UAPI_SA_FLAGS`, `include/linux/signal_types.h:84-86`,
/// without `SA_EXPOSE_TAGBITS`).
const KNOWN_FLAGS: u64 =
    SA_NOCLDSTOP | SA_NOCLDWAIT | SA_SIGINFO | SA_ONSTACK | SA_RESTART | SA_NODEFER | SA_RESETHAND | SA_RESTORER;

impl SigAction {
    pub const DEFAULT: SigAction = SigAction { handler: SIG_DFL, flags: 0, restorer: 0, mask: SigSet::EMPTY };

    pub fn from_bytes(b: &[u8; 32]) -> SigAction {
        let (words, _) = b.as_chunks::<8>();
        let [handler, flags, restorer, mask] = [0, 1, 2, 3].map(|i| u64::from_le_bytes(words[i]));
        SigAction { handler, flags, restorer, mask: SigSet(mask) }
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        let mut b = [0; 32];
        let (words, _) = b.as_chunks_mut::<8>();
        for (word, v) in words.iter_mut().zip([self.handler, self.flags, self.restorer, self.mask.0]) {
            *word = v.to_le_bytes();
        }
        b
    }

    /// Whether this action does nothing with `sig`. A default "stop" does
    /// nothing either (M6 plan, Decision 8).
    fn ignores(&self, sig: u8) -> bool {
        match self.handler {
            SIG_IGN => true,
            SIG_DFL => default_action(sig) != DefaultAction::Terminate,
            _ => false,
        }
    }
}

/// The part of `siginfo_t` that depends on where the signal came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigFields {
    None,
    /// Sent by `kill` or `tkill`.
    Kill { pid: u32, uid: u32 },
    /// A fault at `addr`.
    Fault { addr: u64 },
    /// `SIGCHLD`: a child ended.
    Chld { pid: u32, uid: u32, status: i32 },
}

/// The details of one signal (Linux `kernel_siginfo_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SigInfo {
    pub signo: u8,
    pub code: i32,
    pub fields: SigFields,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultAction {
    Terminate,
    Ignore,
    Stop,
}

/// What `SIG_DFL` means for `sig` (`include/linux/signal.h:419-436`). We
/// write no core files, so those signals only terminate.
pub const fn default_action(sig: u8) -> DefaultAction {
    match sig {
        SIGCONT | SIGCHLD | SIGWINCH | SIGURG => DefaultAction::Ignore,
        SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU => DefaultAction::Stop,
        _ => DefaultAction::Terminate,
    }
}

/// What `SignalState::force` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    /// A handler will run.
    Queued,
    /// The process must die of this signal now.
    Fatal,
}

/// What `SignalState::take` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    None,
    Kill(SigInfo),
    Handle(SigInfo, SigAction),
}

/// The signal state of one process.
#[derive(Debug, Clone)]
pub struct SignalState {
    actions: [SigAction; NSIG],
    pending: SigSet,
    /// `infos[n - 1]` belongs to signal `n`, if it is pending.
    infos: [SigInfo; NSIG],
    /// Never holds a `KERNEL_ONLY` signal.
    blocked: SigSet,
    /// The mask to go back to after `suspend` (Linux `saved_sigmask` with
    /// `TIF_RESTORE_SIGMASK`).
    saved: Option<SigSet>,
    /// The blocked signals that the whole process group got since the last
    /// `fork` began (Linux `struct multiprocess_signals`).
    group: SigSet,
    /// PID 1: a signal with the default action does nothing
    /// (`SIGNAL_UNKILLABLE`).
    unkillable: bool,
}

impl SignalState {
    /// Every action default, nothing blocked, nothing pending.
    pub fn new(unkillable: bool) -> SignalState {
        SignalState {
            actions: [SigAction::DEFAULT; NSIG],
            pending: SigSet::EMPTY,
            infos: [SigInfo { signo: 0, code: SI_USER, fields: SigFields::None }; NSIG],
            blocked: SigSet::EMPTY,
            saved: None,
            group: SigSet::EMPTY,
            unkillable,
        }
    }

    /// The state of a new child: the same actions and mask, and nothing
    /// pending (`copy_sighand` and `copy_process`, `kernel/fork.c`).
    pub fn fork_copy(&self) -> SignalState {
        SignalState { actions: self.actions, blocked: self.blocked, ..SignalState::new(false) }
    }

    /// A `fork` begins: signals to the group before this are not for the child
    /// (`kernel/fork.c:2129-2136`).
    pub fn fork_starts(&mut self) {
        self.group = SigSet::EMPTY;
    }

    /// The signals to the group since [`fork_starts`](Self::fork_starts) that
    /// the process blocks. The child was not in the group yet, and must get them
    /// from its parent. One that is not blocked is [`pending`](Self::pending).
    pub fn missed_by_child(&self) -> SigSet {
        self.group
    }

    /// In a new child: makes the signals of `missed` pending. As in Linux
    /// (`kernel/fork.c:2539`), it does not learn who sent them.
    pub fn receive_missed(&mut self, mut missed: SigSet) {
        while let Some(signo) = missed.first() {
            self.queue(SigInfo { signo, code: SI_USER, fields: SigFields::Kill { pid: 0, uid: 0 } });
            missed.del(signo);
        }
    }

    /// `exec`: the handlers' code is gone, so they go back to default. What
    /// is ignored stays ignored; the mask and the pending signals stay
    /// (`flush_signal_handlers`, `kernel/signal.c:526-540`).
    pub fn exec(&mut self) {
        for act in &mut self.actions {
            let handler = if act.handler == SIG_IGN { SIG_IGN } else { SIG_DFL };
            *act = SigAction { handler, ..SigAction::DEFAULT };
        }
    }

    /// Whether `sig` would have no effect if it were taken now: ignored, or
    /// kept away from PID 1 (`sig_task_ignored`, `kernel/signal.c:84-104`).
    fn dropped(&self, sig: u8) -> bool {
        let act = &self.actions[sig as usize - 1];
        act.ignores(sig) || (self.unkillable && act.handler == SIG_DFL)
    }

    /// Send a signal (`prepare_signal` and `__send_signal_locked`,
    /// `kernel/signal.c:877-942`, `:1061-1180`). Returns whether the target
    /// must be woken. A blocked signal is always kept, because its action
    /// may change before it is unblocked. The caller has checked the number;
    /// one that is no signal does nothing.
    pub fn send(&mut self, info: SigInfo) -> bool {
        let sig = info.signo;
        if SigSet::of(sig).is_empty() {
            return false;
        }
        let blocked = self.blocked.has(sig);
        if !blocked && self.dropped(sig) {
            return false;
        }
        self.queue(info);
        !blocked
    }

    /// As [`send`](Self::send), for a signal to a whole process group or to all
    /// processes: a child that is being made right now must get it too
    /// (`__send_signal_locked`, `kernel/signal.c:1162-1175`).
    pub fn send_to_group(&mut self, info: SigInfo) -> bool {
        if self.blocked.has(info.signo) {
            self.group.add(info.signo);
        }
        self.send(info)
    }

    /// Make `info` pending. If its signal is pending already, the first
    /// details stay (`legacy_queue`, `kernel/signal.c:1041-1044`).
    fn queue(&mut self, info: SigInfo) {
        if !self.pending.has(info.signo) {
            self.pending.add(info.signo);
            self.infos[info.signo as usize - 1] = info;
        }
    }

    /// Send a signal that the process cannot escape, for a fault
    /// (`force_sig_info_to_task`, `kernel/signal.c:1328-1361`). Without an
    /// open handler the process must die, PID 1 too: running the faulting
    /// instruction again would only fault again.
    ///
    /// # Panics
    ///
    /// If `info.signo` is not a signal. It comes from the kernel only.
    pub fn force(&mut self, info: SigInfo) -> Forced {
        let sig = info.signo;
        let act = &mut self.actions[sig as usize - 1];
        if self.blocked.has(sig) || matches!(act.handler, SIG_DFL | SIG_IGN) {
            act.handler = SIG_DFL;
            self.blocked.del(sig);
            self.unkillable = false;
            return Forced::Fatal;
        }
        self.queue(info);
        Forced::Queued
    }

    /// Whether `take` has something to look at (Linux `signal_pending`).
    pub fn pending(&self) -> bool {
        !self.pending.minus(self.blocked).is_empty()
    }

    /// Whether a waiting signal will end the process (Linux
    /// `fatal_signal_pending`, which only looks for `SIGKILL`, because there
    /// `complete_signal` turns every deadly signal into one).
    pub fn fatal_pending(&self) -> bool {
        self.fatal().is_some()
    }

    /// The lowest waiting signal that will end the process.
    fn fatal(&self) -> Option<u8> {
        let mut open = self.pending.minus(self.blocked);
        while let Some(sig) = open.first() {
            if self.actions[sig as usize - 1].handler == SIG_DFL && !self.dropped(sig) {
                return Some(sig);
            }
            open.del(sig);
        }
        None
    }

    /// Take the next signal (`get_signal` and `next_signal`,
    /// `kernel/signal.c:2876-3123`, `:185-229`): one that ends the process
    /// first, then one that a fault sent, then the lowest number. The ones
    /// without effect are forgotten on the way.
    ///
    /// The deadly one must come first: a `vfork` parent stops waiting because
    /// of it (`fatal_pending`), and a handler that ran before it could block
    /// it. In Linux `complete_signal` makes it a `SIGKILL` for this
    /// (`:1006-1031`).
    pub fn take(&mut self) -> Taken {
        loop {
            let open = self.pending.minus(self.blocked);
            let synchronous = SigSet(open.0 & SigSet::SYNCHRONOUS.0);
            let Some(sig) = self.fatal().or(synchronous.first()).or(open.first()) else { return Taken::None };
            self.pending.del(sig);
            if self.dropped(sig) {
                continue;
            }
            let info = self.infos[sig as usize - 1];
            let act = &mut self.actions[sig as usize - 1];
            if act.handler == SIG_DFL {
                return Taken::Kill(info);
            }
            let old = *act;
            if old.flags & SA_RESETHAND != 0 {
                act.handler = SIG_DFL;
            }
            return Taken::Handle(info, old);
        }
    }

    /// The handler `act` of `sig` starts: block the signal itself and
    /// `act.mask` until it returns (`signal_delivered`,
    /// `kernel/signal.c:3135-3153`).
    pub fn delivered(&mut self, sig: u8, act: &SigAction) {
        let own = if act.flags & SA_NODEFER != 0 { SigSet::EMPTY } else { SigSet::of(sig) };
        self.set_blocked(self.blocked.union(act.mask).union(own));
    }

    /// `rt_sigaction`: the old action, after storing `new` if there is one
    /// (`do_sigaction`, `kernel/signal.c:4371-4438`). A handler must bring
    /// its own return function, because we have no vDSO.
    pub fn action(&mut self, sig: u8, new: Option<SigAction>) -> Result<SigAction, i64> {
        if SigSet::of(sig).is_empty() {
            return Err(-EINVAL);
        }
        let old = self.actions[sig as usize - 1];
        let Some(new) = new else { return Ok(old) };
        let has_handler = !matches!(new.handler, SIG_DFL | SIG_IGN);
        if SigSet::KERNEL_ONLY.has(sig) || (has_handler && new.flags & SA_RESTORER == 0) {
            return Err(-EINVAL);
        }
        if new.ignores(sig) {
            self.pending.del(sig);
        }
        self.actions[sig as usize - 1] =
            SigAction { flags: new.flags & KNOWN_FLAGS, mask: new.mask.minus(SigSet::KERNEL_ONLY), ..new };
        Ok(old)
    }

    pub fn blocked(&self) -> SigSet {
        self.blocked
    }

    /// Replace the mask (`set_current_blocked`, `kernel/signal.c:3275-3279`).
    pub fn set_blocked(&mut self, mask: SigSet) {
        self.blocked = mask.minus(SigSet::KERNEL_ONLY);
    }

    /// `rt_sigprocmask` (`sigprocmask`, `kernel/signal.c:3305-3330`).
    pub fn change_mask(&mut self, how: i32, set: SigSet) -> Result<(), i64> {
        self.set_blocked(match how {
            SIG_BLOCK => self.blocked.union(set),
            SIG_UNBLOCK => self.blocked.minus(set),
            SIG_SETMASK => set,
            _ => return Err(-EINVAL),
        });
        Ok(())
    }

    /// Use `mask` until a handler starts or `restore_mask` is called
    /// (`sigsuspend`, `kernel/signal.c:4902-4913`).
    pub fn suspend(&mut self, mask: SigSet) {
        self.saved = Some(self.blocked);
        self.set_blocked(mask);
    }

    /// The mask that goes into a signal frame: `rt_sigreturn` brings it
    /// back, so `restore_mask` has nothing to do any more
    /// (`sigmask_to_save`, `include/linux/sched/signal.h:557-563`).
    pub fn mask_to_save(&mut self) -> SigSet {
        self.saved.take().unwrap_or(self.blocked)
    }

    /// No handler ran: go back to the mask from before `suspend`
    /// (`restore_saved_sigmask`, `include/linux/sched/signal.h:541-545`).
    pub fn restore_mask(&mut self) {
        if let Some(old) = self.saved.take() {
            self.blocked = old;
        }
    }
}

/// What an interrupted system call does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// `ret` is a real result.
    No,
    /// Run the same call again.
    Again,
    /// Return `-EINTR`.
    Interrupted,
}

/// What to do with the result `ret` of a system call before the program
/// sees it. `handler_flags` are the `sa_flags` of the handler that runs
/// now, if one does (`arch/arm64/kernel/signal.c:1632-1701`).
pub fn restart(ret: i64, handler_flags: Option<u64>) -> Restart {
    let again = match ret.checked_neg() {
        Some(ERESTARTSYS) => handler_flags.is_none_or(|flags| flags & SA_RESTART != 0),
        Some(ERESTARTNOINTR) => true,
        Some(ERESTARTNOHAND) => handler_flags.is_none(),
        _ => return Restart::No,
    };
    if again { Restart::Again } else { Restart::Interrupted }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uapi::signal::*;

    /// A handler action at `0x1000`, as musl sets it.
    fn h(flags: u64) -> SigAction {
        SigAction { handler: 0x1000, flags: flags | SA_RESTORER, restorer: 0x2000, mask: SigSet::EMPTY }
    }

    const IGN: SigAction = SigAction { handler: SIG_IGN, ..SigAction::DEFAULT };

    fn from(sig: u8, pid: u32) -> SigInfo {
        SigInfo { signo: sig, code: SI_USER, fields: SigFields::Kill { pid, uid: 0 } }
    }

    fn fault(sig: u8) -> SigInfo {
        SigInfo { signo: sig, code: SEGV_MAPERR, fields: SigFields::Fault { addr: 0xdead } }
    }

    fn set(sigs: &[u8]) -> SigSet {
        sigs.iter().fold(SigSet::EMPTY, |s, &sig| s.union(SigSet::of(sig)))
    }

    #[test]
    fn sets_use_bit_sig_minus_one() {
        assert_eq!(SigSet::of(1).0, 1);
        assert_eq!(SigSet::of(64).0, 1 << 63);
        assert_eq!(SigSet::KERNEL_ONLY.0, (1 << 8) | (1 << 18));
        let mut s = SigSet::EMPTY;
        assert!(s.is_empty());
        s.add(SIGUSR1);
        s.add(64);
        assert!(s.has(SIGUSR1) && s.has(64) && !s.has(SIGUSR2) && !s.is_empty());
        s.del(SIGUSR1);
        assert_eq!(s, SigSet::of(64));
        assert_eq!(set(&[1, 2]).union(set(&[2, 3])), set(&[1, 2, 3]));
        assert_eq!(set(&[1, 2]).minus(set(&[2, 3])), set(&[1]));
        assert!((1..=64).all(|sig| SigSet::ALL.has(sig)));
    }

    /// A number that is no signal is in no set. It must not panic either:
    /// numbers come from programs.
    #[test]
    fn numbers_outside_1_to_64_are_in_no_set() {
        for sig in [0, 65, 255] {
            assert_eq!(SigSet::of(sig), SigSet::EMPTY);
            assert!(!SigSet::ALL.has(sig));
            let mut s = SignalState::new(false);
            assert!(!s.send(from(sig, 5)));
            assert!(!s.pending());
        }
    }

    #[test]
    fn default_actions_match_linux() {
        for sig in 1..=64 {
            let want = match sig {
                17 | 18 | 23 | 28 => DefaultAction::Ignore,
                19..=22 => DefaultAction::Stop,
                _ => DefaultAction::Terminate,
            };
            assert_eq!(default_action(sig), want, "signal {sig}");
        }
    }

    #[test]
    fn actions_are_32_bytes_in_linux_order() {
        let mut b = [0u8; 32];
        for (i, v) in [0x1000u64, SA_RESTART, 0x2000, 0x8000_0000_0000_0001].iter().enumerate() {
            b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let a = SigAction::from_bytes(&b);
        assert_eq!(a, SigAction { handler: 0x1000, flags: SA_RESTART, restorer: 0x2000, mask: set(&[1, 64]) });
        assert_eq!(a.to_bytes(), b);
        assert_eq!(SigAction::DEFAULT.to_bytes(), [0; 32]);
    }

    #[test]
    fn ignored_is_dropped_blocked_is_kept() {
        let mut s = SignalState::new(false);
        // Ignored by default: SIGCHLD. "Stop" does nothing either (Decision 8).
        for sig in [SIGCHLD, SIGCONT, SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU] {
            assert!(!s.send(from(sig, 5)), "signal {sig}");
            assert!(!s.pending());
            assert_eq!(s.take(), Taken::None);
        }
        // Blocked and ignored: kept, because the action may change.
        s.set_blocked(set(&[SIGUSR1]));
        s.action(SIGUSR1, Some(IGN)).unwrap();
        assert!(!s.send(from(SIGUSR1, 5)));
        assert!(!s.pending());
        s.action(SIGUSR1, Some(h(0))).unwrap();
        s.set_blocked(SigSet::EMPTY);
        assert!(s.pending());
        assert_eq!(s.take(), Taken::Handle(from(SIGUSR1, 5), h(0)));
        assert_eq!(s.take(), Taken::None);
        // Still ignored when it is unblocked: the deadly one comes first, and
        // then `take` skips and forgets it.
        s.set_blocked(set(&[SIGCHLD, SIGPWR]));
        assert!(!s.send(from(SIGCHLD, 5)));
        assert!(!s.send(from(SIGPWR, 5)));
        s.set_blocked(SigSet::EMPTY);
        assert_eq!(s.take(), Taken::Kill(from(SIGPWR, 5)));
        assert_eq!(s.take(), Taken::None);
        assert!(!s.pending());
    }

    #[test]
    fn a_second_send_keeps_the_first_info() {
        let mut s = SignalState::new(false);
        s.action(SIGUSR1, Some(h(0))).unwrap();
        assert!(s.send(from(SIGUSR1, 5)));
        s.send(from(SIGUSR1, 6));
        assert_eq!(s.take(), Taken::Handle(from(SIGUSR1, 5), h(0)));
        assert_eq!(s.take(), Taken::None);
    }

    #[test]
    fn take_order() {
        let mut s = SignalState::new(false);
        for sig in [15, 10, 11, 64, 31, 5] {
            s.action(sig, Some(h(0))).unwrap();
            assert!(s.send(from(sig, 5)));
        }
        let mut order = Vec::new();
        while let Taken::Handle(info, _) = s.take() {
            order.push(info.signo);
        }
        assert_eq!(order, [5, 11, 31, 10, 15, 64]);
    }

    #[test]
    fn a_deadly_signal_comes_before_every_handler() {
        // The handler of SIGINT would block SIGTERM, and the process would
        // live on after `fatal_pending` said that it dies.
        let mut s = SignalState::new(false);
        let blocks_all = SigAction { mask: SigSet::ALL, ..h(0) };
        s.action(SIGINT, Some(blocks_all)).unwrap();
        s.action(SIGSEGV, Some(blocks_all)).unwrap();
        for sig in [SIGINT, SIGSEGV, SIGTERM] {
            assert!(s.send(from(sig, 5)));
        }
        assert!(s.fatal_pending());
        assert_eq!(s.take(), Taken::Kill(from(SIGTERM, 5)));
    }

    #[test]
    fn init_is_protected_until_forced() {
        let mut s = SignalState::new(true);
        assert!(!s.send(from(SIGKILL, 5)));
        assert!(!s.send(from(SIGTERM, 5)));
        assert!(!s.pending());
        // A handler makes the signal arrive.
        s.action(SIGUSR1, Some(h(0))).unwrap();
        assert!(s.send(from(SIGUSR1, 5)));
        assert_eq!(s.take(), Taken::Handle(from(SIGUSR1, 5), h(0)));
        // One that was blocked while it was sent is dropped when it is taken
        // (`signal.c:3037-3039`), and is never "fatal" before that.
        s.set_blocked(set(&[SIGTERM]));
        assert!(!s.send(from(SIGTERM, 5)));
        s.set_blocked(SigSet::EMPTY);
        assert!(!s.fatal_pending());
        assert_eq!(s.take(), Taken::None);
        assert!(!s.pending());

        assert_eq!(s.force(fault(SIGSEGV)), Forced::Fatal);
        assert!(s.send(from(SIGKILL, 5)), "a forced signal ends the protection");
    }

    #[test]
    fn force_queues_only_for_an_open_handler() {
        let mut s = SignalState::new(true);
        s.action(SIGSEGV, Some(h(0))).unwrap();
        assert_eq!(s.force(fault(SIGSEGV)), Forced::Queued);
        assert_eq!(s.take(), Taken::Handle(fault(SIGSEGV), h(0)));
        assert!(!s.send(from(SIGKILL, 5)), "a caught fault keeps init's protection");

        s.set_blocked(set(&[SIGSEGV, SIGUSR1]));
        assert_eq!(s.force(fault(SIGSEGV)), Forced::Fatal);
        assert_eq!(s.blocked(), set(&[SIGUSR1]), "unblocked");
        assert_eq!(s.action(SIGSEGV, None).unwrap().handler, SIG_DFL);

        let mut s = SignalState::new(false);
        s.action(SIGSEGV, Some(IGN)).unwrap();
        assert_eq!(s.force(fault(SIGSEGV)), Forced::Fatal);
        assert_eq!(s.action(SIGSEGV, None).unwrap().handler, SIG_DFL);
        assert_eq!(SignalState::new(false).force(fault(SIGSEGV)), Forced::Fatal);
    }

    #[test]
    fn fatal_is_pending_unblocked_and_default_terminate() {
        let mut s = SignalState::new(false);
        assert!(!s.fatal_pending());
        s.action(SIGUSR1, Some(h(0))).unwrap();
        s.send(from(SIGUSR1, 5));
        assert!(s.pending() && !s.fatal_pending(), "it has a handler");
        s.set_blocked(set(&[SIGTERM, SIGCHLD]));
        s.send(from(SIGTERM, 5));
        s.send(from(SIGCHLD, 5));
        assert!(!s.fatal_pending(), "blocked");
        s.set_blocked(set(&[SIGTERM]));
        assert!(!s.fatal_pending(), "SIGCHLD's default is to be ignored");
        s.set_blocked(SigSet::EMPTY);
        assert!(s.fatal_pending());
        let mut s = SignalState::new(false);
        assert!(s.send(from(SIGKILL, 5)));
        assert!(s.fatal_pending());
        assert_eq!(s.take(), Taken::Kill(from(SIGKILL, 5)));
    }

    #[test]
    fn resethand_nodefer_and_mask() {
        let mut s = SignalState::new(false);
        s.action(SIGTERM, Some(h(SA_RESETHAND))).unwrap();
        s.send(from(SIGTERM, 5));
        assert_eq!(s.take(), Taken::Handle(from(SIGTERM, 5), h(SA_RESETHAND)));
        s.send(from(SIGTERM, 6));
        assert_eq!(s.take(), Taken::Kill(from(SIGTERM, 6)));

        let act = SigAction { mask: set(&[SIGUSR2, SIGKILL]), ..h(0) };
        s.set_blocked(set(&[SIGHUP]));
        s.delivered(SIGUSR1, &act);
        assert_eq!(s.blocked(), set(&[SIGHUP, SIGUSR1, SIGUSR2]));
        s.set_blocked(SigSet::EMPTY);
        s.delivered(SIGUSR1, &SigAction { flags: act.flags | SA_NODEFER, ..act });
        assert_eq!(s.blocked(), set(&[SIGUSR2]));
    }

    #[test]
    fn action_rules() {
        let mut s = SignalState::new(false);
        for sig in [0, 65, 255] {
            assert_eq!(s.action(sig, None), Err(-EINVAL));
            assert_eq!(s.action(sig, Some(h(0))), Err(-EINVAL));
        }
        for sig in [SIGKILL, SIGSTOP] {
            assert_eq!(s.action(sig, Some(h(0))), Err(-EINVAL));
            assert_eq!(s.action(sig, Some(SigAction::DEFAULT)), Err(-EINVAL));
            assert_eq!(s.action(sig, None), Ok(SigAction::DEFAULT));
        }
        // No vDSO, so a handler needs its own return function.
        assert_eq!(s.action(SIGUSR1, Some(SigAction { flags: 0, ..h(0) })), Err(-EINVAL));
        assert_eq!(s.action(SIGUSR1, None), Ok(SigAction::DEFAULT), "a refused action changes nothing");
        assert_eq!(s.action(SIGUSR1, Some(IGN)), Ok(SigAction::DEFAULT));

        // It returns the old action; KILL and STOP leave the mask, and flags
        // we do not know are cleared, so a program can see that.
        let new = SigAction { mask: SigSet::ALL, ..h(SA_RESTART | 0x400) };
        assert_eq!(s.action(SIGUSR1, Some(new)), Ok(IGN));
        let stored = SigAction { mask: SigSet::ALL.minus(SigSet::KERNEL_ONLY), ..h(SA_RESTART) };
        assert_eq!(s.action(SIGUSR1, None), Ok(stored));

        // An action that ignores the signal removes a pending one, blocked or not.
        s.set_blocked(set(&[SIGUSR1, SIGCHLD, SIGUSR2]));
        s.action(SIGCHLD, Some(h(0))).unwrap();
        for sig in [SIGUSR1, SIGCHLD, SIGUSR2] {
            s.send(from(sig, 5));
        }
        s.action(SIGUSR1, Some(IGN)).unwrap();
        s.action(SIGCHLD, Some(SigAction::DEFAULT)).unwrap();
        s.action(SIGUSR2, Some(SigAction::DEFAULT)).unwrap();
        s.action(SIGUSR1, Some(h(0))).unwrap();
        s.action(SIGCHLD, Some(h(0))).unwrap();
        s.set_blocked(SigSet::EMPTY);
        assert_eq!(s.take(), Taken::Kill(from(SIGUSR2, 5)));
        assert_eq!(s.take(), Taken::None);
    }

    #[test]
    fn mask_rules() {
        let mut s = SignalState::new(false);
        assert_eq!(s.change_mask(3, SigSet::ALL), Err(-EINVAL));
        assert_eq!(s.change_mask(-1, SigSet::ALL), Err(-EINVAL));
        assert_eq!(s.blocked(), SigSet::EMPTY);
        s.change_mask(SIG_SETMASK, SigSet::ALL).unwrap();
        assert_eq!(s.blocked(), SigSet::ALL.minus(SigSet::KERNEL_ONLY));
        s.change_mask(SIG_SETMASK, set(&[1, 2])).unwrap();
        s.change_mask(SIG_BLOCK, set(&[2, 3, SIGKILL])).unwrap();
        assert_eq!(s.blocked(), set(&[1, 2, 3]));
        s.change_mask(SIG_UNBLOCK, set(&[1, 4])).unwrap();
        assert_eq!(s.blocked(), set(&[2, 3]));
        s.set_blocked(SigSet::ALL);
        assert!(!s.blocked().has(SIGKILL) && !s.blocked().has(SIGSTOP));
        s.suspend(SigSet::ALL);
        assert!(!s.blocked().has(SIGKILL) && !s.blocked().has(SIGSTOP));
    }

    #[test]
    fn suspend_saves_the_old_mask() {
        let (old, m) = (set(&[1, 2]), set(&[3]));
        let mut s = SignalState::new(false);
        s.set_blocked(old);
        assert_eq!(s.mask_to_save(), old, "without `suspend`: the mask itself");

        // A handler runs: the frame gets the old mask, once.
        s.suspend(m);
        assert_eq!(s.blocked(), m);
        assert_eq!(s.mask_to_save(), old);
        s.restore_mask();
        assert_eq!(s.blocked(), m);

        // No handler runs.
        s.set_blocked(old);
        s.suspend(m);
        s.restore_mask();
        assert_eq!(s.blocked(), old);
        s.set_blocked(m);
        s.restore_mask();
        assert_eq!(s.blocked(), m, "only once");
    }

    #[test]
    fn fork_and_exec() {
        let mut s = SignalState::new(true);
        s.action(SIGUSR1, Some(h(SA_RESTART))).unwrap();
        s.action(SIGUSR2, Some(SigAction { flags: SA_RESTART, mask: set(&[1]), ..IGN })).unwrap();
        s.set_blocked(set(&[SIGTERM, SIGHUP]));
        s.send(from(SIGTERM, 5));
        s.suspend(set(&[SIGTERM]));

        let mut c = s.fork_copy();
        assert_eq!(c.action(SIGUSR1, None), Ok(h(SA_RESTART)));
        assert_eq!(c.action(SIGUSR2, None).unwrap().handler, SIG_IGN);
        assert_eq!(c.blocked(), set(&[SIGTERM]));
        c.restore_mask();
        assert_eq!(c.blocked(), set(&[SIGTERM]), "no saved mask");
        c.set_blocked(SigSet::EMPTY);
        assert!(!c.pending(), "nothing pending");
        assert!(c.send(from(SIGKILL, 5)), "not unkillable");

        s.restore_mask();
        s.exec();
        assert_eq!(s.action(SIGUSR1, None), Ok(SigAction::DEFAULT));
        assert_eq!(s.action(SIGUSR2, None), Ok(IGN), "ignored stays, without its flags and mask");
        assert_eq!(s.blocked(), set(&[SIGTERM, SIGHUP]));
        assert!(!s.send(from(SIGKILL, 5)), "init stays protected");
        s.action(SIGTERM, Some(h(0))).unwrap();
        s.set_blocked(SigSet::EMPTY);
        assert_eq!(s.take(), Taken::Handle(from(SIGTERM, 5), h(0)), "still pending");
    }

    /// A program blocks signals and forks, as musl does. The child gets those
    /// that the whole group got meanwhile, and no others.
    #[test]
    fn a_child_gets_the_blocked_group_signals_of_the_fork() {
        let mut s = SignalState::new(false);
        s.set_blocked(set(&[SIGINT, SIGQUIT, SIGTERM, SIGUSR1]));
        // Before the fork.
        assert!(!s.send_to_group(from(SIGUSR1, 5)));
        assert!(!s.send_to_group(from(SIGQUIT, 5)));
        s.fork_starts();
        let mut c = s.fork_copy();
        // During the fork; SIGQUIT waits already.
        assert!(!s.send_to_group(from(SIGINT, 5)));
        assert!(!s.send_to_group(from(SIGQUIT, 5)));
        // Only for the parent.
        assert!(!s.send(from(SIGTERM, 5)));
        assert_eq!(s.missed_by_child(), set(&[SIGINT, SIGQUIT]));

        c.receive_missed(s.missed_by_child());
        assert!(!c.pending(), "blocked in the child too");
        c.set_blocked(SigSet::EMPTY);
        assert_eq!(c.take(), Taken::Kill(from(SIGINT, 0)));
        assert_eq!(c.take(), Taken::Kill(from(SIGQUIT, 0)));
        assert_eq!(c.take(), Taken::None);

        s.set_blocked(SigSet::EMPTY);
        for sig in [SIGINT, SIGQUIT, SIGUSR1, SIGTERM] {
            assert_eq!(s.take(), Taken::Kill(from(sig, 5)), "the parent has them all");
        }
        s.fork_starts();
        assert_eq!(s.missed_by_child(), SigSet::EMPTY, "each fork starts anew");
        // Not blocked: it ends this try, so the child need not get it.
        assert!(s.send_to_group(from(SIGINT, 5)) && s.pending());
        assert_eq!(s.missed_by_child(), SigSet::EMPTY);
    }

    #[test]
    fn restart_table() {
        use Restart::*;
        for (ret, none, plain, sa_restart) in [
            (-ERESTARTSYS, Again, Interrupted, Again),
            (-ERESTARTNOINTR, Again, Again, Again),
            (-ERESTARTNOHAND, Again, Interrupted, Interrupted),
            // `ERESTART_RESTARTBLOCK` is not used (Decision 9).
            (-516, No, No, No),
            (-4, No, No, No),
            (0, No, No, No),
            (7, No, No, No),
            (512, No, No, No),
        ] {
            assert_eq!(restart(ret, None), none, "{ret}");
            assert_eq!(restart(ret, Some(0)), plain, "{ret}");
            assert_eq!(restart(ret, Some(SA_RESTART)), sa_restart, "{ret}");
        }
    }
}
