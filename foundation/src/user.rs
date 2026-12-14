// SPDX-License-Identifier: GPL-2.0-only
//! User mode: the fixed user window that every program runs in (M3 plan,
//! Decision 2), running a program there at EL0, and the system-call
//! handler slot. Linux counterpart: `start_thread`
//! (`arch/arm64/include/asm/processor.h:339-344`) and `invoke_syscall`'s
//! table (`arch/arm64/kernel/syscall.c:38-55`). User memory is read and
//! written through `crate::uaccess`.
//!
//! One program runs at a time, on the one CPU, until it calls `exit` or a
//! fault kills it; then [`run_user`] returns. M4 replaces this with tasks
//! and per-process address spaces.

use crate::sync::SpinLock;
use crate::{arch, irq};
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use klib::mm::addr::PhysAddr;
use klib::mm::layout::{LinearMap, USER_STACK_SIZE, USER_STACK_TOP, USER_TEXT_BASE, USER_TEXT_SIZE, UserWindow};
use klib::elf::{ElfError, parse};
use klib::exec::{AuxInfo, build_initial_stack};
use klib::mm::layout::TASK_SIZE;
use klib::prandom::XorShift64;
use klib::uapi::errno::ENOSYS;

/// No window yet. No page-aligned address equals it.
const NONE: u64 = u64::MAX;

/// The window's physical pages and the linear map's `PHYS_OFFSET`, written
/// once by `paging_init` when the MMU is on. Plain loads and stores: one
/// writer, one CPU until M7.
static TEXT: AtomicU64 = AtomicU64::new(NONE);
static STACK: AtomicU64 = AtomicU64::new(NONE);
static PHYS_OFFSET: AtomicU64 = AtomicU64::new(NONE);

/// Records where the user window's pages are, once they are mapped, and
/// the linear map through which the kernel reaches them.
pub(crate) fn set_window(w: UserWindow, lm: &LinearMap) {
    STACK.store(w.stack.as_u64(), Relaxed);
    PHYS_OFFSET.store(lm.phys_offset().as_u64(), Relaxed);
    TEXT.store(w.text.as_u64(), Relaxed);
}

/// The user window and the linear map, if `paging_init` has mapped them.
fn window() -> Option<(UserWindow, LinearMap)> {
    let text = TEXT.load(Relaxed);
    if text == NONE {
        return None;
    }
    let w = UserWindow { text: PhysAddr::new(text), stack: PhysAddr::new(STACK.load(Relaxed)) };
    Some((w, LinearMap::new(PhysAddr::new(PHYS_OFFSET.load(Relaxed)))))
}

/// What the system-call handler tells the EL0 path to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyscallAction {
    /// Go back to the program with this value in `x0`.
    Return(i64),
    /// End the program with this exit code.
    Exit(u8),
}

/// The kernel's system-call dispatcher: the number (`x8`) and the six
/// argument registers (`x0`–`x5`).
pub type SyscallHandler = fn(nr: u64, args: [u64; 6]) -> SyscallAction;

/// The installed [`SyscallHandler`] as an address; 0 means none.
static SYSCALL_HANDLER: AtomicUsize = AtomicUsize::new(0);

/// Installs the system-call handler. The kernel does this once, at boot.
///
/// # Panics
///
/// On a second call: the handler is the kernel's one dispatcher.
pub fn set_syscall_handler(h: SyscallHandler) {
    // Plain load and store (M3 plan, Decision 8): one CPU, called at boot.
    if SYSCALL_HANDLER.load(Relaxed) != 0 {
        panic!("set_syscall_handler called twice");
    }
    SYSCALL_HANDLER.store(h as usize, Relaxed);
}

