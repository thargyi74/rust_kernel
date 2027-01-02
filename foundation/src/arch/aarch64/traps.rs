// SPDX-License-Identifier: GPL-2.0-only
//! The Rust side of exception entry: the handlers that the stubs in
//! `entry.rs` call, the kernel fault report, `die` and the panic for an
//! unexpected vector. Linux counterpart: `arch/arm64/kernel/entry-common.c`
//! (`el1h_64_sync_handler`, `__panic_unhandled`), `arch/arm64/kernel/traps.c`
//! (`die`, `__die`) and `die_kernel_fault` in `arch/arm64/mm/fault.c`.
//!
//! Every fatal path may run with the MMU off (the `fault` and `nested-fault`
//! scenarios), so it uses no read-modify-write atomics, no locks and no
//! heap. `claim_panic` and the [`Console`] do use such atomics, but only
//! once the MMU is on; and the CPU that reports waits for the console only
//! for a short time.

use super::entry::{PtRegs, overflow_stack_range};
use crate::console::Console;
use crate::per_cpu;
use crate::power;
use crate::smp::{PerCpu, this_cpu};
use crate::user::{FaultReport, UserFault};
use core::arch::asm;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use klib::arch::aarch64::esr::{
    EC_SYS64, Exception, KernelFault, MemAbortInfo, class_str, decode, fault_info, is_translation_fault,
    is_write_abort, kernel_fault,
};
use klib::mm::layout::TASK_SIZE;
use klib::mm::vma::FaultAccess;
use klib::uapi::signal::{SIGILL, SIGTRAP};

/// How deep each CPU is in fatal exception paths. A fault while reporting
/// (a broken console, say) enters again; without this it would recurse
/// until the stack ran out. Plain load and store only: this runs with the
/// MMU off.
static FATAL: PerCpu<AtomicU8> = per_cpu!(AtomicU8::new(0));

/// Linux's `die_counter` (`traps.c:178`): the `[#n]` of `Internal error`.
static DIE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// The start of every fatal path. Returns only on the first entry. The
/// second entry powers off at once, and the third (powering off faulted)
/// halts. It prints nothing: the report that failed may be the console. If
/// another CPU reports a fatal error already, this one stops.
pub(crate) fn fatal_enter() {
    crate::smp::claim_panic();
    let fatal = FATAL.this();
    match fatal.load(Relaxed) {
        0 => fatal.store(1, Relaxed),
        1 => {
            fatal.store(2, Relaxed);
            power::power_off()
        }
        _ => super::halt(),
    }
}

fn read_esr() -> u64 {
    let esr: u64;
    // SAFETY: reading ESR_EL1 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, esr_el1", out(reg) esr, options(nomem, nostack, preserves_flags)) };
    esr
}

fn read_far() -> u64 {
    let far: u64;
    // SAFETY: reading FAR_EL1 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, far_el1", out(reg) far, options(nomem, nostack, preserves_flags)) };
    far
}

/// Linux's `__show_regs` (`process.c:226-230`), cut down to `pc`, `lr` and
/// `sp`, all in hex: we have no symbols. It does not touch [`FATAL`], so a
/// user-fault report can use it too.
pub(crate) fn show_regs(regs: &PtRegs) {
    // The console cannot fail, so the fmt::Result carries no information.
    let _ = writeln!(Console, "pc : {:016x}", regs.pc);
    let _ = writeln!(Console, "lr : {:016x}", regs.regs[30]);
    let _ = writeln!(Console, "sp : {:016x}", regs.sp);
}

/// Linux's `die` with `panic_on_oops` (`traps.c:182-183`, `:206-235`): we
/// have no task to kill, so every oops is fatal. The caller has already
/// passed [`fatal_enter`].
pub(crate) fn die(s: &str, regs: &PtRegs, esr: u64) -> ! {
    let n = DIE_COUNTER.load(Relaxed) + 1;
    DIE_COUNTER.store(n, Relaxed);
    let _ = writeln!(Console, "Internal error: {s}: {esr:016x} [#{n}]");
    show_regs(regs);
    panic!("{s}: Fatal exception")
}

/// A kernel abort with no fix-up (`do_mem_abort`, `fault.c:984-1001`): a bus
/// error dies with its name, as `do_sea` does; anything else is
/// `die_kernel_fault` (`fault.c:345-360`).
fn kernel_abort(far: u64, esr: u64, regs: &PtRegs) -> ! {
    match kernel_fault(esr, far) {
        KernelFault::Die { name } => die(name, regs, esr),
        KernelFault::Oops { msg } => die_kernel_fault(msg, far, esr, regs),
    }
}

