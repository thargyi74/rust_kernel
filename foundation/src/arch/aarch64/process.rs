// SPDX-License-Identifier: GPL-2.0-only
//! Switching kernel threads: the saved callee-saved registers, the switch
//! itself, the first code a new thread runs, and the user thread pointer.
//! Linux counterpart: `cpu_switch_to` and `ret_from_fork`
//! (`arch/arm64/kernel/entry.S:817-858`), `copy_thread`'s kernel-thread
//! part and `tls_thread_switch` (`arch/arm64/kernel/process.c:494-509`,
//! `:528-542`), and `struct cpu_context` (`asm/processor.h:136-150`).
//!
//! We keep the current thread in a static (`task.rs`), not in `SP_EL0` as
//! Linux does; M7 revisits this.

use super::entry::{NO_SYSCALL, PtRegs};
use core::arch::{asm, global_asm};
use core::mem::{offset_of, size_of};

/// The callee-saved registers of a thread that is not running (Linux
/// `struct cpu_context`, `processor.h:136-150`).
#[repr(C)]
pub(crate) struct CpuContext {
    /// `x19`–`x28`.
    pub regs: [u64; 10],
    pub fp: u64,
    pub sp: u64,
    pub pc: u64,
}

impl CpuContext {
    /// A context to be filled by the first switch away from it.
    pub(crate) const fn zero() -> Self {
        CpuContext { regs: [0; 10], fp: 0, sp: 0, pc: 0 }
    }
}

// The assembly walks `CpuContext` in this order with 16-byte steps.
const _: () = assert!(offset_of!(CpuContext, fp) == 10 * 8);
const _: () = assert!(offset_of!(CpuContext, sp) == offset_of!(CpuContext, fp) + 8);
const _: () = assert!(offset_of!(CpuContext, pc) == offset_of!(CpuContext, sp) + 8);

/// PSTATE for EL1 with `SP_EL1` (`uapi/asm/ptrace.h:34`).
const PSR_MODE_EL1H: u64 = 5;
/// The illegal-execution-state bit (`asm/ptrace.h:31`). An `eret` with it
/// set traps, so a kernel thread that returns without an exec cannot run
/// on at a made-up address (`process.c:494-501`).
const PSR_IL_BIT: u64 = 1 << 20;

global_asm!(
    ".text",
    // `__cpu_switch_to(prev, next)` (`cpu_switch_to`, `entry.S:817-844`,
    // without the DAIF, pointer-auth and shadow-call-stack steps: the
    // caller has IRQs masked, and we use neither). Save x19–x29, sp and lr
    // into `prev`, load them from `next`, and return on `next`'s stack to
    // `next`'s lr.
    ".global __cpu_switch_to",
    "__cpu_switch_to:",
    "    mov     x9, sp",
    "    stp     x19, x20, [x0], #16",
    "    stp     x21, x22, [x0], #16",
    "    stp     x23, x24, [x0], #16",
    "    stp     x25, x26, [x0], #16",
    "    stp     x27, x28, [x0], #16",
    "    stp     x29, x9, [x0], #16",
    "    str     lr, [x0]",
    "    ldp     x19, x20, [x1], #16",
    "    ldp     x21, x22, [x1], #16",
    "    ldp     x23, x24, [x1], #16",
    "    ldp     x25, x26, [x1], #16",
    "    ldp     x27, x28, [x1], #16",
    "    ldp     x29, x9, [x1], #16",
    "    ldr     lr, [x1]",
    "    mov     sp, x9",
    "    ret",
    //
    // `ret_from_fork` (`entry.S:850-858`): a new thread's first code.
    // `schedule_tail` finishes the switch that got here. A kernel thread
    // (x19 != 0) runs `x19(x20, x21)`, the trampoline that calls its Rust
    // function; then, or at once for a user thread, do the work before
    // every return to EL0 (`asm_exit_to_user_mode`, `traps.rs`) and leave
    // through `ret_to_user` with the frame at the top of the stack.
    ".global ret_from_fork",
    "ret_from_fork:",
    "    bl      schedule_tail",
    "    cbz     x19, 1f",
    "    mov     x0, x20",
    "    mov     x1, x21",
    "    blr     x19",
    "1:  bl      asm_exit_to_user_mode",
    "    b       ret_to_user",
);

unsafe extern "C" {
    /// The assembly above.
    fn __cpu_switch_to(prev: *mut CpuContext, next: *const CpuContext);
    /// The assembly above: only its address is used.
    static ret_from_fork: u8;
}

/// Saves the running thread's registers in `prev` and continues the thread
/// saved in `next` (Linux `__switch_to`'s end, `process.c:756-776`): a
/// `dsb ish` finishes this CPU's TLB and cache maintenance and makes
/// page-table writes visible to the walker first. It returns when some
/// later switch loads `prev` again.
///
/// # Safety
///
/// - IRQs are masked, and nothing else reads or writes `prev` until a
///   switch loads it again.
/// - The running thread's stack is its own: nothing else writes to it
///   while the thread is stopped. (The IRQ stack, say, is not: the next
///   interrupt would overwrite the stopped thread's frames.)
/// - `next` was saved by an earlier switch, or made by
///   [`kernel_thread_context`], and its thread is not running; its stack is
///   still mapped.
pub(crate) unsafe fn cpu_switch_to(prev: *mut CpuContext, next: *const CpuContext) {
    // SAFETY: a barrier; it changes no memory.
    unsafe { asm!("dsb ish", options(nostack, preserves_flags)) };
    // SAFETY: the caller vouches for both contexts and the masked IRQs.
    // The call follows the C ABI as seen from this thread: when the call
    // returns (after a later switch back), x19–x29, sp and lr hold what
    // they held here, and only caller-saved registers have changed.
    unsafe { __cpu_switch_to(prev, next) }
}