fn syscall_handler() -> Option<SyscallHandler> {
    let addr = SYSCALL_HANDLER.load(Relaxed);
    if addr == 0 {
        return None;
    }
    // SAFETY: a nonzero value was stored only by `set_syscall_handler`, from
    // `h as usize` of a valid `SyscallHandler`, so `addr` is that function's
    // address. A `fn` pointer and `usize` have the same size on this target.
    Some(unsafe { core::mem::transmute::<usize, SyscallHandler>(addr) })
}

/// Runs the installed handler for one system call (from the EL0 sync
/// handler). `run_user` refuses to start without a handler, so there is
/// always one; without it, the call is unknown (`sys_ni_syscall`).
pub(crate) fn invoke_syscall(nr: u64, args: [u64; 6]) -> SyscallAction {
    match syscall_handler() {
        Some(h) => h(nr, args),
        None => SyscallAction::Return(-ENOSYS),
    }
}

/// A fault that killed a user program: the signal it gets, the registers
/// that Linux's report prints, and (through `Display`) the text after
/// `unhandled exception: ` (`arm64_show_signal`, `traps.c:252-254`).
#[derive(Debug, Clone, Copy)]
pub struct UserFault {
    pub signal: u8,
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
            FaultKind::Bad { class } => {
                write!(f, "{class}, ESR 0x{:016x}, Bad EL0 synchronous exception", self.esr)
            }
        }
    }
}

/// How a user program ended.
#[derive(Debug, Clone, Copy)]
pub enum UserExit {
    /// It called `exit` (or `exit_group`) with this code.
    Exited(u8),
    /// A fault killed it.
    Killed(UserFault),
}

/// Why [`run_user`] could not start a program.
#[derive(Debug)]
pub enum UserError {
    /// `paging_init` has not mapped the user window.
    NoWindow,
    /// The file is not an ELF file we can run (`klib::elf::parse`).
    BadElf(ElfError),
    /// A segment is writable or lies outside the window's text part: the
    /// window runs only read-only programs (M3; M4 Task 13 lifts this).
    Unsupported,
    /// The arguments do not fit on the window's stack.
    ArgsTooBig,
    /// [`set_syscall_handler`] has not run.
    NoSyscallHandler,
    /// A program is already running: `run_user` was called from inside a
    /// run (a system-call or interrupt handler), or while a process's
    /// table is loaded. There is one kernel context and one window, so
    /// runs go one after the other.
    Busy,
}

/// Whether a program is running. Read and written only with interrupts
/// masked, on the only CPU, so a plain load and store are enough (M3 plan,
/// Decision 8).
static RUNNING: AtomicBool = AtomicBool::new(false);

/// How the running program ended, filled by the EL0 sync handler.
static USER_EXIT: SpinLock<Option<UserExit>> = SpinLock::new(None);

/// Records how the running program ended (from the EL0 sync handler, just
/// before it ends the run). The MMU is on: a program is running.
pub(crate) fn end_run(how: UserExit) {
    *USER_EXIT.lock() = Some(how);
}

