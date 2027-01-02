// SPDX-License-Identifier: GPL-2.0-only
//! The bytes of the signal frame: what the kernel writes to the user stack
//! before a handler runs, and reads back in `rt_sigreturn`. Linux
//! counterpart: `arch/arm64/kernel/signal.c`, with the layouts of
//! `include/uapi/asm-generic/siginfo.h`,
//! `arch/arm64/include/uapi/asm/ucontext.h` and `sigcontext.h`.
//!
//! The frame lies in user memory, so a program can forge every byte of it.
//! `parse_frame` checks all of it before the caller changes any register.

use super::fp::FpState;
use crate::signal::{SigFields, SigInfo, SigSet};

/// `struct rt_sigframe`: `siginfo`, then `ucontext`.
pub const FRAME_SIZE: usize = 4688;
/// The old `x29` and `x30`, right above the frame (Linux `struct
/// frame_record`), so that a debugger can walk past the handler.
pub const RECORD_SIZE: u64 = 16;

// Offsets in the frame.
const SS_FLAGS: usize = 152;
const SIGMASK: usize = 168;
const FAULT_ADDRESS: usize = 304;
const REGS: usize = 312;
const SP: usize = 560;
const PC: usize = 568;
const PSTATE: usize = 576;
/// The records (`sigcontext.__reserved`), up to the end of the frame.
const RECORDS: usize = 592;

/// `uc_stack.ss_flags`: there is no alternate stack.
const SS_DISABLE: u32 = 2;

// A record starts with its type and its size (`struct _aarch64_ctx`). An
// empty one ends the list.
const HEAD_SIZE: usize = 8;
const FPSIMD_MAGIC: u32 = 0x4650_8001;
const FPSIMD_SIZE: usize = 0x210;
const ESR_MAGIC: u32 = 0x4553_5201;
/// Every record starts at a multiple of this.
const RECORD_ALIGN: usize = 16;

// Offsets in the FP record: here the two control registers come first.
const FPSR: usize = 8;
const FPCR: usize = 12;
const VREGS: usize = 16;

const PSR_MODE_MASK: u64 = 0x0f;
const PSR_MODE32_BIT: u64 = 0x10;
/// `D`, `A`, `I` and `F`: exceptions masked.
const PSR_DAIF: u64 = 0x3c0;
const PSR_NZCV: u64 = 0xf000_0000;

/// The state of a program at the moment a signal interrupts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigContext {
    pub regs: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    pub pstate: u64,
    pub fault_address: u64,
    /// The signals that were blocked.
    pub mask: SigSet,
    pub fp: FpState,
}

/// Why a frame is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// `pstate` asks for something else than 64-bit EL0 with nothing masked.
    Pstate,
    /// An unknown record, or one with a wrong size.
    BadRecord,
    DuplicateFp,
    NoFp,
    /// The records fill the whole area, and no empty one ends them.
    NoEnd,
}

/// The only `pstate` a program can have: EL0, 64-bit, nothing masked. Its
/// condition flags are its own.
pub const fn user_pstate(p: u64) -> u64 {
    p & PSR_NZCV
}

/// Where the frame goes for a program whose stack pointer is `sp`
/// (`get_sigframe`, `arch/arm64/kernel/signal.c:1410-1436`), 16-byte aligned.
/// The frame record is at the result plus `FRAME_SIZE`. `None` if the
/// address space has no room below `sp`. The caller still has to check that
/// it is user memory.
pub fn frame_address(sp: u64) -> Option<u64> {
    let record = sp.checked_sub(RECORD_SIZE)? & !15;
    record.checked_sub(FRAME_SIZE as u64)
}

fn put(out: &mut [u8], at: usize, bytes: &[u8]) {
    out[at..at + bytes.len()].copy_from_slice(bytes);
}

fn get<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    core::array::from_fn(|i| b[at + i])
}

fn get_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(get(b, at))
}

fn get_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(get(b, at))
}

