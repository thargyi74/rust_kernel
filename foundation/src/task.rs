// SPDX-License-Identifier: GPL-2.0-only
//! Threads: each has its own kernel stack, its saved registers and its
//! user thread pointer, and [`switch_to`] moves the CPU from one to the
//! next. Linux counterpart: the `thread_struct` part of `struct
//! task_struct` (`asm/processor.h:152-176`), `kernel_thread` and
//! `copy_thread` (`kernel/fork.c`, `arch/arm64/kernel/process.c:440-517`),
//! `__switch_to` (`process.c:730-778`) and `schedule_tail` →
//! `finish_task_switch` (`kernel/sched/core.c`). The FP/SIMD registers
//! follow `fpsimd_thread_switch` (`arch/arm64/kernel/fpsimd.c:1580-1609`),
//! but are loaded at once, not at the return to user mode (M6 plan,
//! Decision 6).
//!
//! `foundation` owns the running thread's `Arc` (M4 plan, Decision 7):
//! [`CURRENT`] holds one strong count of it, made by `Arc::into_raw`. A
//! switch moves that count into [`LAST`] and puts `next`'s in `CURRENT`;
//! the thread that runs next drops `LAST`, once the switch has saved the
//! old thread's registers. Each CPU has its own two, and only its own
//! `switch_to` and `schedule_tail` write them, with IRQs masked, so plain
//! loads and stores are enough. Before a CPU starts, the boot CPU puts its
//! idle thread into its `CURRENT` ([`set_idle`]).
//!
//! A thread may run on one CPU after the other. `on_cpu` says whether one
//! still uses its stack and its registers: [`switch_to`] sets it, and panics
//! if it is set already; the next thread clears it, once the switch is over
//! (Linux `prepare_task` and `finish_task`, `core.c:5088-5113`). So a mistake
//! of the scheduler is a panic, and never two CPUs on one stack.