/// Loads the ELF file `file` into the user window, builds its initial
/// stack with `argv` (and `filename = argv[0]`, no environment) at
/// `USER_STACK_TOP`, and runs it at EL0 from `e_entry`, until it exits or a
/// fault kills it. Each segment, and the entry point, must be read-only
/// and inside the window's text part (`Unsupported` otherwise); the rest of the window is cleared.
/// Interrupts are masked in the kernel for the whole run (the program
/// itself runs with them on). A call while a program runs is refused with
/// `Busy`.
pub fn run_user(file: &[u8], argv: &[&[u8]]) -> Result<UserExit, UserError> {
    if syscall_handler().is_none() {
        return Err(UserError::NoSyscallHandler);
    }
    let (w, lm) = window().ok_or(UserError::NoWindow)?;
    let elf = parse(file, TASK_SIZE).map_err(UserError::BadElf)?;
    let text_end = USER_TEXT_BASE + USER_TEXT_SIZE;
    let outside = |s: &klib::elf::LoadSegment| s.vaddr < USER_TEXT_BASE || s.vaddr + s.memsz > text_end;
    let entry_outside = !(USER_TEXT_BASE..text_end).contains(&elf.entry);
    if entry_outside || elf.segments.iter().any(|s| s.prot.write || outside(s)) {
        return Err(UserError::Unsupported);
    }
    // `AT_RANDOM`'s bytes. Nothing depends on them yet; the counter makes
    // them differ from run to run.
    let mut rng = XorShift64::new(crate::time::read_counter() | 1);
    let mut random = [0u8; 16];
    random[..8].copy_from_slice(&rng.next_u64().to_le_bytes());
    random[8..].copy_from_slice(&rng.next_u64().to_le_bytes());
    let aux = AuxInfo { phdr: elf.phdr_addr, phnum: u64::from(elf.phnum), entry: elf.entry };
    let filename = argv.first().copied().unwrap_or(b"");
    let stack_image = build_initial_stack(USER_STACK_TOP, USER_STACK_SIZE, filename, argv, &[], &aux, &random)
        .map_err(|_| UserError::ArgsTooBig)?;

    // With interrupts masked, no handler can start a run between the check
    // and the store.
    let flags = irq::local_irq_save();
    // A process's table in `TTBR0` means a program runs as a process, and
    // its table does not map the window: refuse, as for a nested run.
    if RUNNING.load(Relaxed) || crate::mm::user_pt::user_table_loaded() {
        irq::local_irq_restore(flags);
        return Err(UserError::Busy);
    }
    RUNNING.store(true, Relaxed);
    let text = lm.phys_to_virt(w.text).as_u64();
    let stack = lm.phys_to_virt(w.stack).as_u64();
    // SAFETY: the window's pages were reserved in the boot memblock for the
    // window alone (`paging_init`), and the linear map covers them read-write
    // now that the MMU is on (`window` is `Some` only then). `RUNNING` was
    // false and is now ours, with interrupts masked: no program is running
    // and none can start, so nothing else uses the pages, and no reference
    // to them exists.
    let (text_pages, stack_pages) = unsafe {
        (
            core::slice::from_raw_parts_mut(text as usize as *mut u8, USER_TEXT_SIZE as usize),
            core::slice::from_raw_parts_mut(stack as usize as *mut u8, USER_STACK_SIZE as usize),
        )
    };
    text_pages.fill(0);
    for seg in &elf.segments {
        // `parse` checked `offset + filesz` against the file, `filesz <=
        // memsz`, and the check above keeps `[vaddr, vaddr + memsz)` inside
        // the text part; the bytes past `filesz` stay zero.
        let at = (seg.vaddr - USER_TEXT_BASE) as usize;
        let bytes = &file[seg.offset as usize..(seg.offset + seg.filesz) as usize];
        text_pages[at..at + bytes.len()].copy_from_slice(bytes);
    }
    stack_pages.fill(0);
    let sp_offset = (stack_image.sp - (USER_STACK_TOP - USER_STACK_SIZE)) as usize;
    stack_pages[sp_offset..].copy_from_slice(&stack_image.bytes);
    // The new code was written as data; make instruction fetch see it.
    arch::sync_icache(text, USER_TEXT_SIZE);

    *USER_EXIT.lock() = None;
    // SAFETY: no other run is in progress (`RUNNING`, above), interrupts are
    // masked until `local_irq_restore` below, and the window is mapped for
    // EL0 (`window` is `Some`), with the entry point inside the text part
    // (checked above), the new `sp` inside the stack part
    // (`build_initial_stack` stays within `USER_STACK_SIZE` below
    // `USER_STACK_TOP`), and the program just copied in.
    unsafe { arch::enter_user(elf.entry, stack_image.sp) };
    let how = USER_EXIT.lock().take();
    RUNNING.store(false, Relaxed);
    irq::local_irq_restore(flags);
    match how {
        Some(how) => Ok(how),
        None => panic!("run_user: the program ended without an exit"),
    }
}