/// `siginfo_t` as a program sees it (`siginfo.h:36-147`). What `info` does
/// not say is 0.
pub fn siginfo_bytes(info: &SigInfo) -> [u8; 128] {
    let mut b = [0; 128];
    put(&mut b, 0, &u32::from(info.signo).to_le_bytes());
    put(&mut b, 8, &info.code.to_le_bytes());
    match info.fields {
        SigFields::None => {}
        SigFields::Kill { pid, uid } => {
            put(&mut b, 16, &pid.to_le_bytes());
            put(&mut b, 20, &uid.to_le_bytes());
        }
        SigFields::Fault { addr } => put(&mut b, 16, &addr.to_le_bytes()),
        SigFields::Chld { pid, uid, status } => {
            put(&mut b, 16, &pid.to_le_bytes());
            put(&mut b, 20, &uid.to_le_bytes());
            put(&mut b, 24, &status.to_le_bytes());
        }
    }
    b
}

/// Fill `out` with the frame (`setup_sigframe`,
/// `arch/arm64/kernel/signal.c:1277`). Every byte is written, so nothing that
/// was in `out` reaches the program.
pub fn build_frame(out: &mut [u8; FRAME_SIZE], info: &SigInfo, ctx: &SigContext) {
    out.fill(0);
    put(out, 0, &siginfo_bytes(info));
    put(out, SS_FLAGS, &SS_DISABLE.to_le_bytes());
    put(out, SIGMASK, &ctx.mask.0.to_le_bytes());
    put(out, FAULT_ADDRESS, &ctx.fault_address.to_le_bytes());
    for (i, reg) in ctx.regs.iter().enumerate() {
        put(out, REGS + 8 * i, &reg.to_le_bytes());
    }
    put(out, SP, &ctx.sp.to_le_bytes());
    put(out, PC, &ctx.pc.to_le_bytes());
    put(out, PSTATE, &ctx.pstate.to_le_bytes());

    // The FP record. The zeros after it are the end record.
    let fp = &mut out[RECORDS..RECORDS + FPSIMD_SIZE];
    put(fp, 0, &FPSIMD_MAGIC.to_le_bytes());
    put(fp, 4, &(FPSIMD_SIZE as u32).to_le_bytes());
    put(fp, FPSR, &ctx.fp.fpsr.to_le_bytes());
    put(fp, FPCR, &ctx.fp.fpcr.to_le_bytes());
    for (i, vreg) in ctx.fp.vregs.iter().enumerate() {
        put(fp, VREGS + 16 * i, &vreg.to_le_bytes());
    }
}

/// Check a frame and read the state from it (`restore_sigframe` and
/// `parse_user_sigframe`, `arch/arm64/kernel/signal.c:1019-1078`,
/// `:791-1017`; `valid_native_regs`, `arch/arm64/kernel/ptrace.c:2548-2564`).
/// The result never asks for more than EL0, and its mask never holds
/// `SIGKILL` or `SIGSTOP`.
pub fn parse_frame(frame: &[u8; FRAME_SIZE]) -> Result<SigContext, FrameError> {
    let pstate = get_u64(frame, PSTATE);
    if pstate & (PSR_MODE_MASK | PSR_MODE32_BIT | PSR_DAIF) != 0 {
        return Err(FrameError::Pstate);
    }
    Ok(SigContext {
        regs: core::array::from_fn(|i| get_u64(frame, REGS + 8 * i)),
        sp: get_u64(frame, SP),
        pc: get_u64(frame, PC),
        pstate: user_pstate(pstate),
        fault_address: get_u64(frame, FAULT_ADDRESS),
        mask: SigSet(get_u64(frame, SIGMASK)).minus(SigSet::KERNEL_ONLY),
        fp: parse_records(&frame[RECORDS..])?,
    })
}