use crate::arch::{self, CpuContext, PtRegs};
use crate::mm::kstack::KernelStack;
use crate::per_cpu;
use crate::smp::PerCpu;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{
    AtomicBool, AtomicPtr, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use klib::arch::native::fp::FpState;
use klib::signal::{SigAction, SigInfo, SigSet};

pub use crate::arch::UserRegs;

/// Where a thread's kernel stack is.
enum Stack {
    /// The boot stack in the image: the thread [`init_idle`] makes.
    Boot,
    /// A vmapped stack, freed with the thread.
    Kernel(KernelStack),
    /// The same for an idle thread ([`idle_thread`]). Its CPU starts on it,
    /// and there is never a user frame at its top.
    Idle(KernelStack),
}

/// A kernel thread: what the CPU needs to stop it and run it again.
pub struct Thread {
    stack: Stack,
    /// The callee-saved registers, sp and pc, while the thread is not
    /// running. Only `switch_to` reads or writes them.
    context: UnsafeCell<CpuContext>,
    /// `TPIDR_EL0` while the thread is not running. While it runs, the
    /// register holds the value.
    tls: AtomicU64,
    /// The FP/SIMD registers while the thread is not running, if `user` is
    /// set. Only `switch_to` reads or writes them.
    fp: UnsafeCell<FpState>,
    /// Whether the thread has a user half, whose FP/SIMD registers must be
    /// kept. A kernel thread never touches them, so a switch to or from one
    /// leaves them alone. Set by the thread itself or before it runs.
    user: AtomicBool,
    /// A CPU runs the thread, or has not saved its registers yet. Set by the
    /// switch to it, cleared after the switch away from it. The boot thread
    /// and the idle threads start with it: they never wait for a first switch.
    on_cpu: AtomicBool,
}

// SAFETY: the only shared state behind `&Thread` that is not atomic is
// `context` and `fp`. Only `switch_to` touches them, through raw pointers:
// it writes the running thread's and reads the next one's, with IRQs masked.
// It touches them only between the swap that sets `on_cpu` and the store that
// clears it. One CPU at a time gets through that swap, and it sees what the
// CPU before it has saved: `Acquire` in the swap, `Release` in the store. The
// first values are written before the thread is an `Arc`, so before another
// CPU can know it. `KernelStack` and `Stack::Boot` hold only addresses and
// the stack's pages, which `&Thread` methods only read.
unsafe impl Sync for Thread {}

impl Thread {
    /// A thread with no user half, that does not run. An idle thread runs from
    /// the start: its CPU starts on it, and it has no saved registers.
    fn new(stack: Stack, context: CpuContext) -> Thread {
        let runs = !matches!(stack, Stack::Kernel(_));
        Thread {
            stack,
            context: UnsafeCell::new(context),
            tls: AtomicU64::new(0),
            fp: UnsafeCell::new(FpState::INITIAL),
            user: AtomicBool::new(false),
            on_cpu: AtomicBool::new(runs),
        }
    }

    /// Whether a CPU still uses the thread's stack and registers (Linux
    /// `task_struct::on_cpu`). `Acquire`: after a `false`, this CPU sees all
    /// that the other one has saved.
    pub fn on_cpu(&self) -> bool {
        self.on_cpu.load(Acquire)
    }

    /// The stack as `(bottom, top)`.
    pub fn stack_range(&self) -> (u64, u64) {
        match &self.stack {
            Stack::Boot => {
                let s = arch::image_layout().stack;
                (arch::image_to_virt(s.start()), arch::image_to_virt(s.end()))
            }
            Stack::Kernel(k) | Stack::Idle(k) => (k.bottom(), k.top()),
        }
    }

    /// Bytes at the bottom of the stack never used so far.
    pub fn stack_unused(&self) -> u64 {
        match &self.stack {
            Stack::Boot => crate::mm::boot_stack_unused(),
            Stack::Kernel(k) | Stack::Idle(k) => k.unused_bytes(),
        }
    }
}

/// The thread that each CPU runs; null before [`init_idle`].
static CURRENT: PerCpu<AtomicPtr<Thread>> = per_cpu!(AtomicPtr::new(ptr::null_mut()));
/// The thread that just switched away on each CPU, until the next thread
/// drops it.
static LAST: PerCpu<AtomicPtr<Thread>> = per_cpu!(AtomicPtr::new(ptr::null_mut()));

/// Makes the boot code a [`Thread`] on the boot stack, and the current one
/// (Linux `init_idle(current, ...)` from `sched_init`). Needs the heap.
///
/// # Panics
///
/// On a second call.
pub fn init_idle() {
    if !CURRENT.this().load(Relaxed).is_null() {
        panic!("init_idle called twice");
    }
    let idle = Arc::new(Thread::new(Stack::Boot, CpuContext::zero()));
    CURRENT.this().store(Arc::into_raw(idle).cast_mut(), Relaxed);
}

/// The idle thread of a CPU that is about to start (Linux `fork_idle`): a
/// kernel stack, and no saved registers, because `foundation::smp::cpu_up`
/// starts the CPU on it. It is only for `cpu_up`: [`switch_to`] panics for it
/// until that CPU has run it. `None` if no kernel stack is left.
pub fn idle_thread() -> Option<Arc<Thread>> {
    Some(Arc::new(Thread::new(Stack::Idle(KernelStack::new()?), CpuContext::zero())))
}

/// Makes `idle` the running thread of `cpu`, which has not started yet, and
/// returns the top of its stack. `CURRENT` keeps it alive from now on, also
/// if the CPU never comes.
///
/// # Panics
///
/// If `idle` is not from [`idle_thread`] or belongs to a CPU already, or if
/// `cpu` has a running thread.
pub(crate) fn set_idle(cpu: usize, idle: Arc<Thread>) -> u64 {
    let Stack::Idle(stack) = &idle.stack else {
        panic!("set_idle: not an idle thread");
    };
    if CURRENT.iter().any(|p| ptr::eq(p.load(Relaxed), Arc::as_ptr(&idle))) {
        panic!("set_idle: the idle thread of another CPU");
    }
    if !CURRENT.of(cpu).load(Relaxed).is_null() {
        panic!("set_idle: CPU {cpu} runs a thread already");
    }
    let top = stack.top();
    CURRENT.of(cpu).store(Arc::into_raw(idle).cast_mut(), Relaxed);
    top
}

/// The running thread.
///
/// # Panics
///
/// Before [`init_idle`].
pub fn current() -> Arc<Thread> {
    let p = CURRENT.this().load(Relaxed);
    if p.is_null() {
        panic!("task::current before init_idle");
    }
    // SAFETY: `p` came from `Arc::into_raw`, and `CURRENT` owns one strong
    // count of it. Only `switch_to` moves that count, and only from the
    // running thread, which is this code; so the thread is alive here.
    // Adding a count first gives the new `Arc` its own.
    unsafe {
        Arc::increment_strong_count(p);
        Arc::from_raw(p)
    }
}

/// A new kernel thread that will run `f(arg)` on its own stack, the first
/// time a switch reaches it, with IRQs on. `None` if no kernel stack is
/// left. If `f` returns, the thread's `eret` traps (M4 plan, Decision 14).
pub fn kernel_thread(f: fn(usize), arg: usize) -> Option<Arc<Thread>> {
    let stack = KernelStack::new()?;
    // SAFETY: the frame goes at the top of a stack just made: mapped
    // read-write, `THREAD_SIZE` long, its top page-aligned, and used by
    // nothing else.
    let context = unsafe { arch::kernel_thread_context(stack.top(), kernel_thread_start, f as usize, arg) };
    Some(Arc::new(Thread::new(Stack::Kernel(stack), context)))
}

/// A copy of the running thread for `fork` (Linux `copy_thread`,
/// `process.c:413-521`): a new stack whose user frame is a copy of the
/// running thread's, with `x0 = 0`, so the child returns 0 from the
/// system call; it starts in `ret_from_fork` and goes straight back to
/// user mode, with its user stack at `newsp` if there is one. Its user thread
/// pointer is the live `TPIDR_EL0`, and its FP/SIMD registers are the live
/// ones (`arch_dup_task_struct`). `None` if no kernel stack is left.
///
/// # Panics
///
/// On the idle thread, which has no user frame.
pub fn fork_thread(newsp: Option<u64>) -> Option<Arc<Thread>> {
    let parent = current_frame();
    let stack = KernelStack::new()?;
    // SAFETY: the new frame goes at the top of a stack just made: mapped
    // read-write, `THREAD_SIZE` long, its top page-aligned, and used by
    // nothing else. `parent` is the running thread's user frame: complete
    // (the EL0 stub built it), and only read here; the EL0 handlers hold
    // it only as a raw pointer while a kernel hook runs.
    let context = unsafe { arch::fork_thread_context(stack.top(), parent, newsp) };
    let mut child = Thread::new(Stack::Kernel(stack), context);
    child.tls = AtomicU64::new(arch::read_user_tls());
    child.fp = UnsafeCell::new(fp_state());
    child.user = AtomicBool::new(true);
    Some(Arc::new(child))
}

/// What `ret_from_fork` calls for a kernel thread: `f(arg)`. The thread
/// function is a Rust `fn`, whose ABI is not the C one the assembly uses,
/// so the assembly calls this instead.
extern "C" fn kernel_thread_start(f: usize, arg: usize) {
    // SAFETY: `f` is `f as usize` of a `fn(usize)`, stored by
    // `kernel_thread` in the context and carried here by `ret_from_fork`
    // unchanged. A `fn` pointer and `usize` have the same size on this
    // target.
    let f = unsafe { core::mem::transmute::<usize, fn(usize)>(f) };
    f(arg)
}

/// Stops the running thread and runs `next`, which continues where it
/// last stopped (or starts, if new). Returns when a later switch comes
/// back to this thread. Linux `context_switch` → `__switch_to`
/// (`process.c:730-778`): the FP/SIMD and TLS switch, then `cpu_switch_to`.
///
/// # Panics
///
/// If IRQs are not masked, if it runs on the IRQ stack (from an interrupt
/// handler; Linux's `schedule_debug` → `__schedule_bug`), before
/// [`init_idle`], or if another CPU still uses `next`.
pub fn switch_to(next: Arc<Thread>) {
    if !arch::irqs_disabled() {
        panic!("switch_to with IRQs on");
    }
    // Every interrupt handler runs on its CPU's IRQ stack. A thread stopped
    // there would leave its frames for the next interrupt to overwrite.
    // Before `irq::init` the range is empty, and handlers run on the
    // thread's own stack; `init_idle` comes later, so no switch is
    // possible then.
    let (irq_bottom, irq_top) = crate::irq::irq_stack();
    if (irq_bottom..irq_top).contains(&arch::current_sp()) {
        panic!("BUG: scheduling while atomic: switch_to from an interrupt handler");
    }
    let prev = CURRENT.this().load(Relaxed);
    if prev.is_null() {
        panic!("switch_to before init_idle");
    }
    if ptr::eq(prev, Arc::as_ptr(&next)) {
        return;
    }
    if !LAST.this().load(Relaxed).is_null() {
        panic!("switch_to: the last switch was never finished");
    }
    let next = Arc::into_raw(next);
    // SAFETY: `CURRENT`'s count keeps `prev` alive, and the count just
    // taken from `next` keeps `next` alive.
    let (prev_t, next_t) = unsafe { (&*prev, &*next) };
    // Before anything else of `next` is read (Linux `prepare_task`). From here
    // on it is this CPU's. Acquire: with it come the registers that the last
    // CPU has saved.
    if next_t.on_cpu.swap(true, Acquire) {
        panic!("BUG: switch_to: another CPU still uses the next thread");
    }
    if prev_t.user.load(Relaxed) {
        // SAFETY: IRQs are masked, and `prev` is this CPU's running
        // thread, so nothing else uses its `fp`: it is read only when a
        // later switch loads it. An `FpState` is 16-byte aligned.
        unsafe { arch::fpsimd_save_state(prev_t.fp.get()) };
    }
    if next_t.user.load(Relaxed) {
        // SAFETY: as above, and `next` does not run: the swap has made it
        // this CPU's. The kernel keeps nothing in the registers, and `prev`'s
        // values were just saved, if it has any.
        unsafe { arch::fpsimd_load_state(next_t.fp.get()) };
    }
    prev_t.tls.store(arch::tls_thread_switch(next_t.tls.load(Relaxed)), Relaxed);
    LAST.this().store(prev, Relaxed);
    CURRENT.this().store(next.cast_mut(), Relaxed);
    // SAFETY: IRQs are masked (checked above). `prev` is this CPU's running
    // thread, and its `on_cpu` is set until `finish_task_switch`, so only
    // this switch writes its context, and no CPU reads it before that. Its
    // saved `sp` lies on its own stack, which no other code uses while it is
    // stopped: not the IRQ stack (checked above), and no other thread runs on
    // it. `next` did not run on any CPU (the swap), so its context was saved
    // by an earlier switch, or made by `kernel_thread` or `fork_thread`; an
    // idle thread that has never run has none, but has `on_cpu` set. Its
    // stack stays mapped while its `Thread` lives, which `CURRENT` now
    // ensures.
    unsafe { arch::cpu_switch_to(prev_t.context.get(), next_t.context.get()) };
    finish_task_switch();
}

/// Lets go of the thread that switched away to get here (Linux
/// `finish_task_switch` → `finish_task`, `put_task_struct_rcu_user`). Its
/// registers are saved by now, so another CPU may run it, and if this was the
/// last count of it, its stack goes with it. The slot is this CPU's now,
/// which need not be the CPU where this thread once stopped. Then the kernel
/// does its part.
fn finish_task_switch() {
    let slot = LAST.this();
    let last = slot.load(Relaxed);
    slot.store(ptr::null_mut(), Relaxed);
    if !last.is_null() {
        // SAFETY: `last` is the count that `CURRENT` held for the thread
        // that switched away; `switch_to` moved it here, unchanged.
        let last = unsafe { Arc::from_raw(last) };
        // The last use of its stack and its registers was before this.
        // Release: who sees `false` sees them saved.
        last.on_cpu.store(false, Release);
        drop(last);
    }
    crate::user::finish_switch();
}

/// A new thread's first Rust code, from `ret_from_fork` (Linux
/// `schedule_tail`, `core.c`): finish the switch, then turn IRQs on, as
/// `finish_task_switch`'s run-queue unlock does in Linux.
#[unsafe(no_mangle)]
extern "C" fn schedule_tail() {
    finish_task_switch();
    arch::local_irq_enable();
}

/// The running thread's user frame: the `PtRegs` at the top of its kernel
/// stack (Linux `current_pt_regs`). The EL0 handlers and `ret_from_fork`
/// use the same frame, so they hold it only as a raw pointer across a
/// kernel hook (M4 plan, Global Constraints).
///
/// # Panics
///
/// On an idle thread, whose stack has no user frame, and before
/// [`init_idle`].
pub(crate) fn current_frame() -> *mut PtRegs {
    let p = CURRENT.this().load(Relaxed);
    if p.is_null() {
        panic!("task::current_frame before init_idle");
    }
    // SAFETY: `CURRENT`'s count keeps the running thread alive; this only
    // reads where its stack is.
    match &unsafe { &*p }.stack {
        Stack::Boot | Stack::Idle(_) => panic!("task::current_frame on the idle thread"),
        Stack::Kernel(k) => arch::task_pt_regs(k.top()),
    }
}

/// Makes the running thread start a new user program at `pc`, with its
/// user stack at `sp`, when it next returns to user mode: its user frame
/// is rewritten (every register 0, EL0t, no system call), and `TPIDR_EL0`
/// and the FP/SIMD registers are cleared (Linux `start_thread`,
/// `processor.h:339-345`, and `fpsimd_flush_thread`, `fpsimd.c:1649-1692`).
/// From now on the thread has a user half. Exec calls it after the point of
/// no return.
///
/// # Panics
///
/// On the idle thread.
pub fn start_thread(pc: u64, sp: u64) {
    let frame = current_frame();
    // SAFETY: `frame` is the running thread's own user frame
    // (`current_frame`). No reference to it is live: the EL0 handlers hold
    // the frame only as a raw pointer while a kernel hook runs, and a new
    // kernel thread's frame is read only by `ret_to_user`, after its
    // function returns.
    unsafe { arch::start_thread(frame, pc, sp) };
    set_fp_state(&FpState::INITIAL);
    current().user.store(true, Relaxed);
}

/// What a signal handler needs to start ([`UserRegs::enter_handler`]).
pub struct HandlerEntry<'a> {
    pub info: &'a SigInfo,
    pub act: &'a SigAction,
    /// The signals that are blocked again after the handler.
    pub mask: SigSet,
}