/// Writes a new kernel thread's first frame at the top of its stack, and
/// returns the context that starts it in `ret_from_fork` (Linux
/// `copy_thread` for a kernel thread, `process.c:494-517`): the frame is
/// zero but for `pstate = PSR_MODE_EL1h | PSR_IL_BIT` and `syscallno`, and
/// x19–x21 carry `entry`, `f` and `arg` to `ret_from_fork`.
///
/// # Safety
///
/// `[top - size_of::<PtRegs>(), top)` is mapped, writable, 16-byte aligned
/// at `top`, and used by nothing else.
pub(crate) unsafe fn kernel_thread_context(
    top: u64,
    entry: extern "C" fn(usize, usize),
    f: usize,
    arg: usize,
) -> CpuContext {
    let frame = (top - size_of::<PtRegs>() as u64) as usize as *mut PtRegs;
    let regs = PtRegs {
        regs: [0; 31],
        sp: 0,
        pc: 0,
        pstate: PSR_MODE_EL1H | PSR_IL_BIT,
        orig_x0: 0,
        syscallno: NO_SYSCALL,
    };
    // SAFETY: the caller vouches for the bytes below `top`; `PtRegs` is 288
    // bytes, a multiple of 16, so `frame` is 16-byte aligned too.
    unsafe { frame.write(regs) };
    let mut saved = [0; 10];
    saved[0] = entry as usize as u64;
    saved[1] = f as u64;
    saved[2] = arg as u64;
    // Taking the address of an extern static is safe; we never read through it.
    let pc = (&raw const ret_from_fork) as u64;
    CpuContext { regs: saved, fp: 0, sp: frame as u64, pc }
}

/// Copies the running thread's user frame `parent` to the top of a new
/// stack, with `x0 = 0` (fork's return value in the child), and returns
/// the context that starts the child in `ret_from_fork`: `x19 = 0` marks
/// a user thread, so it goes straight to `ret_to_user` (Linux
/// `copy_thread` for a user task, `process.c:413-521`). The child's user
/// stack pointer is `newsp`, or the parent's if there is none.
///
/// # Safety
///
/// - `[top - size_of::<PtRegs>(), top)` is mapped, writable, 16-byte
///   aligned at `top`, and used by nothing else;
/// - `parent` is a complete user frame that no one writes while this runs.
pub(crate) unsafe fn fork_thread_context(top: u64, parent: *const PtRegs, newsp: Option<u64>) -> CpuContext {
    let frame = task_pt_regs(top);
    // SAFETY: the caller vouches for both frames; they lie on different
    // stacks, so they do not overlap.
    unsafe {
        frame.copy_from_nonoverlapping(parent, 1);
        (*frame).regs[0] = 0;
        if let Some(sp) = newsp {
            (*frame).sp = sp;
        }
    }
    // Taking the address of an extern static is safe; we never read through it.
    let pc = (&raw const ret_from_fork) as u64;
    CpuContext { regs: [0; 10], fp: 0, sp: frame as u64, pc }
}

/// Where a thread's user frame lies: the `PtRegs` at the very top of its
/// kernel stack (Linux `task_pt_regs`, `processor.h:386-387`). Every
/// exception from EL0 builds its frame there, because `SP_EL1` is the
/// stack's top while the thread runs at EL0, and `ret_from_fork` leaves
/// through the frame [`kernel_thread_context`] wrote there.
pub(crate) fn task_pt_regs(top: u64) -> *mut PtRegs {
    (top - size_of::<PtRegs>() as u64) as usize as *mut PtRegs
}

/// Makes `frame` the first frame of a new user program: every register 0,
/// `pc` and `sp` as given, EL0t with nothing masked, no system call; and
/// clears `TPIDR_EL0` (Linux `start_thread`, `processor.h:339-345`, and
/// `tls_thread_flush`, `process.c:253-257`, from `flush_thread`).
///
/// # Safety
///
/// `frame` is [`task_pt_regs`] of the running thread's own stack, and no
/// reference to that frame is live.
pub(crate) unsafe fn start_thread(frame: *mut PtRegs, pc: u64, sp: u64) {
    // SAFETY: the caller vouches that `frame` is the running thread's own
    // user frame, mapped and 16-byte aligned (`PtRegs` is 288 bytes, under
    // a page-aligned top), and that nothing borrows it.
    unsafe { frame.write(PtRegs::user(pc, sp)) };
    write_user_tls(0);
}

/// The user thread pointer, `TPIDR_EL0`, of the running thread.
pub(crate) fn read_user_tls() -> u64 {
    let v: u64;
    // SAFETY: reading TPIDR_EL0 has no side effects and touches no memory.
    unsafe { asm!("mrs {}, tpidr_el0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Sets `TPIDR_EL0`.
pub(crate) fn write_user_tls(v: u64) {
    // SAFETY: TPIDR_EL0 holds nothing the kernel needs (the overflow check
    // uses it as scratch only on its way to a fatal report).
    unsafe { asm!("msr tpidr_el0, {}", in(reg) v, options(nomem, nostack, preserves_flags)) };
}

/// `tls_thread_switch` (`process.c:528-542`) for a native thread: returns
/// the running thread's `TPIDR_EL0`, clears `TPIDRRO_EL0` and loads
/// `next`'s value.
pub(crate) fn tls_thread_switch(next: u64) -> u64 {
    let prev = read_user_tls();
    // SAFETY: TPIDRRO_EL0 is only for 32-bit tasks, which we never run, and
    // the overflow check's scratch; the kernel keeps nothing in it.
    unsafe { asm!("msr tpidrro_el0, xzr", options(nomem, nostack, preserves_flags)) };
    write_user_tls(next);
    prev
}