/// `die_kernel_fault` (`fault.c:345-360`).
fn die_kernel_fault(msg: &str, far: u64, esr: u64, regs: &PtRegs) -> ! {
    let _ = writeln!(Console, "Unable to handle kernel {msg} at virtual address {far:016x}");
    let _ = writeln!(Console, "{}", MemAbortInfo(esr));
    die("Oops", regs, esr)
}

/// `__panic_unhandled` (`entry-common.c:188-201`). The caller has already
/// passed [`fatal_enter`].
fn panic_unhandled(desc: &str, regs: &PtRegs, esr: u64) -> ! {
    let class = class_str(esr);
    let _ = writeln!(Console, "Unhandled {desc} exception on CPU{}, ESR 0x{esr:016x} -- {class}", this_cpu());
    show_regs(regs);
    panic!("Unhandled exception")
}

/// A synchronous exception in the kernel (`el1h_64_sync_handler`,
/// `entry-common.c:462-509`). A data abort on a user address inside a user
/// copy is a user fault, as `do_page_fault` sees it: a translation fault
/// first asks the kernel for a page (demand paging), and the copy tries
/// again if one is mapped now; otherwise it resumes at the copy's fix-up
/// (`__do_kernel_fault` → `fixup_exception`, `fault.c:418`). That check
/// comes before [`fatal_enter`]: it is no fatal path, and a `-EFAULT` copy
/// must not leave `FATAL` set for the next real oops. Every other case is
/// fatal.
#[unsafe(no_mangle)]
extern "C" fn el1h_64_sync_handler(regs: &mut PtRegs) {
    let (esr, far) = (read_esr(), read_far());
    if let Exception::DataAbort { far, .. } = decode(esr, far)
        && far < TASK_SIZE
        && let Some(fixup) = super::uaccess::search_exception_tables(regs.pc)
    {
        let access = if is_write_abort(esr) { FaultAccess::Write } else { FaultAccess::Read };
        if is_translation_fault(esr) && crate::user::handle_page_fault(far, access) {
            return;
        }
        regs.pc = fixup;
        return;
    }
    fatal_enter();
    match decode(esr, far) {
        Exception::DataAbort { far, .. } | Exception::InstrAbort { far, .. } => kernel_abort(far, esr, regs),
        // `el1_brk64` → `do_el1_brk64` (`debug-monitors.c:261-267`).
        Exception::Breakpoint { .. } => die("Oops - BRK", regs, esr),
        // `el1_undef` → `do_el1_undef` (`entry-common.c:478-480`,
        // `traps.c:476-488`).
        Exception::Undefined | Exception::Other { ec: EC_SYS64 } => {
            die("Oops - Undefined instruction", regs, esr)
        }
        _ => panic_unhandled("64-bit el1h sync", regs, esr),
    }
}

/// An interrupt in the kernel (`el1h_64_irq_handler` → `el1_interrupt`,
/// `entry-common.c:535-549`). Not a fatal path: it returns through
/// `ret_to_kernel`, with DAIF still masked.
#[unsafe(no_mangle)]
extern "C" fn el1h_64_irq_handler(_regs: &mut PtRegs) {
    crate::irq::do_interrupt_handler(false)
}

/// A synchronous exception from user mode (`el0t_64_sync_handler`,
/// `entry-common.c:771-837`). It returns to EL0 through `ret_to_user`,
/// unless a hook ends the process; the exit-to-user hook runs last, with
/// DAIF masked, and may switch tasks or deliver signals first
/// (`exit_to_user_mode`).
///
/// It is not a fatal path: a user fault ends only the process, so it does
/// not call [`fatal_enter`]. It runs only while a process runs, after the
/// MMU is on.
///
/// `regs` is the frame the stub built, at the top of the thread's stack.
/// It stays a raw pointer: a hook (exec, fork) may read or rewrite the
/// same frame through `task::current_frame()`, so references to it are
/// made only between hook calls (M4 plan, Global Constraints).
#[unsafe(no_mangle)]
extern "C" fn el0t_64_sync_handler(regs: *mut PtRegs) {
    let esr = read_esr();
    match decode(esr, read_far()) {
        Exception::Svc { .. } => el0_svc(regs),
        Exception::DataAbort { far, .. } => el0_abort(regs, esr, far, false),
        Exception::InstrAbort { far, .. } => el0_abort(regs, esr, far, true),
        // `el0_undef` → `do_el0_undef` (`traps.c:455-474`).
        Exception::Undefined => user_fault(regs, esr, SIGILL, FaultKind::Undefined, None),
        // `el0_brk64` → `do_el0_brk64` (`debug-monitors.c:251-259`).
        Exception::Breakpoint { .. } => user_fault(regs, esr, SIGTRAP, FaultKind::Breakpoint, None),
        // `el0_inv` → `bad_el0_sync` (`traps.c:889-898`).
        _ => user_fault(regs, esr, SIGILL, FaultKind::Bad { class: class_str(esr) }, None),
    }
    crate::user::exit_to_user();
}