/// Walk the records up to the empty one, and read the FP record.
fn parse_records(mut area: &[u8]) -> Result<FpState, FrameError> {
    let mut fp = None;
    loop {
        if area.len() < HEAD_SIZE {
            return Err(FrameError::NoEnd);
        }
        let (magic, size) = (get_u32(area, 0), get_u32(area, 4) as usize);
        if magic == 0 {
            return if size == 0 { fp.ok_or(FrameError::NoFp) } else { Err(FrameError::BadRecord) };
        }
        if size < RECORD_ALIGN || !size.is_multiple_of(RECORD_ALIGN) || size > area.len() {
            return Err(FrameError::BadRecord);
        }
        let (record, rest) = area.split_at(size);
        match magic {
            FPSIMD_MAGIC if size != FPSIMD_SIZE => return Err(FrameError::BadRecord),
            FPSIMD_MAGIC if fp.is_some() => return Err(FrameError::DuplicateFp),
            FPSIMD_MAGIC => fp = Some(parse_fp(record)),
            // It tells the handler about the fault. Nothing to restore.
            ESR_MAGIC => {}
            _ => return Err(FrameError::BadRecord),
        }
        area = rest;
    }
}

fn parse_fp(record: &[u8]) -> FpState {
    let mut fp = FpState::INITIAL;
    fp.vregs = core::array::from_fn(|i| u128::from_le_bytes(get(record, VREGS + 16 * i)));
    fp.fpsr = get_u32(record, FPSR);
    fp.fpcr = get_u32(record, FPCR);
    fp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prandom::XorShift64;
    use crate::uapi::signal::*;

    type Frame = [u8; FRAME_SIZE];

    const KILL: SigInfo = SigInfo { signo: SIGUSR1, code: SI_TKILL, fields: SigFields::Kill { pid: 0x1122, uid: 0x3344 } };

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn u64_at(b: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
    }

    fn set32(f: &mut Frame, at: usize, v: u32) {
        f[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn set64(f: &mut Frame, at: usize, v: u64) {
        f[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// A context in which every field has its own value.
    fn context() -> SigContext {
        let mut fp = FpState::INITIAL;
        fp.vregs = core::array::from_fn(|i| (0x500 + i as u128) << 64 | (0x600 + i as u128));
        fp.fpsr = 0x0800_0010;
        fp.fpcr = 0x0300_0000;
        SigContext {
            regs: core::array::from_fn(|i| 0x100 + i as u64),
            sp: 0x3fff_ff01,
            pc: 0x40_1234,
            pstate: 0xa000_0000,
            fault_address: 0xdead_beef,
            mask: SigSet(0x8000_0000_0000_0003),
            fp,
        }
    }

    /// A good frame, built over old bytes.
    fn frame() -> Frame {
        let mut f = [0xff; FRAME_SIZE];
        build_frame(&mut f, &KILL, &context());
        f
    }

    /// Put an empty record at `at`, which ends the list there.
    fn end_at(f: &mut Frame, at: usize) {
        set64(f, at, 0);
    }

    fn record(f: &mut Frame, at: usize, magic: u32, size: u32) {
        set32(f, at, magic);
        set32(f, at + 4, size);
    }

    #[test]
    fn sizes() {
        assert_eq!(size_of::<FpState>(), 528);
        assert_eq!(align_of::<FpState>(), 16);
        assert_eq!(FRAME_SIZE, 4688);
    }

    #[test]
    fn frame_address_is_aligned_and_checked() {
        assert_eq!(frame_address(0x4000_0000), Some(0x3fff_eda0));
        assert_eq!(frame_address(0x4000_0008), Some(0x3fff_eda0));
        // The last `sp` with room for all of it, and the first without.
        assert_eq!(frame_address(4688 + 16), Some(0));
        for sp in [4688 + 15, 100, 15, 0] {
            assert_eq!(frame_address(sp), None, "{sp}");
        }
        assert_eq!(frame_address(u64::MAX), Some((u64::MAX - 16) / 16 * 16 - 4688));
    }

    #[test]
    fn build_puts_every_field_at_its_offset() {
        let f = frame();
        assert_eq!(f[..128], siginfo_bytes(&KILL));
        assert_eq!(u32_at(&f, 152), 2, "ss_flags: SS_DISABLE");
        assert_eq!(u64_at(&f, 168), 0x8000_0000_0000_0003);
        assert_eq!(u64_at(&f, 304), 0xdead_beef);
        for i in 0..31 {
            assert_eq!(u64_at(&f, 312 + 8 * i), 0x100 + i as u64);
        }
        assert_eq!(u64_at(&f, 560), 0x3fff_ff01);
        assert_eq!(u64_at(&f, 568), 0x40_1234);
        assert_eq!(u64_at(&f, 576), 0xa000_0000);
        assert_eq!((u32_at(&f, 592), u32_at(&f, 596)), (0x4650_8001, 0x210));
        assert_eq!((u32_at(&f, 600), u32_at(&f, 604)), (0x0800_0010, 0x0300_0000));
        for i in 0..32 {
            assert_eq!((u64_at(&f, 608 + 16 * i), u64_at(&f, 616 + 16 * i)), (0x600 + i as u64, 0x500 + i as u64));
        }
        assert_eq!(u64_at(&f, 624), 0x601, "vregs[1]");
        assert_eq!((u32_at(&f, 1120), u32_at(&f, 1124)), (0, 0), "the end record");
    }

    /// Bytes we do not use must not show what the kernel's stack held.
    #[test]
    fn unused_bytes_are_zero() {
        let f = frame();
        let known = [0..4, 8..12, 16..24, 152..156, 168..176, 304..584, 592..1120];
        for (at, &b) in f.iter().enumerate() {
            assert!(b == 0 || known.iter().any(|r| r.contains(&at)), "byte {at} is {b:#x}");
        }
    }

    #[test]
    fn siginfo_layouts() {
        let bytes = |signo, code, fields| siginfo_bytes(&SigInfo { signo, code, fields });
        let check = |b: [u8; 128], words: &[(usize, u32)]| {
            for at in (0..128).step_by(4) {
                let want = words.iter().find(|w| w.0 == at).map_or(0, |w| w.1);
                assert_eq!(u32_at(&b, at), want, "at {at}");
            }
        };
        check(bytes(SIGUSR2, SI_KERNEL, SigFields::None), &[(0, 12), (8, 0x80)]);
        check(siginfo_bytes(&KILL), &[(0, 10), (8, 0xffff_fffa), (16, 0x1122), (20, 0x3344)]);
        let fields = SigFields::Fault { addr: 0x1234_5678_9abc_def0 };
        check(bytes(SIGSEGV, SEGV_ACCERR, fields), &[(0, 11), (8, 2), (16, 0x9abc_def0), (20, 0x1234_5678)]);
        let fields = SigFields::Chld { pid: 7, uid: 8, status: -9 };
        check(bytes(SIGCHLD, CLD_EXITED, fields), &[(0, 17), (8, 1), (16, 7), (20, 8), (24, 0xffff_fff7)]);
    }

    #[test]
    fn round_trip() {
        let mut ctx = context();
        let mut f = [0; FRAME_SIZE];
        build_frame(&mut f, &KILL, &ctx);
        assert_eq!(parse_frame(&f), Ok(ctx.clone()));
        // Of `pstate`, only the condition flags come back (0x1000: `SSBS`).
        ctx.pstate = 0xf000_1000;
        build_frame(&mut f, &KILL, &ctx);
        assert_eq!(parse_frame(&f), Ok(SigContext { pstate: 0xf000_0000, ..ctx }));
    }

    #[test]
    fn bad_pstate_is_refused() {
        let mut f = frame();
        // EL1h, EL1t, 32-bit; D, A, I and F alone and together.
        for bad in [0x5, 0x4, 0x10, 0x1, 0x200, 0x100, 0x80, 0x40, 0x3c0, 0xa000_0005] {
            set64(&mut f, 576, bad);
            assert_eq!(parse_frame(&f), Err(FrameError::Pstate), "{bad:#x}");
        }
        set64(&mut f, 576, 0xa000_0000);
        assert_eq!(parse_frame(&f).map(|c| c.pstate), Ok(0xa000_0000));
        assert_eq!(user_pstate(u64::MAX), 0xf000_0000);
    }

    #[test]
    fn bad_records_are_refused() {
        use FrameError::*;
        let check = |want, what: &str, change: &dyn Fn(&mut Frame)| {
            let mut f = frame();
            change(&mut f);
            assert_eq!(parse_frame(&f), Err(want), "{what}");
        };
        for size in [0, 8, 0x208, 0x220, 0x200, 0xffff_fff0] {
            check(BadRecord, "FP size", &|f| set32(f, 596, size));
        }
        for size in [0, 8, 0x18, 0xffff_fff0, 4096 - 528 + 16] {
            check(BadRecord, "ESR size", &|f| record(f, 1120, ESR_MAGIC, size));
        }
        check(BadRecord, "an unknown record", &|f| record(f, 1120, 0x1234, 16));
        check(BadRecord, "an end with a size", &|f| set32(f, 1124, 16));
        check(DuplicateFp, "two FP records", &|f| record(f, 1120, FPSIMD_MAGIC, 0x210));
        check(NoFp, "no FP record", &|f| end_at(f, 592));
        check(NoFp, "only an ESR record", &|f| {
            record(f, 592, ESR_MAGIC, 16);
            end_at(f, 608);
        });
        check(NoEnd, "one ESR record up to the end", &|f| record(f, 1120, ESR_MAGIC, 4096 - 528));
        check(NoEnd, "ESR records up to the end", &|f| {
            (1120..FRAME_SIZE).step_by(16).for_each(|at| record(f, at, ESR_MAGIC, 16));
        });
    }

    #[test]
    fn an_esr_record_is_skipped() {
        let good = parse_frame(&frame()).unwrap();
        // After the FP record, and in front of it.
        let mut f = frame();
        record(&mut f, 1120, ESR_MAGIC, 16);
        end_at(&mut f, 1136);
        assert_eq!(parse_frame(&f).as_ref(), Ok(&good));
        let mut f = frame();
        f.copy_within(592..1136, 608);
        record(&mut f, 592, ESR_MAGIC, 16);
        assert_eq!(parse_frame(&f), Ok(good));
        // The end record may be the last 16 bytes.
        let mut f = frame();
        record(&mut f, 1120, ESR_MAGIC, 4096 - 528 - 16);
        end_at(&mut f, FRAME_SIZE - 16);
        assert!(parse_frame(&f).is_ok());
    }

    #[test]
    fn restored_mask_never_holds_kill_or_stop() {
        let mut f = frame();
        set64(&mut f, 168, u64::MAX);
        assert_eq!(parse_frame(&f).unwrap().mask, SigSet::ALL.minus(SigSet::KERNEL_ONLY));
    }

    /// Whatever a program writes: no panic, and never more than EL0.
    #[test]
    fn random_frames_never_panic() {
        let mut rng = XorShift64::new(6);
        let mut accepted = 0;
        for round in 0..20_000 {
            let mut f = frame();
            if round % 4 == 0 {
                f.as_chunks_mut::<8>().0.iter_mut().for_each(|w| *w = rng.next_u64().to_le_bytes());
                set64(&mut f, 576, 0);
            }
            // Change a few words: most of them record heads.
            for _ in 0..rng.below(4) {
                let at = [576, 592, 608, 1120, 1136][rng.below(5) as usize];
                let magic = [0, ESR_MAGIC, FPSIMD_MAGIC, 0x1234][rng.below(4) as usize];
                let size = [0, 8, 16, 0x210, 4096 - 528, rng.next_u64() as u32][rng.below(6) as usize];
                record(&mut f, at, magic, size);
            }
            if let Ok(c) = parse_frame(&f) {
                accepted += 1;
                assert_eq!(c.pstate & !0xf000_0000, 0);
                assert!(!c.mask.has(SIGKILL) && !c.mask.has(SIGSTOP));
            }
        }
        assert!((1_000..19_000).contains(&accepted), "both kinds must appear: {accepted}");
    }
}
