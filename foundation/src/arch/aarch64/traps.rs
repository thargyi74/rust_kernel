// SPDX-License-Identifier: GPL-2.0-only
//! The Rust side of exception entry: the handlers that the stubs in
//! `entry.rs` call, the kernel fault report, `die` and the panic for an
//! unexpected vector. Linux counterpart: `arch/arm64/kernel/entry-common.c`
//! (`el1h_64_sync_handler`, `__panic_unhandled`), `arch/arm64/kernel/traps.c`
//! (`die`, `__die`) and `die_kernel_fault` in `arch/arm64/mm/fault.c`.
//!
//! Every fatal path may run with the MMU off (the `fault` and `nested-fault`
//! scenarios), so it uses no read-modify-write atomics, no locks and no
//! heap. It prints through [`Console`], which takes no lock.

use super::entry::{PtRegs, overflow_stack_range};
use crate::console::Console;
use crate::power;
use core::arch::asm;
use core::fmt::Write;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use crate::user::{FaultKind, SyscallAction, UserExit, UserFault};
use klib::arch::aarch64::esr::{
    EC_SYS64, Exception, KernelFault, MemAbortInfo, class_str, decode, fault_info, kernel_fault,
};
use klib::mm::layout::TASK_SIZE;
use klib::uapi::signal::SIGILL;

/// How deep we are in fatal exception paths. A fault while reporting (a
/// broken console, say) enters again; without this it would recurse until
/// the stack ran out. Plain load and store only: this runs with the MMU off.
static FATAL: AtomicU8 = AtomicU8::new(0);

/// Linux's `die_counter` (`traps.c:178`): the `[#n]` of `Internal error`.
static DIE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// The start of every fatal path. Returns only on the first entry. The
/// second entry powers off at once, and the third (powering off faulted)
/// halts. It prints nothing: the report that failed may be the console.
pub(crate) fn fatal_enter() {
    match FATAL.load(Relaxed) {
        0 => FATAL.store(1, Relaxed),
        1 => {
            FATAL.store(2, Relaxed);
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
    let _ = writeln!(Console, "Unhandled {desc} exception on CPU0, ESR 0x{esr:016x} -- {class}");
    show_regs(regs);
    panic!("Unhandled exception")
}

/// A synchronous exception in the kernel (`el1h_64_sync_handler`,
/// `entry-common.c:462-509`). A data abort on a user address inside a user
/// copy resumes at the copy's fix-up (`__do_kernel_fault` →
/// `fixup_exception`, `fault.c:418`). That check comes before
/// [`fatal_enter`]: it is no fatal path, and a `-EFAULT` copy must not
/// leave `FATAL` set for the next real oops. Every other case is fatal.
#[unsafe(no_mangle)]
extern "C" fn el1h_64_sync_handler(regs: &mut PtRegs) {
    let (esr, far) = (read_esr(), read_far());
    if let Exception::DataAbort { far, .. } = decode(esr, far)
        && far < TASK_SIZE
        && let Some(fixup) = super::uaccess::search_exception_tables(regs.pc)
    {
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
/// `entry-common.c:771-837`). Returns 0 to go back to EL0 and 1 when the
/// program has ended: then the stub returns to `enter_user`'s caller.
///
/// It is not a fatal path: a user fault ends only the program, so it does
/// not call [`fatal_enter`]. It runs only while a program runs, after the
/// MMU is on.
///
/// `regs` is the frame the stub built, at the top of the thread's stack
/// for a process. It stays a raw pointer: a hook (exec, from M4 on) may
/// rewrite the same frame through `task::current_frame()`, so references
/// to it are made only between hook calls (M4 plan, Global Constraints).
#[unsafe(no_mangle)]
extern "C" fn el0t_64_sync_handler(regs: *mut PtRegs) -> u64 {
    let esr = read_esr();
    match decode(esr, read_far()) {
        Exception::Svc { .. } => el0_svc(regs),
        // `el0_da`/`el0_ia` → `do_mem_abort` (`fault.c:984-1001`): the
        // signal and the name come from `fault_info`.
        Exception::DataAbort { .. } | Exception::InstrAbort { .. } => {
            let info = fault_info(esr);
            user_fault(regs, esr, info.signal, FaultKind::Abort { class: class_str(esr), name: info.name })
        }
        // `el0_undef` → `do_el0_undef` (`traps.c:455-474`).
        Exception::Undefined => user_fault(regs, esr, SIGILL, FaultKind::Undefined),
        // `el0_inv` → `bad_el0_sync` (`traps.c:889-898`).
        _ => user_fault(regs, esr, SIGILL, FaultKind::Bad { class: class_str(esr) }),
    }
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

/// A system call (`el0_svc` → `do_el0_svc`, `entry-common.c:752-761`,
/// `syscall.c:38-55`, `:67-68`): save `x0` and the number, run the call with
/// DAIF unmasked (`DAIF_PROCCTX`, `daifflags.h:15`), mask again, and put the
/// result in `x0`. The call may rewrite the frame (exec), so the result
/// goes into whatever the frame holds then, as in Linux.
fn el0_svc(regs: *mut PtRegs) -> u64 {
    let (nr, args) = {
        // SAFETY: `regs` is this exception's frame, and no hook runs while
        // `r` lives.
        let r = unsafe { frame(regs) };
        r.orig_x0 = r.regs[0];
        r.syscallno = r.regs[8];
        (r.syscallno, [r.regs[0], r.regs[1], r.regs[2], r.regs[3], r.regs[4], r.regs[5]])
    };
    local_daif_restore_procctx();
    let action = crate::user::invoke_syscall(nr, args);
    local_daif_mask();
    match action {
        SyscallAction::Return(v) => {
            // SAFETY: as above; the call has returned.
            unsafe { frame(regs) }.regs[0] = v as u64;
            0
        }
        SyscallAction::Exit(code) => {
            crate::user::end_run(UserExit::Exited(code));
            1
        }
    }
}

/// A fault that kills the program: record it, with the registers that the
/// report prints, and end the run.
fn user_fault(regs: *mut PtRegs, esr: u64, signal: u8, kind: FaultKind) -> u64 {
    // SAFETY: `regs` is this exception's frame, and no hook runs while
    // `regs` is borrowed.
    let regs = unsafe { frame(regs) };
    let fault = UserFault { signal, pc: regs.pc, lr: regs.regs[30], sp: regs.sp, esr, kind };
    crate::user::end_run(UserExit::Killed(fault));
    1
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
/// still masked.
#[unsafe(no_mangle)]
extern "C" fn el0t_64_irq_handler(_regs: *mut PtRegs) {
    crate::irq::do_interrupt_handler(true)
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
/// `panic_bad_stack`, `traps.c:903-929`). Reached from `__bad_stack`, on the
/// overflow stack. The task stack is the running thread's, or the boot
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
    let _ = writeln!(Console, "Insufficient stack space to handle exception!");
    let _ = writeln!(Console, "ESR: 0x{esr:016x} -- {}", class_str(esr));
    let _ = writeln!(Console, "FAR: 0x{far:016x}");
    let _ = writeln!(Console, "Task stack:     [0x{task_start:016x}..0x{task_end:016x}]");
    let (irq_start, irq_end) = crate::irq::irq_stack();
    let _ = writeln!(Console, "IRQ stack:      [0x{irq_start:016x}..0x{irq_end:016x}]");
    let _ = writeln!(Console, "Overflow stack: [0x{ovf_start:016x}..0x{ovf_end:016x}]");
    show_regs(regs);
    panic!("kernel stack overflow")
}
