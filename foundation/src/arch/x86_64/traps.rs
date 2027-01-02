// SPDX-License-Identifier: GPL-2.0-only
//! The Rust side of exception entry: the handlers that `entry.rs` calls, and
//! the reports of a fault in the kernel. Linux counterpart:
//! `arch/x86/kernel/traps.c`, `arch/x86/kernel/dumpstack.c` and
//! `arch/x86/mm/fault.c`.
//!
//! A fatal path takes no locks and uses no heap. The CPU that reports waits
//! for the console only for a short time.

use super::cpu::read_cr2;
use super::entry::PtRegs;
use super::{image_layout, image_to_virt};
use crate::console::Console;
use crate::per_cpu;
use crate::power;
use crate::smp::{PerCpu, this_cpu};
use core::fmt::Write;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use klib::arch::x86_64::fault::{DOUBLE_FAULT, PAGE_FAULT, PfError, PfReport, vector_name};
use klib::mm::addr::PAGE_SIZE;
use klib::mm::layout::THREAD_SIZE;

/// How deep each CPU is in fatal exception paths. A fault while reporting
/// (a broken console, say) enters again; without this it would recurse until
/// the stack ran out.
static FATAL: PerCpu<AtomicU8> = per_cpu!(AtomicU8::new(0));

/// Linux's `die_counter` (`dumpstack.c`): the `[#n]` of `Oops`.
static DIE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// The start of every fatal path. Returns only on the first entry. The second
/// entry powers off at once, and the third (powering off faulted) halts. It
/// prints nothing: the report that failed may be the console. If another CPU
/// reports a fatal error already, this one stops.
fn fatal_enter() {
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

/// The registers (`__show_regs`, `arch/x86/kernel/process_64.c`), all in hex:
/// we have no symbols.
fn show_regs(regs: &PtRegs) {
    // The console cannot fail, so the fmt::Result carries no information.
    let r = regs;
    let _ = writeln!(Console, "RIP: {:04x}:{:016x}", r.cs, r.rip);
    let _ = writeln!(Console, "RSP: {:04x}:{:016x} EFLAGS: {:08x}", r.ss, r.rsp, r.eflags);
    let _ = writeln!(Console, "RAX: {:016x} RBX: {:016x} RCX: {:016x}", r.rax, r.rbx, r.rcx);
    let _ = writeln!(Console, "RDX: {:016x} RSI: {:016x} RDI: {:016x}", r.rdx, r.rsi, r.rdi);
    let _ = writeln!(Console, "RBP: {:016x} R08: {:016x} R09: {:016x}", r.rbp, r.r8, r.r9);
    let _ = writeln!(Console, "R10: {:016x} R11: {:016x} R12: {:016x}", r.r10, r.r11, r.r12);
    let _ = writeln!(Console, "R13: {:016x} R14: {:016x} R15: {:016x}", r.r13, r.r14, r.r15);
}

/// Linux's `die` with `panic_on_oops` (`dumpstack.c:412-461`): we have no task
/// to kill, so every oops is fatal. The caller has already passed
/// [`fatal_enter`].
fn die(s: &str, regs: &PtRegs) -> ! {
    let n = DIE_COUNTER.load(Relaxed) + 1;
    DIE_COUNTER.store(n, Relaxed);
    let _ = writeln!(Console, "Oops: {s}: {:04x} [#{n}]", regs.orig_rax & 0xffff);
    show_regs(regs);
    panic!("Fatal exception")
}

/// Every exception but those of [`any_moment_handler`], with interrupts masked.
#[unsafe(no_mangle)]
extern "C" fn exception_handler(regs: &PtRegs, vector: u64) {
    // Before anything else can fault.
    let address = read_cr2();
    let vector = vector as u8;
    if regs.from_user() {
        panic!("x86-64: a fault in user mode comes with Task 13");
    }
    fatal_enter();
    if vector == PAGE_FAULT {
        page_fault(address, regs);
    }
    die(vector_name(vector), regs)
}

/// An NMI, a double fault or a machine check, on a stack of its own. None of
/// them can be repaired.
#[unsafe(no_mangle)]
extern "C" fn any_moment_handler(regs: &PtRegs, vector: u64) -> ! {
    let address = read_cr2();
    fatal_enter();
    let vector = vector as u8;
    // The page fault's frame did not fit on the stack, so the CPU gave up on
    // that fault and came here. CR2 still has its address
    // (`exc_double_fault`, `traps.c:597-712`).
    if vector == DOUBLE_FAULT {
        check_stack_guard(address, regs);
    }
    die(vector_name(vector), regs)
}

/// A page fault in the kernel that nothing can repair (`show_fault_oops`,
/// `fault.c:515-560`).
fn page_fault(address: u64, regs: &PtRegs) -> ! {
    check_stack_guard(address, regs);
    if address < PAGE_SIZE {
        let _ = writeln!(Console, "BUG: kernel NULL pointer dereference, address: {address:016x}");
    } else {
        let _ = writeln!(Console, "BUG: unable to handle page fault for address: {address:016x}");
    }
    let report = PfReport { error: PfError(regs.orig_rax), from_user: regs.from_user() };
    let _ = writeln!(Console, "{report}");
    die("Oops", regs)
}

/// If `address` is in the guard area below the running stack, the stack was too
/// small: says so, and does not return (`handle_stack_overflow`,
/// `traps.c:547`). The stack is the running thread's, or the boot stack before
/// `task::init_idle`. Below each there is at least a page that nothing maps.
fn check_stack_guard(address: u64, regs: &PtRegs) {
    let (start, end) = crate::task::current_stack_range_unlocked().unwrap_or_else(|| {
        let s = image_layout().stack;
        (image_to_virt(s.start()), image_to_virt(s.end()))
    });
    if !(start.saturating_sub(THREAD_SIZE)..start).contains(&address) {
        return;
    }
    let _ = writeln!(Console, "BUG: stack guard page was hit at {address:016x} on CPU{}", this_cpu());
    let _ = writeln!(Console, "Task stack:     [0x{start:016x}..0x{end:016x}]");
    let (irq_start, irq_end) = crate::irq::irq_stack();
    let _ = writeln!(Console, "IRQ stack:      [0x{irq_start:016x}..0x{irq_end:016x}]");
    show_regs(regs);
    panic!("kernel stack overflow")
}
