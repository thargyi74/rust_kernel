// SPDX-License-Identifier: GPL-2.0-only
//! User mode's way into the kernel: the hooks through which the exception
//! code calls the kernel proper (M4 plan, Decision 10), and the report of
//! a program's fault. Linux counterpart: `invoke_syscall`'s
//! table (`arch/arm64/kernel/syscall.c:38-55`), `handle_mm_fault`'s call
//! from `do_page_fault` (`arch/arm64/mm/fault.c`), `arm64_force_sig_*`
//! (`arch/arm64/kernel/traps.c`) and `exit_to_user_mode`
//! (`kernel/entry/common.c:42-55`). User memory is read and written through
//! `crate::uaccess`.

use core::fmt;
use core::ptr;
use core::sync::atomic::{
    AtomicPtr,
    Ordering::{Acquire, Release},
};
use klib::mm::vma::FaultAccess;
use klib::uapi::errno::ENOSYS;

/// The kernel functions that the exception code calls.
pub struct KernelHooks {
    /// A system call: the number (`x8`) and the six argument registers
    /// (`x0`–`x5`); the result goes to `x0`. It may rewrite the caller's
    /// user frame (exec) or never return (exit).
    pub syscall: fn(u64, [u64; 6]) -> i64,
    /// A translation fault on a user address, from EL0 or from a user
    /// copy: `true` if a page is mapped there now, and the access is tried
    /// again.
    pub page_fault: fn(u64, FaultAccess) -> bool,
    /// A fault that sends the running process a signal. It returns if a
    /// signal handler will run; otherwise the process ends in it.
    pub user_fault: fn(UserFault),
    /// The last thing before every return to EL0, from an exception or of a
    /// new task: it may switch to another task (preemption, Decision 6), and
    /// deliver signals. It is called on the task's own stack, with all of
    /// DAIF masked, and returns with DAIF masked.
    pub exit_to_user: fn(),
    /// The last thing of every thread switch, on the stack of the thread that
    /// runs now, with IRQs masked: the registers of the one before it are
    /// saved, so another CPU may run that one. It must not switch.
    pub finish_switch: fn(),
}

/// The kernel's hooks, or null before [`set_kernel_hooks`]. Every CPU reads this
/// at each system call and each thread switch, so there is no lock: it is
/// written once (Linux keeps such data in `__ro_after_init`).
static HOOKS: AtomicPtr<KernelHooks> = AtomicPtr::new(ptr::null_mut());

/// Installs the kernel's hooks. The kernel does this once, at boot, before
/// any process runs and before another CPU starts.
///
/// # Panics
///
/// On a second call.
pub fn set_kernel_hooks(h: &'static KernelHooks) {
    if hooks().is_some() {
        panic!("set_kernel_hooks called twice");
    }
    HOOKS.store(ptr::from_ref(h).cast_mut(), Release);
}

fn hooks() -> Option<&'static KernelHooks> {
    // SAFETY: the pointer is null, or `set_kernel_hooks` made it from a
    // `&'static KernelHooks`: valid for good, and nobody writes through it.
    unsafe { HOOKS.load(Acquire).as_ref() }
}

/// Runs a system call; without hooks it is unknown (`sys_ni_syscall`).
pub(crate) fn invoke_syscall(nr: u64, args: [u64; 6]) -> i64 {
    match hooks() {
        Some(h) => (h.syscall)(nr, args),
        None => -ENOSYS,
    }
}

/// Asks the kernel to map a page for a translation fault at `addr`;
/// `false` without hooks (the boot self-tests run before them).
pub(crate) fn handle_page_fault(addr: u64, access: FaultAccess) -> bool {
    hooks().is_some_and(|h| (h.page_fault)(addr, access))
}

/// Tells the kernel about `fault`, which ends the running process unless it
/// handles the signal.
///
/// # Panics
///
/// Without hooks: no process can run before them.
pub(crate) fn user_fault(fault: UserFault) {
    match hooks() {
        Some(h) => (h.user_fault)(fault),
        None => panic!("a user fault before set_kernel_hooks: {fault}"),
    }
}

/// The work before a return to EL0 (Linux `exit_to_user_mode`); nothing
/// without hooks.
pub(crate) fn exit_to_user() {
    if let Some(h) = hooks() {
        (h.exit_to_user)();
    }
}

/// The kernel's part of the end of a thread switch; nothing without hooks (the
/// boot's switch self-test runs before them).
pub(crate) fn finish_switch() {
    if let Some(h) = hooks() {
        (h.finish_switch)();
    }
}

/// A fault in a user program: the signal it gets, the registers
/// that Linux's report prints, and (through `Display`) the text after
/// `unhandled exception: ` (`arm64_show_signal`, `traps.c:252-254`).
#[derive(Debug, Clone, Copy)]
pub struct UserFault {
    pub signal: u8,
    /// The faulting address (`FAR_EL1`) of an abort; `pc` otherwise.
    pub addr: u64,
    /// What a translation fault tried to do: the page fault hook could not
    /// map a page for it. `None` for every other fault.
    pub access: Option<FaultAccess>,
    pub pc: u64,
    /// `x30`.
    pub lr: u64,
    pub sp: u64,
    pub(crate) esr: u64,
    pub(crate) kind: FaultKind,
}

/// What kind of fault it was, with the names its text needs (the
/// architecture code looks them up).
#[derive(Debug, Clone, Copy)]
pub(crate) enum FaultKind {
    /// A data or instruction abort (`do_mem_abort`, `fault.c:984-1001`):
    /// the exception class and the `fault_info` name.
    Abort { class: &'static str, name: &'static str },
    /// An undefined instruction (`do_el0_undef` → `force_signal_inject`,
    /// `traps.c:409-436`, `:455-474`), reported with no ESR.
    Undefined,
    /// A `brk` instruction (`send_user_sigtrap`, `debug-monitors.c:160-172`),
    /// reported without its ESR.
    Breakpoint,
    /// Any other class (`bad_el0_sync`, `traps.c:889-898`).
    Bad { class: &'static str },
}

impl fmt::Display for UserFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `arm64_show_signal` prints the class and ESR only when the ESR it
        // has is nonzero; `force_signal_inject` passes 0.
        match self.kind {
            FaultKind::Abort { class, name } => write!(f, "{class}, ESR 0x{:016x}, {name}", self.esr),
            FaultKind::Undefined => f.write_str("undefined instruction"),
            FaultKind::Breakpoint => f.write_str("User debug trap"),
            FaultKind::Bad { class } => {
                write!(f, "{class}, ESR 0x{:016x}, Bad EL0 synchronous exception", self.esr)
            }
        }
    }
}