/// What `rt_sigreturn` brings back ([`UserRegs::leave_handler`]).
pub struct SavedState {
    pub regs: UserRegs,
    pub fp: FpState,
    /// The signals that were blocked.
    pub mask: SigSet,
}

/// There is no room for a signal frame, or no good one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadFrame;

/// The running task's user registers: what it goes on with when it returns
/// to user mode.
///
/// # Panics
///
/// On the idle thread, as [`current_frame`].
pub fn user_regs() -> UserRegs {
    let frame = current_frame();
    // SAFETY: `frame` is the running thread's own user frame, initialised
    // when the thread was made or at its last entry from EL0. Nobody else
    // writes it: the EL0 handlers hold it only as a raw pointer while a
    // kernel hook runs. The reference ends with this function.
    unsafe { &*frame }.user_regs()
}

/// What [`UserRegs::restart_syscall`] needs to repeat the system call that the
/// running task is in or leaves (on ARM64 the original `x0`). `None` if it
/// entered the kernel in another way, or if [`set_user_regs`] or
/// [`start_thread`] has replaced its registers since (Linux `in_syscall`,
/// `asm/ptrace.h`).
///
/// # Panics
///
/// On the idle thread, as [`current_frame`].
pub fn interrupted_syscall() -> Option<u64> {
    let frame = current_frame();
    // SAFETY: as in `user_regs`.
    unsafe { &*frame }.interrupted_syscall()
}

