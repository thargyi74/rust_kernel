// SPDX-License-Identifier: GPL-2.0-only
//! A program's registers, and what signals do to them: start a handler, go
//! back to where the signal came, and run an interrupted system call again.
//! Linux counterpart: `setup_rt_frame`, `setup_return`, `sys_rt_sigreturn` and
//! `arch_do_signal_or_restart` in `arch/arm64/kernel/signal.c:1132-1701`. The bytes of the
//! frame are in `klib::arch::aarch64::signal`.

use super::entry::{NO_SYSCALL, PtRegs};
use crate::task::{BadFrame, HandlerEntry, SavedState, fp_state};
use crate::uaccess::{UserPtr, copy_from_user, copy_to_user};
use klib::arch::aarch64::signal::{FRAME_SIZE, SigContext, build_frame, frame_address, parse_frame, user_pstate};
use klib::signal::{SigFields, SigInfo};
use klib::uapi::signal::SA_SIGINFO;

/// The size of the `svc` instruction, to run it again.
const SVC_SIZE: u64 = 4;
/// Where `ucontext` is in the signal frame (after `siginfo_t`).
const UCONTEXT: u64 = 128;

/// The registers of the running task's program, as they were when it entered
/// the kernel (the user part of Linux's `struct pt_regs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserRegs {
    regs: [u64; 31],
    sp: u64,
    pc: u64,
    pstate: u64,
}

impl PtRegs {
    /// The user registers in this frame.
    pub(crate) fn user_regs(&self) -> UserRegs {
        UserRegs { regs: self.regs, sp: self.sp, pc: self.pc, pstate: self.pstate }
    }

    /// Replaces the user registers. Of `r.pstate` only the condition flags
    /// count, whatever the caller gives: the task always returns to 64-bit EL0
    /// with nothing masked. The frame is no system call's any more (Linux
    /// `forget_syscall`).
    pub(crate) fn set_user_regs(&mut self, r: &UserRegs) {
        self.regs = r.regs;
        self.sp = r.sp;
        self.pc = r.pc;
        self.pstate = user_pstate(r.pstate);
        self.syscallno = NO_SYSCALL;
    }

    /// The `x0` that the program gave to its system call, or `None` if this
    /// frame is no system call's (Linux `in_syscall`, `asm/ptrace.h`).
    pub(crate) fn interrupted_syscall(&self) -> Option<u64> {
        (self.syscallno != NO_SYSCALL).then_some(self.orig_x0)
    }
}

impl UserRegs {
    /// The next instruction.
    pub fn pc(&self) -> u64 {
        self.pc
    }

    /// The stack pointer.
    pub fn sp(&self) -> u64 {
        self.sp
    }

    /// The register with a system call's result: `x0`.
    pub fn return_value(&self) -> u64 {
        self.regs[0]
    }

    pub fn set_return_value(&mut self, v: u64) {
        self.regs[0] = v;
    }

    /// Makes the program run its system call again: `x0` is `first` as it was
    /// (`interrupted_syscall` gives it), and `pc` is back on the `svc`.
    pub fn restart_syscall(&mut self, first: u64) {
        self.regs[0] = first;
        self.pc = self.pc.wrapping_sub(SVC_SIZE);
    }

    /// The same, but the call is now number `nr` (`setup_restart_syscall`).
    pub fn restart_with(&mut self, first: u64, nr: u64) {
        self.restart_syscall(first);
        self.regs[8] = nr;
    }

    /// Makes the program start a signal handler (`setup_rt_frame`,
    /// `arch/arm64/kernel/signal.c:1481-1581`): these registers and the live FP
    /// state go into a frame on the program's own stack, and the handler
    /// returns to `h.act.restorer`, which calls `rt_sigreturn`. If the frame
    /// cannot be written, the registers stay as they are.
    pub fn enter_handler(&mut self, h: &HandlerEntry<'_>) -> Result<(), BadFrame> {
        let fault_address = match h.info.fields {
            SigFields::Fault { addr } => addr,
            _ => 0,
        };
        let context = SigContext {
            regs: self.regs,
            sp: self.sp,
            pc: self.pc,
            pstate: self.pstate,
            fault_address,
            mask: h.mask,
            fp: fp_state(),
        };
        let frame = frame_address(self.sp).ok_or(BadFrame)?;
        let record = frame + FRAME_SIZE as u64;
        write_frame(frame, record, h.info, &context)?;
        let with_info = h.act.flags & SA_SIGINFO != 0;
        self.regs[0] = u64::from(h.info.signo);
        self.regs[1] = if with_info { frame } else { 0 };
        self.regs[2] = if with_info { frame + UCONTEXT } else { 0 };
        self.regs[29] = record;
        self.regs[30] = h.act.restorer;
        self.sp = frame;
        self.pc = h.act.handler;
        Ok(())
    }

    /// The state in the frame that [`enter_handler`](UserRegs::enter_handler)
    /// wrote, for a program that calls `rt_sigreturn` with these registers. The
    /// program can write anything there, so the whole frame is copied in and
    /// checked; nothing changes here.
    pub fn leave_handler(&self) -> Result<SavedState, BadFrame> {
        if !self.sp.is_multiple_of(16) {
            return Err(BadFrame);
        }
        let mut bytes = [0; FRAME_SIZE];
        copy_from_user(&mut bytes, UserPtr(self.sp)).map_err(|_| BadFrame)?;
        let c = parse_frame(&bytes).map_err(|_| BadFrame)?;
        let regs = UserRegs { regs: c.regs, sp: c.sp, pc: c.pc, pstate: c.pstate };
        Ok(SavedState { regs, fp: c.fp, mask: c.mask })
    }
}

/// Writes the frame to `frame`, and the old `x29` and `x30` to `record`. An
/// error if that is no writable user memory. The check is the user copy's own.
fn write_frame(frame: u64, record: u64, info: &SigInfo, context: &SigContext) -> Result<(), BadFrame> {
    let mut bytes = [0; FRAME_SIZE];
    build_frame(&mut bytes, info, context);
    let mut link = [0; 16];
    link[..8].copy_from_slice(&context.regs[29].to_le_bytes());
    link[8..].copy_from_slice(&context.regs[30].to_le_bytes());
    copy_to_user(UserPtr(frame), &bytes).map_err(|_| BadFrame)?;
    copy_to_user(UserPtr(record), &link).map_err(|_| BadFrame)
}