/// A short-lived reference to the EL0 frame `regs`.
///
/// # Safety
///
/// `regs` is the frame the EL0 stub built (it lives until the stub's
/// `kernel_exit`), and no other reference to it is live while the result
/// is: no kernel hook runs in that time.
unsafe fn frame<'a>(regs: *mut PtRegs) -> &'a mut PtRegs {
    // SAFETY: the caller vouches for the frame and for exclusive access.
    unsafe { &mut *regs }
}

/// A data or instruction abort from EL0 (`el0_da`/`el0_ia` →
/// `do_mem_abort` → `do_page_fault`, `fault.c:984-1001`, `:560-713`), with
/// DAIF unmasked as in Linux (`DAIF_PROCCTX`). A translation fault asks
/// the kernel for a page first; if one is mapped now, the instruction runs
/// again. Otherwise, and for every other fault, the process gets the signal
/// that `fault_info` gives.
fn el0_abort(regs: *mut PtRegs, esr: u64, far: u64, instr: bool) {
    let access = if instr {
        FaultAccess::Exec
    } else if is_write_abort(esr) {
        FaultAccess::Write
    } else {
        FaultAccess::Read
    };
    local_daif_restore_procctx();
    let translation = is_translation_fault(esr);
    if translation && crate::user::handle_page_fault(far, access) {
        local_daif_mask();
        return;
    }
    let info = fault_info(esr);
    let kind = FaultKind::Abort { class: class_str(esr), name: info.name };
    user_fault(regs, esr, info.signal, kind, Some((far, translation.then_some(access))))
}

/// A system call (`el0_svc` → `do_el0_svc`, `entry-common.c:752-761`,
/// `syscall.c:38-55`, `:67-68`): save `x0` and the number, run the call with
/// DAIF unmasked (`DAIF_PROCCTX`, `daifflags.h:15`), mask again, and put the
/// result in `x0`. The call may rewrite the frame (exec), so the result
/// goes into whatever the frame holds then, as in Linux.
fn el0_svc(regs: *mut PtRegs) {
    let (nr, args) = {
        // SAFETY: `regs` is this exception's frame, and no hook runs while
        // `r` lives.
        let r = unsafe { frame(regs) };
        r.orig_x0 = r.regs[0];
        r.syscallno = r.regs[8];
        (r.syscall_nr(), r.syscall_args())
    };
    local_daif_restore_procctx();
    let ret = crate::user::invoke_syscall(nr, args);
    local_daif_mask();
    // SAFETY: as above; the call has returned.
    unsafe { frame(regs) }.set_return(ret);
}

/// A fault that gives the process a signal: hand it, with the registers that
/// the report prints, to the kernel's hook, with DAIF unmasked as in Linux.
/// If the hook returns, a handler waits, and the exit-to-user hook starts
/// it; DAIF is masked again for that. For an abort, `abort` is the address,
/// and the access if it was a translation fault.
fn user_fault(
    regs: *mut PtRegs,
    esr: u64,
    signal: u8,
    kind: FaultKind,
    abort: Option<(u64, Option<FaultAccess>)>,
) {
    let fault = {
        // SAFETY: `regs` is this exception's frame, and no hook runs while
        // `r` lives.
        let r = unsafe { frame(regs) };
        let (addr, access) = abort.unwrap_or((r.pc, None));
        UserFault { signal, addr, access, pc: r.pc, sp: r.sp, detail: FaultDetail { kind, esr, lr: r.regs[30] } }
    };
    local_daif_restore_procctx();
    crate::user::user_fault(fault);
    local_daif_mask();
}

/// What ARM64 knows about a user fault. `Display` gives the text after
/// `unhandled exception: ` (`arm64_show_signal`, `traps.c:252-254`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct FaultDetail {
    kind: FaultKind,
    esr: u64,
    /// `x30`.
    lr: u64,
}