/// Replaces the running task's user registers. Whatever flags the caller
/// gives, the task always returns to user mode with interrupts on. The frame
/// is no system call's any more, so no call is restarted a second time (Linux
/// `forget_syscall`).
///
/// # Panics
///
/// On the idle thread, as [`current_frame`].
pub fn set_user_regs(r: &UserRegs) {
    let frame = current_frame();
    // SAFETY: as in `user_regs`, and no other reference to the frame lives:
    // `user_regs` and `interrupted_syscall` return copies.
    unsafe { &mut *frame }.set_user_regs(r);
}

/// The running task's live FP/SIMD registers (Linux
/// `fpsimd_preserve_current_state`, `fpsimd.c:1698-1706`). A kernel thread
/// has none: it gets what the last user task left.
pub fn fp_state() -> FpState {
    let mut s = FpState::INITIAL;
    // SAFETY: `s` is a local `FpState`, aligned and borrowed by nobody else.
    unsafe { arch::fpsimd_save_state(&mut s) };
    s
}

/// Sets the running task's live FP/SIMD registers. The values matter only
/// to user mode: the kernel is built soft-float and never computes with
/// them, whatever `FPCR` says.
pub fn set_fp_state(s: &FpState) {
    // SAFETY: `s` is a live `&FpState`, so readable, aligned and not
    // written during the call. No kernel code keeps a value in the
    // registers it changes.
    unsafe { arch::fpsimd_load_state(s) };
}

/// The running thread's user thread pointer, `TPIDR_EL0`.
pub fn user_tls() -> u64 {
    arch::read_user_tls()
}

/// Sets the running thread's user thread pointer, `TPIDR_EL0`.
pub fn set_user_tls(v: u64) {
    arch::write_user_tls(v)
}

/// The running thread's stack as `(bottom, top)`, or `None` before
/// [`init_idle`], for the bad-stack report. It takes no lock and changes
/// no count, so it is safe on the overflow stack.
pub(crate) fn current_stack_range_unlocked() -> Option<(u64, u64)> {
    let p = CURRENT.this().load(Relaxed);
    if p.is_null() {
        return None;
    }
    // SAFETY: `CURRENT`'s count keeps the running thread alive; this only
    // reads its stack's bounds.
    Some(unsafe { &*p }.stack_range())
}