/// What kind of fault it was, with the names its text needs.
#[derive(Debug, Clone, Copy)]
enum FaultKind {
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

impl fmt::Display for FaultDetail {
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

/// Linux's report of a fault that ends a program (`arm64_show_signal`, with
/// `__show_regs` cut down to pc, lr and sp).
pub(crate) fn show_user_fault(f: &mut fmt::Formatter<'_>, r: &FaultReport<'_>) -> fmt::Result {
    let FaultReport { fault, comm, pid } = r;
    write!(
        f,
        "{comm}[{pid}]: unhandled exception: {fault}\npc : {:016x}\nlr : {:016x}\nsp : {:016x}",
        fault.pc, fault.detail.lr, fault.sp
    )
}

/// The way of a new task to EL0, from `ret_from_fork`
/// (`asm_exit_to_user_mode`, `entry-common.c`): mask DAIF, then run the
/// exit-to-user hook, as after every exception. A signal may already wait
/// for the task.
#[unsafe(no_mangle)]
extern "C" fn asm_exit_to_user_mode() {
    local_daif_mask();
    crate::user::exit_to_user();
}

/// Unmasks all of DAIF (`local_daif_restore(DAIF_PROCCTX)`,
/// `daifflags.h:15`): system calls run with interrupts on, as in Linux.
fn local_daif_restore_procctx() {
    // SAFETY: clearing DAIF only lets exceptions in; every vector has a
    // handler, and the stack below this frame is free for their frames. The
    // asm is a compiler barrier (no `nomem`), as Linux's is.
    unsafe { asm!("msr daifclr, #0xf", options(nostack, preserves_flags)) };
}

/// Masks all of DAIF (`local_daif_mask`, `daifflags.h:22-35`).
fn local_daif_mask() {
    // SAFETY: masking exceptions touches no memory. Like Linux's, the asm
    // is a compiler barrier (no `nomem`), so no access moves across it.
    unsafe { asm!("msr daifset, #0xf", options(nostack, preserves_flags)) };
}

/// An interrupt from user mode (`el0t_64_irq_handler` → `el0_interrupt`,
/// `entry-common.c:839-864`). It returns through `ret_to_user`, with DAIF
/// still masked. The handler runs on the IRQ stack and is back on the
/// task's stack before the exit-to-user hook, which may switch tasks: the
/// tick asks for that (`exit_to_user_mode`, after `irq_exit_rcu`).
#[unsafe(no_mangle)]
extern "C" fn el0t_64_irq_handler(_regs: *mut PtRegs) {
    crate::irq::do_interrupt_handler(true);
    crate::user::exit_to_user();
}

/// The names of Linux's `UNHANDLED(el, regsize, vector)` handlers
/// (`entry-common.c:203-208`), in vector-slot order.
const UNHANDLED_DESC: [&str; 16] = [
    "64-bit el1t sync",
    "64-bit el1t irq",
    "64-bit el1t fiq",
    "64-bit el1t error",
    "64-bit el1h sync",
    "64-bit el1h irq",
    "64-bit el1h fiq",
    "64-bit el1h error",
    "64-bit el0t sync",
    "64-bit el0t irq",
    "64-bit el0t fiq",
    "64-bit el0t error",
    "32-bit el0t sync",
    "32-bit el0t irq",
    "32-bit el0t fiq",
    "32-bit el0t error",
];

/// Every vector that M3 never expects (the `UNHANDLED` macro).
#[unsafe(no_mangle)]
extern "C" fn unhandled_handler(regs: &mut PtRegs, vector: u64) -> ! {
    fatal_enter();
    let desc = UNHANDLED_DESC.get(vector as usize).copied().unwrap_or("unknown");
    panic_unhandled(desc, regs, read_esr())
}

/// The kernel `sp` ran into the guard page (`handle_bad_stack` →
/// `panic_bad_stack`, `traps.c:903-929`). Reached from `__bad_stack`, on this
/// CPU's overflow stack. The task stack is the running thread's, or the boot
/// stack before `task::init_idle`; the IRQ stack is `[0..0]` before
/// `irq::init`.
#[unsafe(no_mangle)]
extern "C" fn handle_bad_stack(regs: &mut PtRegs) -> ! {
    fatal_enter();
    let (esr, far) = (read_esr(), read_far());
    let (task_start, task_end) = crate::task::current_stack_range_unlocked().unwrap_or_else(|| {
        let s = super::image_layout().stack;
        (s.start().as_u64(), s.end().as_u64())
    });
    let (ovf_start, ovf_end) = overflow_stack_range();
    let on_overflow_stack = (ovf_start..ovf_end).contains(&super::current_sp());
    let _ = writeln!(Console, "Insufficient stack space to handle exception!");
    let _ = writeln!(Console, "ESR: 0x{esr:016x} -- {}", class_str(esr));
    let _ = writeln!(Console, "FAR: 0x{far:016x}");
    let _ = writeln!(Console, "Task stack:     [0x{task_start:016x}..0x{task_end:016x}]");
    let (irq_start, irq_end) = crate::irq::irq_stack();
    let _ = writeln!(Console, "IRQ stack:      [0x{irq_start:016x}..0x{irq_end:016x}]");
    let _ = writeln!(Console, "Overflow stack: [0x{ovf_start:016x}..0x{ovf_end:016x}]");
    show_regs(regs);
    // `kernel_ventry` picks the stack by hand. A wrong sum would write over
    // other data and look right.
    if !on_overflow_stack {
        panic!("BUG: the stack report runs on the wrong stack");
    }
    panic!("kernel stack overflow")
}
